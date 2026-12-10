// Screenshot driver for tools/screenshots.sh — not meant to be run by hand.
//
//   osascript -l JavaScript tools/capture.js <plan.json> <out-dir>
//
// Opens ONE off-screen WKWebView (a non-persistent data store: no cookies or local storage
// reach disk, nothing of a normal browser is touched) and runs the plan's steps in order:
//
//   { "load": "http://127.0.0.1:<port>/#coins" }   navigate and wait for the load
//   { "js": "…", "wait": 1.5 }                     run page JS, then let the page settle
//   { "until": "…js expression…", "timeout": 20 }  poll until the expression is truthy
//   { "shot": "name", "height": 900 | "full", "clip": "#css-selector", "if": "…js…",
//     "width": 390, "until": "…js…", "timeout": 30, "optional": true }
//                                                  save <out-dir>/<name>.png (1280 px wide CSS,
//                                                   or "width" — e.g. a phone; the next shot
//                                                   is 1280 again)
//
// Page JS runs inside a block with three helpers: `$(id)`, `click(element)` and `pill()` (the
// status pill's text). An "until" step with "optional": true just moves on when it times out.
//
// A shot's "until" is for a short-lived state (a pill that changes on its own): the condition
// must hold just before the snapshot and still hold just after it, or the image is thrown away
// and the shot waits for the state again, until "timeout" (default 30 s) runs out. Then the run
// fails, or with "optional": true the shot is skipped; a wrong state is never saved.
//
// A "clip" shot grows the window immediately before every snapshot until the whole element (plus
// its "pad") fits, so the image never cuts the element off; the window is never shrunk for a clip.
//
// Every URL must be http://127.0.0.1 — the script refuses anything else.
//
// Before every shot it checks the page's images (D51): one that is on screen but didn't load
// (`complete` with `naturalWidth` 0 — e.g. an <img src> to a gated route, which gets a 401 for
// want of the page key) fails the run, naming the shot and the image.
ObjC.import("Cocoa");
ObjC.import("WebKit");

const WIDTH = 1280;
const HELPERS = "const $ = id => document.getElementById(id); const click = el => el && el.click(); " +
  "const pill = () => document.getElementById('pill-text').textContent;";
const inPage = source => `{ ${HELPERS}\n${source}\n}`;

function readFile(path) {
  const s = $.NSString.stringWithContentsOfFileEncodingError(path, $.NSUTF8StringEncoding, null);
  if (s.isNil()) throw new Error(`cannot read ${path}`);
  return s.js;
}

// Spin the run loop until `done()` is true or `seconds` pass.
function spin(done, seconds) {
  const end = Date.now() + seconds * 1000;
  while (!done() && Date.now() < end) {
    $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.05));
  }
  return done();
}

function run(argv) {
  const plan = JSON.parse(readFile(argv[0]));
  const outDir = argv[1];
  $.NSApplication.sharedApplication.setActivationPolicy($.NSApplicationActivationPolicyProhibited);

  const config = $.WKWebViewConfiguration.alloc.init;
  config.websiteDataStore = $.WKWebsiteDataStore.nonPersistentDataStore;
  const frame = $.NSMakeRect(0, 0, WIDTH, 900);
  const web = $.WKWebView.alloc.initWithFrameConfiguration(frame, config);
  // An off-screen window, so layout, timers and snapshots behave as on screen.
  const win = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer(
    $.NSMakeRect(-4000, -4000, WIDTH, 900), $.NSWindowStyleMaskBorderless,
    $.NSBackingStoreBuffered, false);
  win.contentView = web;
  win.orderBack(null);

  function evalJS(source) {
    let finished = false, value = null, error = null;
    web.evaluateJavaScriptCompletionHandler(source, (result, err) => {
      if (err && !err.isNil()) error = ObjC.unwrap(err.localizedDescription);
      else if (result && !result.isNil()) value = ObjC.deepUnwrap(result);
      finished = true;
    });
    spin(() => finished, 30);
    if (error) throw new Error(`js failed: ${error}\n  in: ${source.slice(0, 200)}`);
    return value;
  }

  let width = WIDTH, current = 900;
  function resize(height) {
    const r = $.NSMakeRect(0, 0, width, height);
    win.setContentSize($.NSMakeSize(width, height));
    web.frame = r;
    current = height;
    spin(() => false, 0.4);
  }

  // The images on screen that didn't load: visible <img> with nothing decoded.
  const BROKEN = `[...document.images].filter(i => i.getClientRects().length > 0 &&
    getComputedStyle(i).visibility !== "hidden" && i.complete && i.naturalWidth === 0)
    .map(i => (i.id ? "#" + i.id + " " : "") + (i.getAttribute("src") || "(no src)"))`;
  function checkImages(name) {
    // Let the ones still loading finish first (up to 5 s).
    spin(() => evalJS("[...document.images].every(i => i.complete)"), 5);
    const broken = evalJS(BROKEN) || [];
    if (broken.length) {
      throw new Error(`shot ${name}: a broken image on screen: ${broken.join(", ")} — an image ` +
        "from a gated route must be fetched through api() (the page key header), not <img src>");
    }
  }

  // The clip's rectangle in the window: [x, y, width, height], the element plus its padding.
  function clipRect(step) {
    return evalJS(`(() => { const b = document.querySelector(${JSON.stringify(step.clip)})
      .getBoundingClientRect(); const p = ${step.pad || 8};
      return [b.left - p, b.top - p, b.width + 2 * p, b.height + 2 * p]; })()`);
  }

  function snapshot(conf, name) {
    let image = null;
    web.takeSnapshotWithConfigurationCompletionHandler(conf, (img, err) => {
      if (err && !err.isNil()) throw new Error(ObjC.unwrap(err.localizedDescription));
      image = img;
    });
    if (!spin(() => image !== null, 30)) throw new Error(`snapshot ${name} timed out`);
    return image;
  }

  function shot(step) {
    const w = step.width || WIDTH;
    if (w !== width) {
      width = w;
      resize(900); // re-layout at the new width before measuring anything
    }
    checkImages(step.shot);
    let height = step.height || (step.clip ? null : 900);
    if (height === "full") {
      resize(900);
      height = Math.ceil(evalJS("document.documentElement.scrollHeight"));
    }
    if (height) resize(height);
    const holds = () => step.until === undefined || !!evalJS(inPage(step.until));
    const end = Date.now() + (step.timeout || 30) * 1000;
    let image = null;
    while (image === null) {
      const left = end - Date.now();
      if (left <= 0 || !spin(holds, left / 1000)) {
        if (step.optional) { console.log(`skipped ${step.shot} (state never held)`); return; }
        throw new Error(`shot ${step.shot}: timed out waiting for: ${step.until}`);
      }
      const conf = $.WKSnapshotConfiguration.alloc.init;
      if (step.clip) {
        let r = clipRect(step);
        if (r[1] + r[3] > current) { // the whole element fits this attempt, too
          resize(Math.ceil(r[1] + r[3]));
          r = clipRect(step);
        }
        conf.rect = $.NSMakeRect(r[0], r[1], r[2], r[3]);
      }
      const taken = snapshot(conf, step.shot);
      if (holds()) image = taken; // else the state changed during the snapshot: take it again
      else console.log(`retake ${step.shot}: the state changed during the snapshot`);
    }
    const tiff = image.TIFFRepresentation;
    const rep = $.NSBitmapImageRep.imageRepWithData(tiff);
    const png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $());
    const path = `${outDir}/${step.shot}.png`;
    if (!png.writeToFileAtomically(path, true)) throw new Error(`cannot write ${path}`);
    console.log(`shot ${step.shot}`);
  }

  for (const step of plan) {
    if (step.load !== undefined) {
      if (!/^http:\/\/127\.0\.0\.1:\d+\//.test(step.load)) throw new Error(`refusing ${step.load}`);
      web.loadRequest($.NSURLRequest.requestWithURL($.NSURL.URLWithString(step.load)));
      spin(() => false, 0.3);
      if (!spin(() => !web.isLoading, 30)) throw new Error(`load timed out: ${step.load}`);
      spin(() => false, step.wait ?? 1);
    } else if (step.js !== undefined) {
      evalJS(inPage(step.js));
      spin(() => false, step.wait ?? 0.8);
    } else if (step.shot !== undefined) {
      if (step.if === undefined || evalJS(inPage(step.if))) shot(step);
      else console.log(`skipped ${step.shot}`);
    } else if (step.until !== undefined) {
      const ok = spin(() => !!evalJS(inPage(step.until)), step.timeout || 20);
      if (!ok && !step.optional) throw new Error(`timed out waiting for: ${step.until}`);
      spin(() => false, step.wait ?? 0.3);
    } else if (step.log !== undefined) {
      console.log(String(evalJS(inPage(step.log))));
    }
  }
  return "";
}
