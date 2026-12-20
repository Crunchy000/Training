# Functions, tables and singletons

**Live:** <https://crunchy000.github.io/Training/functions/>

A course on Lab's functions platform (Lab's `core/CAPABI.md`: "Calls
between functions", "Databases"), simulated in the browser. Six lessons, each in Python and in JavaScript:

1. A function: `handle(request)` / `fetch(request, env, ctx)`
2. Routes, methods and status codes
3. Calling another function: `call(...)` and `call=` on the tenant line
4. Tables of records, in Airtable's shape (`env.TABLES.Tasks`,
   `lab_db.table("Tasks")`: create, find, update, upsert, select with a
   JSON filter)
5. Singletons: counters, sequences, limiters (`env.SINGLETONS`,
   `lab_db.counter`, ...)
6. Singletons: state (`get(kind, name).apply` with `when`), rooms and locks

Tables and singletons follow Lab PR 402 (`core/DOCSTORE.md`, "The API" and
"Singletons"): each call is a REST request on the db link
(`/v0/BASE/TABLE[/RECORD]`, `/v0/BASE/batch`, `/singleton/BASE/KIND/NAME`),
parsed by the db task's own `rest.rs` and run on Lab's native document
store (`docstore/`, below), as on Lab. `lib/prelude.js` and `lib/lab_db.py`
carry PR 402's bindings, with only their transport changed.

Set aside, kept in `lessons.js` with `hidden: true` (delete that line to
bring one back):

* the SQLite lessons (a function's own database, a to-do API, batches,
  shared D1-style databases, chat rooms), still checked in Node;
* Documents: MongoDB-style collections (`env.DOCS`), replaced by tables
  (still run on the native store, and checked in Node);
* SQL over documents (`docsql.js`), on hold while Lab's SQL API is; its
  engine follows Lab's preview shape (`sql(text, [values], { scan })` ->
  `{ columns, rows, plan }`) but reads SQLite tables, so it does not see
  the native store's collections; its lesson isn't updated or checked.

Requests go through a browser (the Kubernetes course's, `../kubernetes/web/kube/browser.js`)
with a method and a body for APIs; JSON answers are pretty-printed and fold,
with a Raw view and the response headers. The Log tab shows what each
function printed, the calls it made and each database call; the Databases
tab shows each collection's documents and each durable object's state.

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
* Documents and durable objects are kept in Lab's native document store:
  `docstore/lab/` is Lab's `core/guest/linux/docstore` crate, its source
  unchanged (`docstore/update.sh LAB` copies it, with the verified
  `dockeys.rs` and `sha256.rs` it takes from Lab's `core/src/`), and
  `docstore/src/lib.rs` runs it on the crate's in-memory `Bucket` (an S3
  of the page's own), built to `docstore.wasm` (`docstore/build.sh`, Rust
  with the `wasm32-unknown-unknown` target). So a collection is keys in a
  log of commits and sorted runs, as on S3, not a table; a filter means
  what it means on Lab and fails with the same code; and a batch that
  mixes SQL and document calls is refused, as Lab's db task refuses it
  (`LAB_MIXED`).
* SQL (the set-aside lessons) runs on SQLite (sql.js, bundled by
  `kubernetes/build.sh` into `sqlite.js` and `sqlite.wasm`).
* What a request changed is saved to IndexedDB (each SQL database, and
  the store's bucket under `docstore`), so the data outlives a reload;
  "Clear this lesson's data" empties it. Rules as on Lab: a batch is one
  transaction of 1 to 100 statements; `BEGIN`, `ATTACH` and a PRAGMA that
  sets something are refused; 32 calls and 32 database calls a request.
* A request that runs over 15 seconds stops the worker; the next starts a
  new one with the databases as last saved.
* Outgoing `fetch` and object storage are not simulated.

`node functions/test.mjs _site` (after `docstore/build.sh` and `./site.sh`, with Playwright)
checks every lesson's requests in Node and in Chromium.
