# Functions, tables and singletons

**Live:** <https://crunchy000.github.io/Training/functions/>

A course on Lab's functions platform (Lab's `core/CAPABI.md`: "Calls
between functions", "Databases"), simulated in the browser. Six lessons, each in Python and in JavaScript:

1. A function: `handle(request)` / `fetch(request, env, ctx)`
2. Routes, methods and status codes
3. Calling another function: `call(...)` and `call=` on the tenant line
4. Tables of records, in Airtable's shape (`env.TABLES.Tasks`,
   `lab_db.table("Tasks")`: create, find, update, upsert, and queries
   built with `where`, `filter`, `order` and `limit`, over a select
   with a JSON filter)
5. Singletons: counters, sequences, limiters (`env.SINGLETONS`,
   `lab_db.counter`, ...)
6. Singletons: state (`get(kind, name).apply` with `when`), rooms and locks

After them come the **example apps** (`../examples/`, built into
`examples.js` by `../examples/build.mjs`): each a small app with a
walkthrough, run here as a lesson. Each language lists its own: the
examples in both, and the blogs in theirs (Flask under Python, Hono under
JavaScript). Switching language on a blog opens the other one.

Tables and singletons follow Lab main (PR 402, which also took SQL out of
Lab) (`core/DOCSTORE.md`, "The API" and
"Singletons"): each call is a REST request on the db link
(`/v0/BASE/TABLE[/RECORD]`, `/v0/BASE/batch`, `/singleton/BASE/KIND/NAME`),
parsed by the db task's own `rest.rs` and run on Lab's native document
store (`docstore/`, below), as on Lab. `lib/prelude.js` and `lib/lab_db.py`
are Lab's (main 116e78e), with only their transport changed, and with
Lab PR 503's query builder (`where`, `filter`, `order`, `limit`; Lab's
`core/DOCSTORE.md`, "The query builder") added to both and to the
store's `select` (`docstore/lab/src/tables.rs`, the only change to
Lab's source there: this copy has no indexes, so a `where` is read as
a filter would be, in the same order as on Lab).

Set aside, kept in `lessons.js` with `hidden: true`: the SQLite lessons
(a function's own database, a to-do API, batches, shared D1-style
databases, chat rooms), MongoDB-style documents, and SQL over documents
(`docsql.js`, on hold). Lab has none of those APIs any more (no SQL, no
collections), so neither does the page: they would need rewriting to
come back.

Requests go through a browser (the Kubernetes course's, `../kubernetes/web/kube/browser.js`)
with a method and a body for APIs; JSON answers are pretty-printed and fold,
with a Raw view and the response headers. The Log tab shows what each
function printed, the calls it made and each database call; the Databases
tab shows each table's records and each singleton's state.

## How it works

* `platform.js` runs each request's function from scratch on CPython 3.12
  (`python.wasm`) or QuickJS (`qjs.wasm`), synchronously, in a worker
  (`worker.js`). The function's files are at `/app`, the runtime at `/lab`.
* What a function asks of the platform it writes to a device file and reads
  the answer back: `/dev/lab/db` (the db link: a table's or a singleton's
  REST call, answered as Lab's db task answers), `/dev/lab/call` (an HTTP request for another function, run in
  the same worker), `/dev/lab/fetch`, `/dev/lab/obj` (below), `/dev/lab/respond`.
* `lib/wasi_http.py`, `lib/lab_db.py` and `lib/lab_objects.py` are Lab's
  own, with only their transport changed (a Python handler may be
  `handle(request, env)`, with `env.TABLES`, `env.DB`, `env.SINGLETONS`,
  `env.DATABASES` and `env.OBJECTS` as JS's). `lib/prelude.js` gives
  JavaScript the same bindings in the shape of Lab's jsrt prelude and a
  Cloudflare Worker's (`env.TABLES`, `env.SINGLETONS`,
  `env.DATABASES.NAME`, `env.OBJECTS`, `call`, `fetch`, `Request`,
  `Response`, `URL`, ...).
* Tables and singletons are kept in Lab's native document store:
  `docstore/lab/` is Lab's `core/guest/linux/docstore` crate, its source
  unchanged but for the query builder's `where` and `order` in
  `src/tables.rs` (above; `lab/FROM` says so), with the db task's `rest.rs`, `native.rs`, `wire.rs` and
  `fail.rs` (`docstore/update.sh LAB` copies them, and the verified
  `dockeys.rs` and `sha256.rs` the store takes from Lab's `core/src/`).
  `docstore/src/lib.rs` runs them on the crate's in-memory `Bucket` (an S3
  of the page's own), built to `docstore.wasm` (`docstore/build.sh`, Rust
  with the `wasm32-unknown-unknown` target). So a REST call is parsed,
  run and answered by Lab's own code: a record is keys in a log of
  commits and sorted runs, as on S3, and an error has Lab's code.
* What a request changed is saved to IndexedDB (the store's bucket,
  under `docstore`), so the data outlives a reload;
  "Clear this lesson's data" empties it. Rules as on Lab: a transaction is
  1 to 100 calls, a write up to 10 records, a page up to 100; 32 calls and
  32 database calls a request.
* A request that runs over 15 seconds stops the worker; the next starts a
  new one with the databases as last saved.
* A function may have an environment (`vars`, its line's `env=` file:
  `env.NAME` in both languages) and more files than its `app.js` (the
  Hono blog's `hono.js`, the Flask blog's templates), in folders too.
  Vendored packages (Flask) are fetched from `packages/` when the example
  is deployed. Python has Lab PR 407's `wasi_http.wsgi(app)`, so a Flask
  app runs as `handle = wsgi(app)`. `http://USER:PASSWORD@NAME.lab.test/` sends
  Basic credentials, as curl's `-u` does. `crypto.subtle.digest` has
  SHA-256, which Hono's `basicAuth` uses.
* Outgoing requests, object storage and tail functions, as Lab has them
  (CAPABI.md: "Outgoing requests", "Object storage"; README: "Tail
  functions"), for the examples: `fetch` (`fetch=N` on the line) through
  `/dev/lab/fetch`, where the course's internet is the tenant's own
  functions at `http://NAME.lab.test/` and anything else is
  `destination-not-found`; `env.OBJECTS` / `lab_objects` (`obj=N`) through
  `/dev/lab/obj`, the tenant's objects kept with the databases in
  IndexedDB; and `tail=NAME`, the function's log posted to its tail as a
  batch (`POST /tail`) after each request, where Lab waits up to a second.
  A tail takes no requests from the browser, as Lab's gateway gives none.
* A request from the browser for an address outside `*.lab.test` (where
  a redirect leads) gets a page saying where it would have gone.

`node functions/test.mjs _site` (after `docstore/build.sh` and `./site.sh`, with Playwright)
checks every lesson's requests in Node and in Chromium.
