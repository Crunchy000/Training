# Functions, documents and durable objects

**Live:** <https://crunchy000.github.io/Training/functions/>

A course on Lab's functions platform (Lab's `core/CAPABI.md`: "Calls
between functions", "Databases"), simulated in the browser. Six lessons, each in Python and in JavaScript:

1. A function: `handle(request)` / `fetch(request, env, ctx)`
2. Routes, methods and status codes
3. Calling another function: `call(...)` and `call=` on the tenant line
4. Documents: JSON with no schema (`env.DOCS`, `collection`: MongoDB's
   filters and updates, `_id`, indexes)
5. Durable objects: counters, sequences, limiters
6. Durable objects: state (`object(...).apply` with `when`), rooms and locks

The durable objects follow Lab's preview shapes (Lab PR 396: `env.DURABLE`,
`lab_db.durable`), whose bindings aren't wired on Lab yet; here
`durable.js` keeps each object as a document of the database's `durable`
collection, and `object(...).apply` runs Lab's own document update.

Set aside, kept in `lessons.js` with `hidden: true` (delete that line to
bring one back):

* the SQLite lessons (a function's own database, a to-do API, batches,
  shared D1-style databases, chat rooms), still checked in Node;
* SQL over documents (`docsql.js`), on hold while Lab's SQL API is; its
  engine follows Lab's preview shape (`sql(text, [values], { scan })` ->
  `{ columns, rows, plan }`) but its lesson isn't updated or checked.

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
