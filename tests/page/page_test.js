// Page-logic tests for the dashboard's script (src/web/app/, served as /app.js) under macOS
// JavaScriptCore (no browser needed):
//
//   osascript -l JavaScript tests/page/page_test.js "$PWD"
//
// A small DOM stand-in replaces the browser; `fetch` and `EventSource` answer with REAL
// responses captured from the fake-node end-to-end run (tests/page/fixtures — public BIP84
// test-vector data only). Prints one line per check; exits 1 if any fails (2 on an error).
// The entry point: tests/page/harness.js (the DOM stand-in, browser globals, boot), then the
// sections in tests/page/sections/ — together one function body, as one file would be.
ObjC.import("Foundation");
ObjC.import("stdlib");
const NS = $; // the ObjC bridge (`$` is the DOM helper inside the harness)

function readFile(path) {
  const s = NS.NSString.stringWithContentsOfFileEncodingError(path, NS.NSUTF8StringEncoding, null);
  if (s.isNil()) throw new Error(`cannot read ${path}`);
  return s.js;
}

// The sections, in order: every tests/page/sections/NN-<area>.js.
function sections(dir) {
  const names = ObjC.deepUnwrap(NS.NSFileManager.defaultManager.contentsOfDirectoryAtPathError(dir, null));
  return names.filter(n => /^\d\d-[a-z-]+\.js$/.test(n)).sort();
}

// One function body, as one file: the harness, then every section inside one async function
// (a name a section sets is there for the next), then the report.
function run(argv) {
  const root = argv[0];
  const page = `${root}/tests/page`;
  const body = [readFile(`${page}/harness.js`), "  return (async () => {\n",
    ...sections(`${page}/sections`).map(n => readFile(`${page}/sections/${n}`)),
    "    report();\n  })().catch(fail);\n"].join("");
  return new Function("root", body)(root);
}
