# Example apps for Lab functions

Small, complete apps built on what Lab gives a function: tables of records,
singletons, object storage, outgoing requests, calls between functions,
tail functions, and snapshots. Each one is a folder with its code, the
tenant line it needs, and a walkthrough (its `README.md`) that explains the
code, shows how to deploy it on Lab, and ends with exercises.

They go further than the
[functions course](https://crunchy000.github.io/Training/functions/), whose
lessons are one idea each: read the course first. The examples are here on
GitHub only, not on the course's page. Each still runs on the course's
simulated platform, where its checks run it (below).

| # | Example | What it shows | Languages | Runs on the simulated platform |
|---|---|---|---|---|
| 1 | [Hit counter badge](hit-counter/) | Singletons: a counter for each page, a limiter for each visitor, an SVG answer | JS, Python | Yes |
| 2 | [Link shortener](link-shortener/) | A table, filters, atomic `increment`, a slug claimed with a singleton, redirects | JS, Python | Yes |
| 3 | [Blog on Hono](blog-hono/) | A real app with a framework: routes, HTML templates, middleware, forms, an admin area behind Basic auth | JS | Yes |
| 4 | [Blog on Flask](blog-flask/) | The same blog in Python, through Lab's WSGI adapter, with Jinja templates; it can share a database with the Hono blog | Python | Yes (on Lab it needs Lab PR 407) |
| 5 | [Ticket booth](ticket-booth/) | Transactions, `increment` with `when`, never overselling | JS, Python | Yes |
| 6 | [Paste bin](paste-bin/) | Object storage for the text, a table for the index, a put that never overwrites | JS, Python | Yes |
| 7 | [Uptime checker](uptime-checker/) | Four functions: `call()` between them, outgoing `fetch`, a tail function that turns log lines into alerts, a shared database | JS, Python | Yes |
| 8 | [Table explorer](table-explorer/) | HTML pages to browse any table: paging with offsets, sorting, JSON filters, editing and deleting records, the db task's error codes | JS, Python | Yes |

The first ones use the low-level API: a plain handler, `fetch(request, env,
ctx)` in JavaScript or `handle(request, env)` in Python, with no framework.
In both languages `env` has the same bindings:

| | JavaScript | Python |
|---|---|---|
| A table of the function's own database | `env.TABLES.Links` | `env.TABLES.Links` |
| Several calls, all or nothing | `env.DB.transaction([...])` | `env.DB.transaction([...])` |
| Singletons | `env.SINGLETONS.counter("hits")` | `env.SINGLETONS.counter("hits")` |
| A shared database the line names | `env.DATABASES.blog` | `env.DATABASES.blog` |
| The tenant's object storage | `env.OBJECTS.put(key, value)` | `env.OBJECTS.put(key, value)` |
| Another function (`call=`) | `call("probe", "/run")` | `wasi_http.call("probe", "/run")` |
| An outgoing request (`fetch=`) | `fetch(url)` | `wasi_http.fetch(url)` |
| Its environment (`env=` file) | `env.GREETING` | `env.GREETING` |

Lab's own docs are the reference: `core/DOCSTORE.md` in the Lab repository
for tables, singletons and snapshots, and `core/CAPABI.md` for everything
else a function can reach.

## How an example is checked

`examples/build.mjs` turns each folder's `example.json` (title, summary,
functions, and the requests to try, with the status each should answer)
and its code into `examples/examples.js`. Run it after changing an
example:

```sh
node examples/build.mjs           # write examples/examples.js
node examples/build.mjs --check   # what CI runs: is it up to date?
```

`functions/test.mjs` then runs every example's requests in both languages
on the course's simulated platform, in Node, and checks the statuses in
`example.json`.

An example with vendored packages (the Flask blog) lists their folders
under `packages` in `example.json`. They aren't committed: run the
example's `vendor.sh` first, and `build.mjs` writes their `.py` files to
`examples/packages/`, which the checks read when they deploy the example.
CI does both.
