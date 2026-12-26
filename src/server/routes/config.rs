//! Settings: the config editor's routes (read, save, a wallet's id) and changing the passphrase.

use crate::server::blocking::{kdf_permit, off_runtime, run_blocking};
use crate::server::gate::{Creds, session_config, session_config_revision, session_full_revision};
use crate::server::session::{
    drop_pending_import, lock_session_of, restart_engine, signed_in_failure, stop_engine,
    suspend_lightning, take_engine, touch,
};
use crate::server::{AppError, AppState};
#[cfg(test)]
use crate::server::{save_paused, save_validation_paused};
use crate::util::locked;
use crate::wallet::config::{Config, LightningConfig, Wallet};
use crate::{lightning, storage, wallet};
use axum::{
    Json,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};
use tokio::sync::OwnedSemaphorePermit;
use zeroize::Zeroizing;

/// Config entered in the UI — shared by setup (create the vault) and /config (edit it).
#[derive(Deserialize)]
pub(crate) struct ConfigPayload {
    pub(crate) passphrase: String,
    pub(crate) wallets: Vec<Wallet>,
    pub(crate) tor_proxy: String,
    pub(crate) electrum_onion: String,
    pub(crate) electrum_port: u16,
    pub(crate) gap_limit: u32,
    /// Absent from the setup page: the default (15 min) then applies; editable later.
    #[serde(default = "default_auto_lock")]
    pub(crate) auto_lock_minutes: u32,
    /// Absent from the setup page: the default (1,000 sats) then applies; editable later.
    #[serde(default = "default_dust_threshold")]
    pub(crate) dust_threshold_sats: u64,
    /// Absent from the setup page: on (D53); editable in Settings → Privacy.
    #[serde(default = "default_check_next_spends")]
    pub(crate) check_next_spends: bool,
    /// A change to the Lightning node (D45, Settings → Node). **Absent = keep the vault's
    /// current one** — `GET /api/config` never returns the credential or the certificate, so
    /// every other section's save leaves this out and must not lose them.
    #[serde(default)]
    pub(crate) lightning: Option<LightningPayload>,
    /// The revision of the settings this save is based on (`GET /api/config`). A save whose
    /// revision is missing or no longer in force is refused (409). Setup shares this payload
    /// and sends none.
    #[serde(default)]
    pub(crate) revision: Option<u64>,
}

/// Settings → Node's part of a config save (D45, D62). The credential (hex macaroon or rune) and
/// the certificate (PEM) are sent only when the user enters new ones: absent = keep the stored
/// ones for the same node kind. `remove` clears the whole node.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LightningPayload {
    #[serde(default)]
    remove: bool,
    /// The node kind; absent = keep the kind in force (LND when adding a node).
    #[serde(default)]
    kind: Option<lightning::NodeKind>,
    #[serde(default)]
    onion: String,
    #[serde(default)]
    port: u16,
    #[serde(default)]
    macaroon: Option<String>,
    /// The Core Lightning rune, sent only when the user enters a new one.
    #[serde(default)]
    rune: Option<String>,
    #[serde(default)]
    cert: Option<String>,
}

impl LightningPayload {
    /// The Lightning config this change leads to, from the one in force (`old`): `None` when
    /// removed; the stored credential and certificate kept unless new ones came, and only for the
    /// same node kind. The selected kind's credential is the new one or the stored one; a
    /// credential of the other kind is left in place for validation to refuse in the kind's own
    /// words. The result is validated with the rest of the config.
    fn merge(self, old: Option<&LightningConfig>) -> Result<Option<LightningConfig>, AppError> {
        // Wrapped at once, like the passphrase: our copy is scrubbed on drop.
        let macaroon = self.macaroon.map(Zeroizing::new);
        let rune = self.rune.map(Zeroizing::new);
        if self.remove {
            return Ok(None);
        }
        let bad = |m: String| AppError(StatusCode::BAD_REQUEST, m);
        let kind = self
            .kind
            .unwrap_or_else(|| old.map(|o| o.kind).unwrap_or_default());
        let same_kind = old.filter(|o| o.kind == kind);
        let (macaroon, rune) = match kind {
            lightning::NodeKind::Lnd => {
                let macaroon = macaroon
                    .or_else(|| same_kind.map(|o| o.macaroon.clone()))
                    .unwrap_or_default();
                (macaroon, rune)
            }
            lightning::NodeKind::Cln => {
                let macaroon = macaroon.unwrap_or_default();
                let rune = rune.or_else(|| same_kind.and_then(|o| o.rune.clone()));
                (macaroon, rune)
            }
        };
        let cert = match self.cert {
            Some(pem) => Some(
                lightning::tls::cert_from_pem(&pem)
                    .map(|der| bitcoin::hex::DisplayHex::to_lower_hex_string(&der[..]))
                    .map_err(bad)?,
            ),
            None => same_kind.and_then(|o| o.cert.clone()),
        };
        Ok(Some(LightningConfig {
            kind,
            onion: self.onion.trim().to_string(),
            port: self.port,
            macaroon,
            rune,
            cert,
        }))
    }
}

fn default_auto_lock() -> u32 {
    wallet::config::AUTO_LOCK_MINUTES
}

fn default_dust_threshold() -> u64 {
    wallet::config::DUST_THRESHOLD_SATS
}

fn default_check_next_spends() -> bool {
    true
}

impl ConfigPayload {
    /// Split the payload into the passphrase (wrapped in `Zeroizing` the instant it enters our
    /// owned code, so our copy is scrubbed on drop — best effort: we can't reach serde/HTTP
    /// buffers upstream) and the validated (and normalized, D29) config. Invalid config → 400
    /// with a readable reason.
    ///
    /// `old` is the config in force (`None` at setup): the Lightning node is kept from it unless
    /// the payload changes it ([`LightningPayload::merge`]).
    pub(crate) fn into_parts(
        self,
        old: Option<&Config>,
    ) -> Result<(Zeroizing<String>, Config), AppError> {
        let passphrase = Zeroizing::new(self.passphrase);
        let old_lightning = old.and_then(|c| c.lightning.as_ref());
        let lightning = match self.lightning {
            Some(change) => change.merge(old_lightning)?,
            None => old_lightning.cloned(),
        };
        let mut config = Config {
            wallets: self.wallets,
            tor_proxy: self.tor_proxy,
            electrum_onion: self.electrum_onion,
            electrum_port: self.electrum_port,
            gap_limit: self.gap_limit,
            auto_lock_minutes: self.auto_lock_minutes,
            dust_threshold_sats: self.dust_threshold_sats,
            check_next_spends: self.check_next_spends,
            lightning,
        };
        config
            .validate()
            .map_err(|e| AppError::bad(e.to_string()))?;
        Ok((passphrase, config))
    }
}

/// `GET /api/config` body: the config with each wallet's stable id (D21), so the editor can tell
/// which wallets a save would remove or change.
#[derive(Serialize)]
pub(crate) struct ConfigView {
    pub(crate) wallets: Vec<WalletView>,
    tor_proxy: String,
    electrum_onion: String,
    electrum_port: u16,
    gap_limit: u32,
    auto_lock_minutes: u32,
    dust_threshold_sats: u64,
    check_next_spends: bool,
    /// The Lightning node, without its secrets (D45); `null` when none is connected.
    lightning: Option<LightningSettingsView>,
    /// The session's config revision ([`ConfigPayload::revision`]); read again after a 409.
    revision: u64,
}

/// Settings → Node as the page sees it (D45, D62): the node's kind and address, which of the
/// app's calls the stored credential allows, whether a certificate is pinned — **never the
/// credential or the certificate themselves**.
#[derive(Serialize)]
struct LightningSettingsView {
    kind: lightning::NodeKind,
    onion: String,
    port: u16,
    /// The calls the credential allows, in the node kind's own names (LND:
    /// `/lnrpc.Lightning/GetInfo`; Core Lightning: `getinfo`).
    calls: Vec<&'static str>,
    /// The app's calls it doesn't allow (their features say so on the Lightning tab).
    missing: Vec<&'static str>,
    cert_pinned: bool,
}

impl From<&LightningConfig> for LightningSettingsView {
    fn from(ln: &LightningConfig) -> Self {
        let allowed = ln.allowed();
        let kind = ln.kind;
        LightningSettingsView {
            kind,
            onion: ln.onion.clone(),
            port: ln.port,
            calls: allowed.map(lightning::Allowed::calls).unwrap_or_default(),
            missing: allowed
                .map(lightning::Allowed::missing)
                .unwrap_or_else(|| kind.call_names()),
            cert_pinned: ln.cert.is_some(),
        }
    }
}

/// One wallet as the editor sees it: name + descriptor, plus its id (`null` if the descriptor
/// doesn't parse — it then has no recorded history to forget), its type label and multisig flag
/// ([`wallet::config::wallet_kind`]) and its first receive address — read from the parsed descriptor
/// on the server, so the page never guesses a script type from a prefix. Display only: the
/// vault stores name, descriptor, default origin (D40), its KYC source name (D67 §1, §6) and
/// the node markers (D49), nothing more.
#[derive(Serialize)]
pub(crate) struct WalletView {
    #[serde(flatten)]
    wallet: Wallet,
    id: Option<String>,
    /// e.g. "Native SegWit", "Multisig 2-of-3 · SegWit"; `null` if the descriptor doesn't parse.
    pub(crate) kind: Option<String>,
    /// `multi`/`sortedmulti`/`multi_a`: verify addresses on the coordinator (D32).
    pub(crate) multisig: bool,
    /// Receive address 0, for comparing with the wallet or coordinator.
    pub(crate) first_address: Option<String>,
}

impl From<&Wallet> for WalletView {
    fn from(w: &Wallet) -> Self {
        let parsed = w.parsed().ok();
        let kind = parsed.as_ref().map(wallet::config::wallet_kind);
        // A bad or unnormalised stored source name reads as not named (or lower-cased), D38.
        let mut wallet = w.clone();
        wallet.origin_source = w.origin_source_name();
        WalletView {
            wallet,
            id: w.id().ok(),
            multisig: kind.as_ref().is_some_and(|k| k.multisig),
            kind: kind.map(|k| k.label),
            // Index 0 of the wallet's first chain: a change wallet's (D49) is a change address.
            first_address: w.first_address().ok().map(|(_, address)| address),
        }
    }
}

impl From<(&Config, u64)> for ConfigView {
    fn from((c, revision): (&Config, u64)) -> Self {
        ConfigView {
            wallets: c.wallets.iter().map(WalletView::from).collect(),
            tor_proxy: c.tor_proxy.clone(),
            electrum_onion: c.electrum_onion.clone(),
            electrum_port: c.electrum_port,
            gap_limit: c.gap_limit,
            auto_lock_minutes: c.auto_lock_minutes,
            dust_threshold_sats: c.dust_threshold_sats,
            check_next_spends: c.check_next_spends,
            lightning: c.lightning.as_ref().map(LightningSettingsView::from),
            revision,
        }
    }
}

/// Return the current (decrypted) config, with wallet ids and its revision, so the edit form
/// can prefill and a save can name the settings it is based on. Gated.
pub(crate) async fn get_config(
    State(state): State<Arc<AppState>>,
    creds: Creds,
) -> Result<Json<ConfigView>, AppError> {
    let (config, revision) =
        session_config_revision(&state, &creds).ok_or_else(AppError::locked)?;
    Ok(Json(ConfigView::from((config.as_ref(), revision))))
}

/// `POST /api/wallet-id` body.
#[derive(Deserialize)]
pub(crate) struct DescriptorBody {
    descriptor: String,
}

/// `POST /api/wallet-id` answer.
#[derive(Serialize)]
pub(crate) struct WalletIdView {
    pub(crate) id: String,
}

/// `POST /api/wallet-id` `{descriptor}` → `{id}`: the wallet id (D21: the canonical descriptor's
/// checksum) a descriptor the user typed would have — the very id a config save compares to
/// decide which wallets it forgets. The Settings page asks it before warning that a save
/// deletes a wallet's history, so a descriptor re-typed in an equivalent form (`84'` → `84h`)
/// is recognised as the same wallet. Read-only, no activity; a POST so the descriptor (it
/// carries the xpub) never sits in a URL — and therefore behind the Origin guard. Session
/// first (401), then the body (400 for a malformed body or a descriptor that doesn't parse,
/// with the reason; 413 past 16 KiB).
pub(crate) async fn wallet_id_of(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    body: Result<Json<DescriptorBody>, JsonRejection>,
) -> Result<Json<WalletIdView>, AppError> {
    if session_config(&state, &creds).is_none() {
        return Err(AppError::locked());
    }
    let Json(body) = body.map_err(|e| match e {
        JsonRejection::BytesRejection(_) => {
            AppError(StatusCode::PAYLOAD_TOO_LARGE, "request too large".into())
        }
        other => AppError::bad(other.body_text()),
    })?;
    let id = wallet::config::wallet_id(body.descriptor.trim()).map_err(|e| {
        AppError(
            StatusCode::BAD_REQUEST,
            format!("not a valid descriptor: {e}"),
        )
    })?;
    Ok(Json(WalletIdView { id }))
}

/// Save edited config. We re-encrypt the vault, but FIRST verify the passphrase opens the
/// current vault — otherwise a typo would re-key it to something unintended and lock the user
/// out. Wallets the edit removes (or whose descriptor changed) are forgotten from the history DB
/// (D21). The live engine is stopped first and restarted afterwards with the config now in
/// force, so neither it nor a rescan (which needs a running engine) writes during the purge
/// (D27). The vault keeps the DB key it already held (D23), read from that verifying decryption
/// (`storage::access::save_config`). Gated; invalid config (incl. a non-onion host or a non-loopback
/// proxy, D29) → 400, wrong passphrase → 403 (throttled like unlock), a save based on settings
/// that are no longer in force — its revision missing or older, or another save replaced the
/// captured config — → 409, busy → 429, an unexpected failure or a removal mark or vault write
/// that can't be written → 500. A successful save drops a labels import waiting for its confirm.
///
/// **Not cancellable.** The payload's revision is compared with the session's before
/// validation (a missing or stale revision answers 409 whatever the payload holds), and
/// validation runs before the KDF slot is taken, so the session is then checked again: if it
/// no longer owns the captured DB, the stale save answers 401; if another save replaced the
/// captured config, or the revision is not the session's current revision (settings read
/// before an earlier save, or before a lost answer), it answers 409. Either refusal happens
/// before stopping an engine or touching the vault or DB. Once those checks pass, the whole
/// sequence —
/// engine stop → passphrase check, removal mark, vault write, purge → config swap, engine
/// restart → import dropped — runs in a task of its own ([`ConfigSave::commit`], watched by [`supervise_save`]);
/// this handler only awaits that task's answer. If the browser disconnects, axum drops this
/// future — and with it only the `JoinHandle`, which detaches the task instead of cancelling it.
/// So a save never stops half-way, leaving the vault and the DB on the new config while the
/// session (and its engine and waiting import) stays on the old one. The task owns the KDF
/// permit from before the vault write until the new config is in force, which keeps an import confirm
/// (it takes the slot too) and any new unlock or setup from running in between.
pub(crate) async fn save_config(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    Json(payload): Json<ConfigPayload>,
) -> Result<StatusCode, AppError> {
    let (old, db, current_revision) =
        session_full_revision(&state, &creds).ok_or_else(AppError::locked)?;
    touch(&state);
    let revision = payload.revision;
    // A save from settings read before an earlier save is refused before validation too:
    // validation merges a Lightning change with `old` (the config in force now), so a stale
    // change could answer a misleading 400 (say, a missing macaroon after the node was
    // removed elsewhere) instead of the 409 that makes the page reload.
    if revision != Some(current_revision) {
        return Err(AppError(StatusCode::CONFLICT, SETTINGS_CHANGED.into()));
    }
    // Validation derives addresses: on the blocking pool, not a runtime worker (D44).
    let before = Arc::clone(&old);
    let (passphrase, config, forgotten) = off_runtime(move || {
        let (passphrase, config) = payload.into_parts(Some(&before))?;
        let forgotten = storage::ownership::forgotten_ids(&before, &config)
            .map_err(|e| AppError::bad(e.to_string()))?;
        Ok((passphrase, config, forgotten))
    })
    .await?;
    #[cfg(test)]
    save_validation_paused(&state).await;
    let permit = kdf_permit(&state)?;
    // Validation yielded before the slot was taken: a Lock + new unlock may have replaced the
    // session, another save may have changed this session's config, or a save that started
    // together with this one may have replaced it (its revision and config both moved). Either
    // way, this save's captured state is stale; refuse it before it can stop an engine or touch
    // the vault or DB.
    {
        let session = locked(&state.unlocked);
        let Some(u) = session.as_ref() else {
            return Err(AppError::locked());
        };
        if !Arc::ptr_eq(&u.db, &db) {
            return Err(AppError::locked());
        }
        if !Arc::ptr_eq(&u.config, &old) || revision != Some(u.config_revision) {
            return Err(AppError(StatusCode::CONFLICT, SETTINGS_CHANGED.into()));
        }
    }
    let save = ConfigSave {
        old,
        db,
        config,
        forgotten,
        passphrase,
    };
    tokio::spawn(supervise_save(state, save, permit))
        .await
        .unwrap_or_else(|e| Err(AppError::internal(e)))
}

/// 409 body when the settings a save is based on are no longer in force: its revision is
/// missing or older than the session's, or another save replaced the config during validation.
/// The page compares a save's 409 with this exact text (`settings.js` `SETTINGS_CHANGED`).
pub(crate) const SETTINGS_CHANGED: &str = "settings changed meanwhile — reload";

/// 500 body when a config save failed in a way it can't account for (a panic): the session was
/// locked, so the next unlock reads whatever the vault holds.
const SAVE_UNEXPECTED: &str = "the save failed unexpectedly; unlock again to continue";

/// One checked config save, ready to commit: the session's config and DB it started from, the
/// new config, the wallet ids it forgets, and the passphrase (scrubbed when it drops).
struct ConfigSave {
    old: Arc<Config>,
    db: Arc<Mutex<Connection>>,
    config: Config,
    forgotten: Vec<String>,
    passphrase: Zeroizing<String>,
}

/// Run [`ConfigSave::commit`] in a task of its own and watch it. A panic anywhere in the
/// sequence means we can't tell how far it got, so the session is locked (if it is still this
/// save's — [`lock_session_of`]) and the next unlock reads the vault: never a session silently
/// out of step with the vault. Itself spawned by [`save_config`], so the watch survives the
/// request too.
async fn supervise_save(
    state: Arc<AppState>,
    save: ConfigSave,
    permit: OwnedSemaphorePermit,
) -> Result<StatusCode, AppError> {
    let db = Arc::clone(&save.db);
    match tokio::spawn(save.commit(Arc::clone(&state), permit)).await {
        Ok(answer) => answer,
        Err(_) => {
            eprintln!("config: the save failed unexpectedly; session locked");
            lock_session_of(&state, &db).await;
            Err(AppError(
                StatusCode::INTERNAL_SERVER_ERROR,
                SAVE_UNEXPECTED.into(),
            ))
        }
    }
}

impl ConfigSave {
    /// The commit sequence, holding the KDF `permit` throughout: stop the engine → on the
    /// blocking pool, verify the passphrase, mark what is removed, write the vault, purge
    /// (`storage::access::save_config`) → put the config the vault now holds in force and restart
    /// the engine for it → on success, drop the waiting labels import.
    ///
    /// **The failure rule: the config in force is always the one the vault holds.** The vault
    /// write is atomic (temp file + `rename`): it replaced the vault, or left the old one. So the
    /// session switches to the new config exactly when `storage::access::save_config` succeeded, and
    /// keeps the old one on any error it returns — a wrong passphrase, a removal mark that
    /// couldn't be written, or a vault write that failed (nothing was purged yet, D44). A purge
    /// that fails after the vault write is not an error: the new config is in force, the
    /// pending-removal mark stays, and the next unlock's reconcile finishes the marked removal.
    /// Either way an engine is restarted for that
    /// config: `Engine::start` can't fail (a connection problem shows in its phase). If the
    /// blocking work itself panicked, the outcome is unknown: the session is locked.
    ///
    /// A Lock (logout, auto-lock) meanwhile takes the session away; every step that touches the
    /// session first checks it is still this DB's (`Arc::ptr_eq`), so the save brings nothing
    /// back to life and the vault write is simply what the next unlock reads. No other session
    /// can appear meanwhile: setup and unlock need the KDF slot this save holds.
    async fn commit(
        self,
        state: Arc<AppState>,
        permit: OwnedSemaphorePermit,
    ) -> Result<StatusCode, AppError> {
        let ConfigSave {
            old,
            db,
            config,
            forgotten,
            passphrase,
        } = self;
        stop_engine(take_engine(&state, &db)).await;
        // D46: the Lightning task too — nothing it has in flight may write after a purge of
        // the node's payments (a removed node). `restart_engine` restarts it.
        suspend_lightning(&state, &db);
        let paths = state.paths.clone();
        let db_for_save = Arc::clone(&db);
        let blocking = run_blocking(permit, move || {
            storage::access::save_config(&paths, &db_for_save, config, &forgotten, &passphrase)
        })
        .await;
        let (saved, permit) = match blocking {
            Ok(done) => done,
            Err(e) => {
                lock_session_of(&state, &db).await;
                return Err(e);
            }
        };
        #[cfg(test)]
        save_paused(&state).await;
        let in_force = match &saved {
            Ok(config) => Arc::new(config.clone()),
            Err(_) => old,
        };
        restart_engine(&state, &db, in_force);
        match saved {
            Ok(_) => {
                drop_pending_import(&state, &db);
                drop(permit); // the new config is in force: an import confirm may run now
                Ok(StatusCode::OK)
            }
            Err(e) => Err(signed_in_failure(e, permit).await),
        }
    }
}

/// `POST /passphrase` body. Both fields are wrapped in `Zeroizing` on arrival.
#[derive(Deserialize)]
pub(crate) struct PassphraseChange {
    current: String,
    new: String,
}

/// Change the vault passphrase (D23): decrypt the vault with `current`, check `new` (≥ 12
/// characters), re-encrypt the same contents — config and DB key — under `new`. The DB and the
/// session are untouched. Gated; wrong `current` → 403 (throttled like unlock), short `new` →
/// 400, a vault this app doesn't open → 409, busy → 429.
pub(crate) async fn change_passphrase(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    Json(body): Json<PassphraseChange>,
) -> Result<StatusCode, AppError> {
    let current = Zeroizing::new(body.current);
    let new = Zeroizing::new(body.new);
    if session_config(&state, &creds).is_none() {
        return Err(AppError::locked());
    }
    touch(&state);
    let permit = kdf_permit(&state)?;
    let paths = state.paths.clone();
    let (changed, permit) = run_blocking(permit, move || {
        storage::access::change_passphrase(&paths, &current, &new)
    })
    .await?;
    match changed {
        Ok(()) => Ok(StatusCode::OK),
        Err(e) => Err(signed_in_failure(e, permit).await),
    }
}
