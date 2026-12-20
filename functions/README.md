# Functions, documents and durable objects

**Live:** <https://crunchy000.github.io/Training/functions/>

A course on Lab's functions platform (Lab's `core/CAPABI.md`: "Calls
between functions", "Databases"), simulated in the browser. Six lessons, each in Python and in JavaScript:

1. A function: `handle(request)` / `fetch(request, env, ctx)`
2. Routes, methods and status codes
3. Calling another function: `call(...)` and `call=` on the tenant line
4. Documents: JSON with no schema (`env.DOCS`, `collection`: MongoDB's
   filters and updates, `_id`, indexes)
5. SQL over documents (prototype): `lab_db.docs_sql` / `env.DOCS.sql`, a
   read-only SELECT on one collection, as Atlas SQL (`docsql.js`)
6. Durable objects on documents (prototype): `do=NS:CLASS`, a stub per
   name whose calls run one at a time, its state one document (`lab_do.py`,
   `env.NS.get(name)`)

The SQLite lessons (a function's own database, a to-do API, batches, shared
D1-style databases, chat rooms) are set aside: `hidden: true` in
`lessons.js` keeps them, and their checks still run in Node; delete that
line to bring one back.

The two prototypes follow the shapes proposed for Lab (SQL over documents
like Atlas SQL; durable objects whose state is a document); they are not on
Lab yet, so their names may change to match it.

Requests go through a browser (the Kubernetes course's, `../kubernetes/web/kube/browser.js`)
with a method and a body for APIs; JSON answers are pretty-printed and fold,
with a Raw view and the response headers. The Log tab shows what each
function printed, the calls it made and the SQL it ran; the Databases tab
shows the tables.

## How it works

* `platform.js` runs each request's function from scratch on CPython 3.12
  (`python.wasm`) or QuickJS (`qjs.wasm`), synchronously, in a worker
  (`worker.js`). The function's files are at `/app`, the runtime at `/lab`.
* What a function asks of the platform it writes to a device file and reads
  the answer back: `/dev/lab/db` (a batch of SQL, answered as Lab's db task
  answers), `/dev/lab/call` (an HTTP request for another function, run in
  the same worker), `/dev/lab/respond`.
* `lib/wasi_http.py` and `lib/lab_db.py` are Lab's own, with only their
  transport changed; `lib/prelude.js` gives JavaScript the same bindings in
  the shape of Lab's jsrt prelude and a Cloudflare Worker's (`env.DB`,
  `env.DATABASES.NAME`, `call`, `Request`, `Response`, `URL`, ...).
* The databases are SQLite (sql.js, bundled by `kubernetes/build.sh` into
  `sqlite.js` and `sqlite.wasm`). Each one a request changed is saved to
  IndexedDB, so the data outlives a reload; "Clear this lesson's data"
  empties it. Rules as on Lab: a batch is one transaction of 1 to 100
  statements; `BEGIN`, `ATTACH` and a PRAGMA that sets something are
  refused; 32 calls and 32 database calls a request.
* A request that runs over 15 seconds stops the worker; the next starts a
  new one with the databases as last saved.
* Document calls (`{"docs": COLL, "find": ...}` entries of a batch) are
  made into SQL by Lab's own code: `docs/src/lab/` is its db task's
  `docs.rs` and `fail.rs`, unchanged (`docs/update.sh LAB` copies them),
  built to `docs.wasm` (`docs/build.sh`, Rust with the
  `wasm32-unknown-unknown` target), which runs the SQL on the page's
  sql.js database through one import, in the batch's transaction. So a
  filter means here what it means on Lab, and fails with the same code
  and hint; the Log shows each statement a call ran, beneath it.
* Outgoing `fetch` and object storage are not simulated.

`node functions/test.mjs _site` (after `docs/build.sh` and `./site.sh`, with Playwright)
checks every lesson's requests in Node and in Chromium.
