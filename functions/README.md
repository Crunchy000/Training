# Lab functions: a course in three parts

**Live:** <https://crunchy000.github.io/Training/functions/>

A course on Lab's functions platform (Lab's `core/CAPABI.md`: "Calls
between functions", "Databases"; `core/DOCSTORE.md`), simulated in the
browser. It is in three parts, each a short course of its own, so that
nobody meets twenty lessons at once:

**Functions** (<https://crunchy000.github.io/Training/functions/>)

1. A function: `handle(request)` / `fetch(request)`
2. Routes and status codes
3. Methods and JSON bodies
4. Calling another function: `call(...)` and `call=` on the tenant line

**Tables** (<https://crunchy000.github.io/Training/functions/#tables>)

1. Records (`create`, `all`, `find`)
2. Queries (`where`, `filter`, `order`, `limit`)
3. Changing records (`update`, `increment`, `delete`)
4. Change it only if (`update` with `when`)
5. Field rules (a type, required, unique)
6. Links
7. Lookups
8. Formulas
9. Attachments
10. Totals (a rollup)
11. Automations: a function's `automation(event)` run for each new record

**Singletons** (<https://crunchy000.github.io/Training/functions/#singletons>)

1. Counters and sequences
2. Rate limits
3. Your own state (`apply` with `when`)
4. Rooms
5. Locks

How the lessons are written (`lessons.js`):

* One idea each, in plain words, with one function of about 10 to 30
  lines (the calls lesson has two).
* Each request to try says what it does ("Ada books it", "Grace tries to
  book it: 409"), and shows its status once pressed.
* The text shows the chosen language's names only (an element with class
  `py` or `js` in a lesson's text).
* **Fixed data.** The table and singleton lessons write values that are
  in the code, never what a request sends: passing a request's body to
  `create` lets a caller set any field, so the lessons don't show it
  (`test.mjs` checks that none reads a body or a query). Reading a body
  and checking it is the functions part's third lesson.

The **example apps** (`../examples/`) are no longer on the page: they are
read on GitHub, each with a walkthrough. `test.mjs` still runs them on
the simulated platform, from `../examples/examples.js`.

Tables, singletons and automations follow Lab main (403b764, after PR
510) (`core/DOCSTORE.md`, "The API", "Field rules", "Links", "Formula
fields", "Rollups", "Attachments", "Singletons" and "Automations"): each
call is a REST request on the db link (`/v0/BASE/TABLE[/RECORD]`,
`/v0/BASE/batch`, `/attachments/BASE/ID`, `/singleton/BASE/KIND/NAME`,
`/automations/BASE[/NAME]`, `/events/BASE/ID`), parsed by the db task's
own `rest.rs` and `autos.rs` and run on Lab's native document store
(`docstore/`, below), as on Lab. `lib/prelude.js` (its database part),
`lib/lemmas_db.py`, `lib/lemmas_objects.py` and `lib/wasi_http.py` are
Lab's (main 403b764), with only their transport changed. As on Lab
since its PR 428, the names a function sees are Lemmas's: `lemmas_db`,
`lemmas_objects`, error codes `LEMMAS_*`, headers `X-Lemmas-*` and the
`lemmas` tool.

Set aside, kept in `lessons.js` with `hidden: true`: the SQLite lessons
(a function's own database, a to-do API, batches, shared D1-style
databases, chat rooms), MongoDB-style documents, and SQL over documents
(`docsql.js`, on hold). Lab has none of those APIs any more (no SQL, no
collections), so neither does the page: they would need rewriting to
come back.

Requests go through a browser (the Kubernetes course's, `../kubernetes/web/kube/browser.js`)
with a method and a body for APIs; JSON answers are pretty-printed and fold,
with a Raw view and the response headers. The Log tab shows what each
function printed, the calls it made and each database call. The Databases
tab shows each table as a grid, as the Lab console's Tables view does: a
column for each field with its kind and rules, a link by its record's
name, files and ticks as chips. The cells are drawn by the console's own
field code (`console/fields.js` and `ui.js`, Lab's `core/console/web`
copies, unchanged; `docstore/update.sh` brings them up to date), and the
grid's styles are its `.sheet`. It is read-only here: the console's
editing, sorting and filtering are not in the page. Singletons are a
grid of their own (kind, name, state).

## How it works

* `platform.js` runs each request's function from scratch on CPython 3.12
  (`python.wasm`) or QuickJS (`qjs.wasm`), synchronously, in a worker
  (`worker.js`). The function's files are at `/app`, the runtime at `/lab`.
* What a function asks of the platform it writes to a device file and reads
  the answer back: `/dev/lab/db` (the db link: a table's or a singleton's
  REST call, answered as Lab's db task answers), `/dev/lab/call` (an HTTP request for another function, run in
  the same worker), `/dev/lab/fetch`, `/dev/lab/obj` (below), `/dev/lab/respond`.
* `lib/wasi_http.py`, `lib/lemmas_db.py` and `lib/lemmas_objects.py` are Lab's
  own, with only their transport changed (a Python handler may be
  `handle(request, env)`, with `env.TABLES`, `env.DB`, `env.SINGLETONS`,
  `env.DATABASES` and `env.OBJECTS` as JS's). `lib/prelude.js` gives
  JavaScript the same bindings in the shape of Lab's jsrt prelude and a
  Cloudflare Worker's (`env.TABLES`, `env.SINGLETONS`,
  `env.DATABASES.NAME`, `env.OBJECTS`, `call`, `fetch`, `Request`,
  `Response`, `URL`, ...).
* Tables and singletons are kept in Lab's native document store:
  `docstore/lab/` is Lab's `core/guest/linux/docstore` crate, its source
  unchanged (`lab/FROM` says which commit), with the db task's `rest.rs`,
  `native.rs`, `wire.rs`, `fail.rs` and `autos.rs` (`docstore/update.sh
  LAB` copies them, and the verified `dockeys.rs`, `docconflict.rs` and
  `sha256.rs` the store takes from Lab's `core/src/`).
  `docstore/src/lib.rs` runs them on the crate's in-memory `Bucket` (an S3
  of the page's own), built to `docstore.wasm` (`docstore/build.sh`, Rust
  with the `wasm32-unknown-unknown` target). So a REST call is parsed,
  run and answered by Lab's own code: a record is keys in a log of
  commits and sorted runs, as on S3, and an error has Lab's code. After
  each request the page does the db task's upkeep: the fields' indexes,
  the rollups and the lookup fields brought up to date, then the log
  flushed and compacted. A bucket saved by an older copy of the store
  (before this update) loads as it was.
* Automations, as Lab's db task sends them: once a request's answer is
  back, the events its writes made, and whatever a sweep finds due
  (schedules, alarms, tries again), go to their functions as a `POST`
  with `Lemmas-Event`, through `run`, as a visitor's request would; the
  function's status goes back to the store (2xx done; 408, 429 or 5xx
  again later; else given up). An automation's function is checked as
  Lab checks it, against registry lines the page writes (it must have the
  database on its line). Events an event's function makes go in a next
  round, up to 8. The page has no clock running between requests, so a
  schedule fires on the first request after it is due. `lib/run.js` and
  `lib/run.py` give an event to the handler's `automation(event, env)`
  after checking it (`eventOf` / `lemmas_db.event_of`), as jsrt and
  serve.py do.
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
  `destination-not-found`; `env.OBJECTS` / `lemmas_objects` (`obj=N`) through
  `/dev/lab/obj`, the tenant's objects kept with the databases in
  IndexedDB; and `tail=NAME`, the function's log posted to its tail as a
  batch (`POST /tail`) after each request, where Lab waits up to a second.
  A tail takes no requests from the browser, as Lab's gateway gives none.
* A request from the browser for an address outside `*.lab.test` (where
  a redirect leads) gets a page saying where it would have gone.

`node functions/test.mjs _site` (after `docstore/build.sh` and `./site.sh`, with Playwright)
checks every lesson's requests in Node and in Chromium.
