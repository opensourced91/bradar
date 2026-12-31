//! The labels' HTTP routes (D34) — every one session-gated; every POST also behind the Origin
//! (CSRF) guard like the rest of the app, with its own body-size limit. The routes, their bodies
//! and answers: `docs/architecture/page.md` § Label routes.
//!
//! **Import is two steps.** The preview parses and checks the whole file and keeps the result
//! in the session's memory ([`PendingImport`]: one at a time, a few minutes, single use; gone at
//! Lock or auto-lock with the session itself, and at a config save); nothing is written until
//! the confirm, which checks every record against your wallets again inside its write. The
//! preview also says whether the history was complete when the comparison began (the engine was
//! already Live), so the page can warn when a record ignored early may be yours once sync finishes.
//!
//! **Passphrase work is single-flight and throttled** like unlock: the export's vault check and
//! the decryption of an `.age` import take the KDF slot, and a wrong passphrase holds it for a
//! second more. An `.age` file's scrypt work factor is capped ([`MAX_IMPORT_WORK_FACTOR`]) so a
//! hostile file can't make the app burn minutes of CPU and gigabytes of memory.
//!
//! **Never logged, never sent on.** No label text is printed anywhere; an export is built in
//! memory and sent as the response (`Content-Disposition: attachment`, `Cache-Control:
//! no-store`), never written to disk by the server. An export over the import limits (64 MiB or
//! 500,000 lines) still downloads in full, with [`EXPORT_WARNING_HEADER`]; the page warns and
//! says to split it into smaller files.

use crate::labels::bip329::{self, MAX_IMPORT_BYTES, MAX_IMPORT_LINES};
use crate::labels::store::{ImportOutcome, Ownership};
use crate::labels::{self, CoinLabel, LabelIndex, LabelType};
use crate::server::blocking::{kdf_permit, read_db, run_blocking, run_history, throttle};
use crate::server::gate::{Creds, new_token, session_full, token_eq};
use crate::server::session::{engine_overlay, pending_reader, touch};
use crate::server::{AppError, AppState};
use crate::storage::{access, store};
use crate::util::locked;
use crate::wallet::transactions::{InputView, OutputView};
use age::secrecy::SecretString;
use axum::{
    Json,
    body::Bytes,
    extract::{Query, State, rejection::JsonRejection, rejection::QueryRejection},
    http::{
        HeaderMap, StatusCode,
        header::{self, HeaderName, HeaderValue},
    },
    response::{IntoResponse, Response},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::error::Error;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// Body limit of the small JSON routes (save, export, confirm, cancel).
pub const SMALL_BODY_LIMIT: usize = 16 * 1024;

/// How long a previewed import waits for its confirm.
pub const IMPORT_TTL: Duration = Duration::from_secs(10 * 60);

/// scrypt work factor (log2 N) of an encrypted export: 2^18 — `age -p`'s own default, about a
/// second here, 256 MiB. (Tests use 2^10: the same code path, without seconds of scrypt in an
/// unoptimized build per encryption.)
pub const EXPORT_WORK_FACTOR: u8 = if cfg!(test) { 10 } else { 18 };

/// Highest scrypt work factor an `.age` import may ask for: the same 2^18. A file asking for
/// more is refused before any scrypt work is done (each step doubles time and memory).
pub const MAX_IMPORT_WORK_FACTOR: u8 = 18;

/// The request header carrying the passphrase of an `.age` import, percent-encoded UTF-8 (the
/// body is the file itself).
pub const PASSPHRASE_HEADER: &str = "x-labels-passphrase";

/// Response header present (`1`) on a labels export that is larger than an import accepts
/// ([`MAX_IMPORT_BYTES`] or [`MAX_IMPORT_LINES`]). The file still downloads: it is the user's
/// backup; the page shows what to do.
pub const EXPORT_WARNING_HEADER: &str = "x-labels-export-warning";

/// At most this many "old → new" lines in a preview (the counts are always complete).
const MAX_REPLACEMENTS_SHOWN: usize = 50;

/// A JSON body, or a 400 that says what was wrong with it (checked after the session).
fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, AppError> {
    body.map(|Json(b)| b).map_err(|e| match e {
        JsonRejection::BytesRejection(_) => {
            AppError(StatusCode::PAYLOAD_TOO_LARGE, "request too large".into())
        }
        other => AppError::bad(other.body_text()),
    })
}

/// Run `work` on the history DB with write access, on the blocking pool, under the DB lock.
async fn write_db<T: Send + 'static>(
    db: Arc<Mutex<Connection>>,
    work: impl FnOnce(&mut Connection) -> Result<T, Box<dyn Error>> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(move || work(&mut locked(&db)).map_err(|e| e.to_string()))
        .await
        .map_err(AppError::internal)?
        .map_err(|e| AppError(StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// The pending txs the engine reports (empty unless Live).
fn pending_txs(state: &AppState) -> Vec<crate::wallet::pending_tx::PendingTx> {
    pending_reader(state)
        .and_then(|r| r.snapshot())
        .unwrap_or_default()
}

// ---------- counts, save ----------

/// `GET /api/labels`: how many labels this device holds.
pub async fn counts(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<labels::store::Counts>, AppError> {
    let (_, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    Ok(Json(read_db(db, labels::store::counts).await?))
}

/// `GET /api/labels/sources` answer: the KYC source names already used in your labels or as
/// wallet default origins.
#[derive(Serialize)]
pub struct Sources {
    sources: Vec<String>,
}

/// `GET /api/labels/sources`: the distinct valid `#kyc:<name>` source names in your shown
/// labels and the valid KYC source names of your wallet defaults (D67 §1, §6), lower-cased and
/// sorted — for the Source fields' suggestions (label editors and Settings → Wallets).
/// Read-only, through `read_db`; stores nothing and has no cap (D59).
pub async fn sources(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<Sources>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let list = read_db(db, move |conn| {
        let ix = labels::store::index(conn)?;
        let mut names: BTreeSet<String> = labels::source_names(&ix).into_iter().collect();
        names.extend(config.wallets.iter().filter_map(|w| w.origin_source_name()));
        Ok(names.into_iter().collect())
    })
    .await?;
    Ok(Json(Sources { sources: list }))
}

/// `POST /api/labels` body.
#[derive(Deserialize)]
pub struct SaveBody {
    /// `tx`, `output` or `addr`.
    #[serde(rename = "type")]
    kind: String,
    /// The reference (txid, `txid:vout`, address).
    #[serde(rename = "ref")]
    reference: String,
    /// The new label; empty (after cleaning) removes it.
    label: String,
}

/// `POST /api/labels` answer: the label as stored (`null` = removed).
#[derive(Serialize)]
pub struct Saved {
    label: Option<String>,
}

/// `POST /api/labels`: set or remove one label. Only an unlocked session is needed — no
/// passphrase: a label changes nothing about your coins. The text is sanitized
/// ([`labels::sanitize`]); the reference must be canonical-able for its type and yours
/// ([`Ownership::tie`]) — else 400 / 404. One SQL transaction. A user action (auto-lock timer).
pub async fn save(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    body: Result<Json<SaveBody>, JsonRejection>,
) -> Result<Json<Saved>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let body = json_body(body)?;
    touch(&state);
    let kind = LabelType::parse(&body.kind)
        .filter(|k| k.editable())
        .ok_or_else(|| AppError::bad("type must be tx, output or addr"))?;
    let reference = labels::normalize_ref(kind, &body.reference).map_err(|e| AppError::bad(e.0))?;
    let label = labels::sanitize(&body.label).text;
    let pending = pending_txs(&state);
    let saved = write_db(db, move |conn| {
        let owned = Ownership::new(conn, &config, &pending, kind == LabelType::Addr)?;
        let Some(wallet) = owned.tie(conn, kind, &reference)? else {
            return Ok(None);
        };
        labels::store::save(conn, kind, &reference, &label, wallet.as_deref())?;
        Ok(Some(label))
    })
    .await?;
    match saved {
        Some(label) => Ok(Json(Saved {
            label: (!label.is_empty()).then_some(label),
        })),
        None => Err(AppError(
            StatusCode::NOT_FOUND,
            "not one of your transactions, coins or addresses".into(),
        )),
    }
}

// ---------- labels shown with other data ----------

/// The labels of a transaction's detail (D34): its own label, and for each of your inputs and
/// outputs the coin's label — own, else its address's (an input shows the coin it spends).
/// `None` where the row isn't yours or has no label.
#[derive(Serialize, Debug, PartialEq)]
pub struct DetailLabels {
    /// The tx's own label.
    pub tx: Option<String>,
    /// Per input, in order.
    pub inputs: Vec<Option<CoinLabel>>,
    /// Per output, in order.
    pub outputs: Vec<Option<CoinLabel>>,
}

/// Build [`DetailLabels`] for the tx `txid` with these rows.
pub fn detail_labels(
    ix: &LabelIndex,
    txid: &str,
    inputs: &[InputView],
    outputs: &[OutputView],
) -> DetailLabels {
    DetailLabels {
        tx: ix.tx.get(txid).cloned(),
        inputs: inputs
            .iter()
            .map(|i| {
                i.owner
                    .as_ref()
                    .and_then(|_| ix.coin(&i.prev_txid, i.prev_vout, i.address.as_deref()))
            })
            .collect(),
        outputs: outputs
            .iter()
            .map(|o| {
                o.owner
                    .as_ref()
                    .and_then(|_| ix.coin(txid, o.vout, o.address.as_deref()))
            })
            .collect(),
    }
}

/// `GET /api/labels/coins` query.
#[derive(Deserialize)]
pub struct SearchParams {
    q: Option<String>,
}

/// `GET /api/labels/coins` answer: the coins (`txid:vout`) whose shown label matches.
#[derive(Serialize)]
pub struct CoinMatches {
    matches: Vec<String>,
}

/// `GET /api/labels/coins?q=…`: the Coins view's label search, server-side — every coin of
/// yours (stored, and pending while Live) whose shown label (own, else address, else
/// transaction: [`LabelIndex::coin_inherited`]) contains `q`, case-insensitively.
pub async fn search_coins(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<SearchParams>, QueryRejection>,
) -> Result<Json<CoinMatches>, AppError> {
    let (_, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let Query(params) = params.map_err(|e| AppError::bad(e.body_text()))?;
    let folded = labels::parse_query(params.q.as_deref()).map_err(|e| AppError::bad(e.0))?;
    let Some(folded) = folded else {
        return Ok(Json(CoinMatches {
            matches: Vec::new(),
        }));
    };
    let pending: Vec<(String, u32, String)> = engine_overlay(&state)
        .map(|o| {
            o.pending
                .utxos
                .into_iter()
                .map(|u| (u.txid, u.vout, u.address))
                .collect()
        })
        .unwrap_or_default();
    let matches = read_db(db, move |conn| {
        let ix = labels::store::index(conn)?;
        let mut coins: Vec<(String, u32, Option<String>)> = Vec::new();
        for u in store::current_utxos(conn)? {
            coins.push((u.txid, u32::try_from(u.vout)?, u.address));
        }
        coins.extend(pending.into_iter().map(|(t, v, a)| (t, v, Some(a))));
        Ok(coins
            .into_iter()
            .filter(|(txid, vout, address)| {
                ix.coin_inherited(txid, *vout, address.as_deref())
                    .is_some_and(|l| labels::matches(&l.text, &folded))
            })
            .map(|(txid, vout, _)| labels::outpoint_ref(&txid, vout))
            .collect())
    })
    .await?;
    Ok(Json(CoinMatches { matches }))
}

/// `GET /api/labels/forget-preview` query.
#[derive(Deserialize)]
pub struct ForgetParams {
    wallet: Option<String>,
}

/// `GET /api/labels/forget-preview` answer.
#[derive(Serialize)]
pub struct ForgetView {
    transactions: usize,
    labels: usize,
}

/// `GET /api/labels/forget-preview?wallet=<id>`: what removing that wallet (alone) would
/// delete — the Settings confirmation's "212 transactions, 9 labels". Computed by running the
/// real purge in a rolled-back transaction ([`store::forget_preview`]): exact, and nothing
/// changes. Unknown wallet → 400.
pub async fn forget_preview(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    params: Result<Query<ForgetParams>, QueryRejection>,
) -> Result<Json<ForgetView>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let Query(params) = params.map_err(|e| AppError::bad(e.body_text()))?;
    let wallet = params
        .wallet
        .ok_or_else(|| AppError::bad("wallet is required"))?;
    let ids = config.wallet_ids().map_err(AppError::internal)?;
    if !ids.contains(&wallet) {
        return Err(AppError::bad("unknown wallet"));
    }
    let mut rest = (*config).clone();
    rest.wallets
        .retain(|w| w.id().ok().as_ref() != Some(&wallet));
    let keep = labels::store::config_xpubs(&rest);
    let would = write_db(db, move |conn| {
        store::forget_preview(conn, &[wallet], &keep)
    })
    .await?;
    Ok(Json(ForgetView {
        transactions: would.txs,
        labels: would.labels,
    }))
}

// ---------- export ----------

/// `POST /api/labels/export` body.
#[derive(Deserialize)]
pub struct ExportBody {
    /// The vault passphrase (also the encrypted export's passphrase).
    passphrase: String,
    /// `age` (encrypted, the default on the page) or `jsonl` (plain BIP329).
    format: String,
}

/// What the export's blocking work came to.
enum Exported {
    Wrong,
    Empty,
    /// The file to send, and whether it is over an import limit.
    Done {
        bytes: Vec<u8>,
        over_limit: bool,
    },
    Failed(String),
}

/// Does an export of `bytes` (as sent: plain or encrypted) with `lines` plaintext lines exceed
/// what an import accepts ([`MAX_IMPORT_BYTES`] or [`MAX_IMPORT_LINES`])?
fn export_over_import_limits(bytes: usize, lines: usize) -> bool {
    bytes > MAX_IMPORT_BYTES || lines > MAX_IMPORT_LINES
}

/// Encrypt `plaintext` to `passphrase` at the export's pinned [`EXPORT_WORK_FACTOR`], through
/// the one age/scrypt helper ([`crate::storage::vault::encrypt_with_work_factor`]).
pub fn encrypt(passphrase: &str, plaintext: &[u8]) -> Result<Vec<u8>, Box<dyn Error>> {
    crate::storage::vault::encrypt_with_work_factor(passphrase, plaintext, EXPORT_WORK_FACTOR)
}

/// Today's date (UTC) for the file name.
fn today() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(0))
        .unwrap_or(0);
    bip329::iso_time(now)[..10].to_string()
}

/// `POST /api/labels/export`: every label as a BIP329 file — **encrypted by default** (age,
/// scrypt, with the vault passphrase) as `bradar-labels-YYYY-MM-DD.jsonl.age`, or plain
/// `.jsonl` on request. The passphrase is required for both and checked against the vault
/// first, in the KDF single-flight slot (wrong → 403 after the 1 s throttle; busy → 429).
/// No labels → 409. The file is the response (`attachment`, `no-store`): nothing is written to
/// disk.
pub async fn export(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    body: Result<Json<ExportBody>, JsonRejection>,
) -> Result<Response, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let body = json_body(body)?;
    let passphrase = Zeroizing::new(body.passphrase);
    let encrypted = match body.format.as_str() {
        "age" => true,
        "jsonl" => false,
        _ => return Err(AppError::bad("format must be age or jsonl")),
    };
    touch(&state);
    let tip = engine_overlay(&state).map(|o| o.tip);
    let permit = kdf_permit(&state)?;
    let paths = state.paths.clone();
    let (outcome, permit) = run_blocking(permit, move || {
        match access::verify_passphrase(&paths, &passphrase) {
            Ok(()) => {}
            Err(access::AccessError::WrongPassphrase) => return Exported::Wrong,
            Err(e) => return Exported::Failed(format!("{e:?}")),
        }
        let lines = match labels::store::export(&locked(&db), &config, tip) {
            Ok(lines) => lines,
            Err(e) => return Exported::Failed(e.to_string()),
        };
        if lines.is_empty() {
            return Exported::Empty;
        }
        // As bip329::parse counts them: a trailing newline leaves an empty last line.
        let line_count = lines.split(|&b| b == b'\n').count();
        let bytes = if encrypted {
            match encrypt(&passphrase, &lines) {
                Ok(bytes) => bytes,
                Err(e) => return Exported::Failed(e.to_string()),
            }
        } else {
            lines.to_vec()
        };
        let over_limit = export_over_import_limits(bytes.len(), line_count);
        Exported::Done { bytes, over_limit }
    })
    .await?;
    let (bytes, over_limit) = match outcome {
        Exported::Done { bytes, over_limit } => (bytes, over_limit),
        Exported::Wrong => {
            throttle(permit).await;
            return Err(AppError(StatusCode::FORBIDDEN, "wrong passphrase".into()));
        }
        Exported::Empty => {
            return Err(AppError(
                StatusCode::CONFLICT,
                "no labels to export yet".into(),
            ));
        }
        Exported::Failed(e) => return Err(AppError::internal(e)),
    };
    let (name, content_type) = if encrypted {
        (
            format!("bradar-labels-{}.jsonl.age", today()),
            "application/octet-stream",
        )
    } else {
        (
            format!("bradar-labels-{}.jsonl", today()),
            "application/jsonl; charset=utf-8",
        )
    };
    let mut response = (
        [
            (header::CONTENT_TYPE, content_type.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        bytes,
    )
        .into_response();
    if over_limit {
        response.headers_mut().insert(
            HeaderName::from_static(EXPORT_WARNING_HEADER),
            HeaderValue::from_static("1"),
        );
    }
    Ok(response)
}

// ---------- import ----------

/// A previewed import waiting for its confirm — in the session's memory only.
pub struct PendingImport {
    token: String,
    /// When the preview was made (its [`IMPORT_TTL`] runs from here).
    pub(crate) created: Instant,
    /// The records a confirm would write — checked again then ([`labels::store::import`]).
    rows: Vec<bip329::Record>,
}

/// One "old → new" line of a preview.
#[derive(Serialize, Debug, PartialEq)]
pub struct Replacement {
    /// `tx`, `output`, `addr`, …
    #[serde(rename = "type")]
    kind: &'static str,
    /// The label you have.
    old: String,
    /// The label the file brings.
    new: String,
}

/// `POST /api/labels/import` answer: what confirming would do.
#[derive(Serialize, Debug)]
pub struct Preview {
    /// Pass to the confirm.
    token: String,
    /// Labels for things that have none yet.
    new: usize,
    /// Labels that replace a different one you have.
    replace: usize,
    /// Records that change only details (`spendable` or `origin`).
    details: usize,
    /// Records that change nothing (label, origin and spendable already match).
    unchanged: usize,
    /// Records not provably yours, of an unknown type, with a bad reference, empty, or a record
    /// with only an `origin` for an item with nothing stored.
    ignored: usize,
    /// Labels cut to 255 characters.
    shortened: usize,
    /// The first replacements, old → new.
    replacements: Vec<Replacement>,
    /// Replacements not listed.
    more_replacements: usize,
    /// Whether the history was complete when the file comparison began: true only if the live
    /// engine was already Live. Read once before `pending_txs` and the comparison; a sync that
    /// finishes during the comparison leaves this `false` (one harmless extra sentence, never a
    /// missed one). `false` while connecting, catching up, offline or stopped.
    history_complete: bool,
}

/// Why an `.age` import didn't open.
#[derive(Debug, PartialEq)]
pub enum AgeFail {
    /// The passphrase doesn't open it.
    WrongPassphrase,
    /// It asks for more scrypt work than [`MAX_IMPORT_WORK_FACTOR`].
    TooMuchWork(u8),
    /// Not a passphrase-encrypted age file, damaged, or too big inside.
    Invalid,
}

/// Decrypt an `.age` import with `passphrase`, refusing — before any scrypt work — a file whose
/// work factor exceeds [`MAX_IMPORT_WORK_FACTOR`]; at most [`MAX_IMPORT_BYTES`] of plaintext.
pub fn decrypt(passphrase: &str, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, AgeFail> {
    let decryptor = age::Decryptor::new(bytes).map_err(|_| AgeFail::Invalid)?;
    if !decryptor.is_scrypt() {
        return Err(AgeFail::Invalid);
    }
    let mut identity = age::scrypt::Identity::new(SecretString::from(passphrase.to_owned()));
    identity.set_max_work_factor(MAX_IMPORT_WORK_FACTOR);
    let reader = decryptor
        .decrypt(std::iter::once(&identity as &dyn age::Identity))
        .map_err(|e| match e {
            age::DecryptError::ExcessiveWork { required, .. } => AgeFail::TooMuchWork(required),
            age::DecryptError::DecryptionFailed | age::DecryptError::NoMatchingKeys => {
                AgeFail::WrongPassphrase
            }
            _ => AgeFail::Invalid,
        })?;
    let mut out = Zeroizing::new(Vec::new());
    let limit = u64::try_from(MAX_IMPORT_BYTES).unwrap_or(u64::MAX) + 1;
    reader
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|_| AgeFail::Invalid)?;
    if out.len() > MAX_IMPORT_BYTES {
        return Err(AgeFail::Invalid);
    }
    Ok(out)
}

/// Percent-decode a header value into UTF-8 (the page sends `encodeURIComponent(passphrase)`).
/// `None` on a malformed escape (`%` not followed by exactly two hex digits) or invalid UTF-8.
pub fn percent_decode(text: &str) -> Option<Zeroizing<String>> {
    let bytes = text.as_bytes();
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len()));
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            // Exactly two ASCII hex digits: `u8::from_str_radix` alone would also take a sign
            // (`%+1` → 1).
            let &[high, low] = bytes.get(i + 1..i + 3)? else {
                return None;
            };
            out.push(hex_value(high)? << 4 | hex_value(low)?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let text = std::str::from_utf8(&out).ok()?;
    Some(Zeroizing::new(text.to_string()))
}

/// One ASCII hex digit's value (`None` for anything else).
fn hex_value(digit: u8) -> Option<u8> {
    char::from(digit)
        .to_digit(16)
        .and_then(|v| u8::try_from(v).ok())
}

/// Check every parsed record against your wallets and the labels you have — the preview's
/// numbers and the rows a confirm would write (only those that change something).
pub fn plan_import(
    conn: &Connection,
    owned: &Ownership,
    parsed: bip329::Parsed,
) -> Result<(Preview, Vec<bip329::Record>), Box<dyn Error>> {
    let mut p = Preview {
        token: String::new(),
        new: 0,
        replace: 0,
        details: 0,
        unchanged: 0,
        ignored: parsed.ignored,
        shortened: parsed.shortened,
        replacements: Vec::new(),
        more_replacements: 0,
        history_complete: false,
    };
    let mut rows = Vec::new();
    for record in parsed.records {
        if owned.tie(conn, record.kind, &record.reference)?.is_none() {
            p.ignored += 1;
            continue;
        }
        if record.label.is_none() && record.spendable.is_none() && record.origin.is_none() {
            p.ignored += 1; // nothing to apply
            continue;
        }
        let existing = labels::store::get(conn, record.kind, &record.reference)?;
        if record.label.is_none() && record.spendable.is_none() && existing.is_none() {
            p.ignored += 1; // origin alone never creates a row
            continue;
        }
        let old_label = existing.as_ref().and_then(|e| e.label.clone());
        let old_spendable = existing.as_ref().and_then(|e| e.spendable);
        let old_origin = existing.as_ref().and_then(|e| e.origin.as_deref());
        let spendable_changes = record.spendable.is_some_and(|s| Some(s) != old_spendable);
        let origin_changes = record
            .origin
            .as_deref()
            .is_some_and(|origin| Some(origin) != old_origin);
        match (&record.label, old_label) {
            (Some(_), None) => p.new += 1,
            (Some(new), Some(old)) if *new != old => {
                p.replace += 1;
                if p.replacements.len() < MAX_REPLACEMENTS_SHOWN {
                    p.replacements.push(Replacement {
                        kind: record.kind.as_str(),
                        old,
                        new: new.clone(),
                    });
                } else {
                    p.more_replacements += 1;
                }
            }
            _ if spendable_changes || origin_changes => p.details += 1,
            _ => {
                p.unchanged += 1;
                continue;
            }
        }
        rows.push(record);
    }
    Ok((p, rows))
}

/// `POST /api/labels/import`: the body is the file (≤ 64 MB — larger is refused with 413 before
/// it is read), plain BIP329 or `.age` (told by its header; the passphrase it was encrypted
/// with comes in [`PASSPHRASE_HEADER`]). Parsed strictly ([`bip329::parse`]: bad JSON → 400
/// with the line), checked against your wallets, compared with your labels — and kept in the
/// session as the one pending import, behind a fresh token. Nothing is written. Wrong `.age`
/// passphrase → 403 (throttled); too much scrypt work → 400; busy → 429.
pub async fn import_preview(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Preview>, AppError> {
    #[cfg(test)]
    let result = import_preview_inner(State(state), creds, headers, body, None).await;
    #[cfg(not(test))]
    let result = import_preview_inner(State(state), creds, headers, body).await;
    result
}

/// Async barrier-controlled pause between the import's file comparison and its answer, so a
/// test can let the live engine finish before the answer is built. Awaiting it never blocks a
/// runtime worker thread.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct ImportPause {
    pub(crate) reached: tokio::sync::Barrier,
    pub(crate) resume: tokio::sync::Barrier,
}

/// [`import_preview`] with a test pause after the file comparison; see [`ImportPause`].
#[cfg(test)]
pub(crate) async fn import_preview_paused(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    headers: HeaderMap,
    body: Bytes,
    pause: Arc<ImportPause>,
) -> Result<Json<Preview>, AppError> {
    import_preview_inner(State(state), creds, headers, body, Some(pause)).await
}

async fn import_preview_inner(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    headers: HeaderMap,
    body: Bytes,
    #[cfg(test)] pause: Option<Arc<ImportPause>>,
) -> Result<Json<Preview>, AppError> {
    let (config, db) = session_full(&state, &creds).ok_or_else(AppError::locked)?;
    touch(&state);
    if body.len() > MAX_IMPORT_BYTES {
        return Err(AppError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the file is larger than 64 MB".into(),
        ));
    }
    let plaintext: Zeroizing<Vec<u8>> = if bip329::is_age(&body) {
        let passphrase = headers
            .get(PASSPHRASE_HEADER)
            .and_then(|v| v.to_str().ok())
            .and_then(percent_decode)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| {
                AppError::bad("this file is encrypted: enter the passphrase it was encrypted with")
            })?;
        let permit = kdf_permit(&state)?;
        let (opened, permit) = run_blocking(permit, move || decrypt(&passphrase, &body)).await?;
        match opened {
            Ok(plain) => plain,
            Err(AgeFail::WrongPassphrase) => {
                throttle(permit).await;
                return Err(AppError(
                    StatusCode::FORBIDDEN,
                    "this passphrase doesn't open the file".into(),
                ));
            }
            Err(AgeFail::TooMuchWork(n)) => {
                return Err(AppError::bad(format!(
                    "this file's encryption asks for more work than this app allows (scrypt \
                     2^{n}, at most 2^{MAX_IMPORT_WORK_FACTOR}); encrypt it again with `age -p`, \
                     or import it as plain text"
                )));
            }
            Err(AgeFail::Invalid) => {
                return Err(AppError::bad(
                    "not a passphrase-encrypted age file, or it is damaged",
                ));
            }
        }
    } else {
        Zeroizing::new(body.to_vec())
    };
    // Read before `pending_txs` and the comparison, and keep it: becoming Live while the file
    // is compared must not turn an ignored record's answer into "history was complete".
    let history_complete = locked(&state.unlocked)
        .as_ref()
        .and_then(|u| u.engine.as_ref())
        .is_some_and(|engine| engine.view().phase == "live");
    let pending = pending_txs(&state);
    // A second handle on the same DB: the closure takes `db` (and borrows it for its lock
    // guard); this one stays here to check the session is still the same one afterwards.
    let session_db = Arc::clone(&db);
    let (mut preview, rows) = run_history(&state, move || {
        let parsed = bip329::parse(&plaintext).map_err(|e| AppError::bad(e.0))?;
        drop(plaintext);
        let derive = parsed.records.iter().any(|r| r.kind == LabelType::Addr);
        let conn = locked(&db);
        let owned = Ownership::new(&conn, &config, &pending, derive).map_err(AppError::internal)?;
        plan_import(&conn, &owned, parsed).map_err(AppError::internal)
    })
    .await??;
    #[cfg(test)]
    if let Some(pause) = &pause {
        pause.reached.wait().await;
        pause.resume.wait().await;
    }
    let token = new_token();
    {
        let mut guard = locked(&state.unlocked);
        // Still the same session (a Lock may have happened meanwhile).
        let session = guard
            .as_mut()
            .filter(|u| Arc::ptr_eq(&u.db, &session_db))
            .ok_or_else(AppError::locked)?;
        preview.history_complete = history_complete;
        session.pending_import = Some(PendingImport {
            token: token.clone(),
            created: Instant::now(),
            rows,
        });
    }
    preview.token = token;
    Ok(Json(preview))
}

/// `POST /api/labels/import/confirm` and `/cancel` body.
#[derive(Deserialize)]
pub struct TokenBody {
    token: String,
}

/// Take the session's pending import if `token` names it (single use: it is gone either way),
/// with the session's config and DB — read under the same lock, so the three always belong
/// together.
fn take_pending(state: &AppState, token: &str) -> Option<(PendingImport, SessionParts)> {
    let mut guard = locked(&state.unlocked);
    let session = guard.as_mut()?;
    let matches = session
        .pending_import
        .as_ref()
        .is_some_and(|p| p.token.len() == token.len() && token_eq(&p.token, token));
    if !matches {
        return None;
    }
    // `Option::take` moves the value out and leaves `None` behind: the session no longer owns
    // it, so a second confirm with the same token finds nothing.
    let pending = session.pending_import.take()?;
    Some((
        pending,
        (Arc::clone(&session.config), Arc::clone(&session.db)),
    ))
}

/// The config in force and the history DB of one session.
type SessionParts = (Arc<crate::Config>, Arc<Mutex<Connection>>);

/// `POST /api/labels/import/confirm`: write the previewed import — every record that is still
/// yours, all of it or nothing (one SQL transaction). The token works once; an unknown one →
/// 404, an expired one → 410 (the file must be chosen again). Answers `{ imported, dropped }`.
///
/// **Ownership is checked again** inside the write's transaction ([`labels::store::import`]),
/// against the DB and the config in force now: a wallet removed since the preview doesn't get
/// its labels back (`dropped` counts what that skipped). The confirm takes the KDF slot (429 if
/// busy) — not for scrypt work, but because a config save holds the slot from before its purge
/// until its new config is in force: the two can't interleave, so the config this check uses
/// always matches the DB it checks.
pub async fn import_confirm(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    body: Result<Json<TokenBody>, JsonRejection>,
) -> Result<Json<ImportOutcome>, AppError> {
    session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let body = json_body(body)?;
    touch(&state);
    let permit = kdf_permit(&state)?;
    let (pending, (config, db)) = take_pending(&state, &body.token).ok_or_else(|| {
        AppError(
            StatusCode::NOT_FOUND,
            "nothing to import — choose the file again".into(),
        )
    })?;
    if pending.created.elapsed() > IMPORT_TTL {
        return Err(AppError(
            StatusCode::GONE,
            "this preview expired — choose the file again".into(),
        ));
    }
    let txs = pending_txs(&state);
    let rows = pending.rows;
    let (written, _permit) = run_blocking(permit, move || {
        labels::store::import(&mut locked(&db), &config, &txs, &rows).map_err(|e| e.to_string())
    })
    .await?;
    Ok(Json(written.map_err(AppError::internal)?))
}

/// `POST /api/labels/import/cancel`: drop the pending import (if `token` names it). 204.
pub async fn import_cancel(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    body: Result<Json<TokenBody>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    session_full(&state, &creds).ok_or_else(AppError::locked)?;
    let body = json_body(body)?;
    drop(take_pending(&state, &body.token));
    Ok(StatusCode::NO_CONTENT)
}

/// The stored txids a label search matches (`None` without a search) — for the Activity list.
pub fn search_set(
    conn: &Connection,
    ix: &LabelIndex,
    folded: Option<&str>,
) -> Result<Option<HashSet<String>>, Box<dyn Error>> {
    folded
        .map(|q| labels::store::matching_txids(conn, ix, q))
        .transpose()
}

#[cfg(test)]
mod tests;
