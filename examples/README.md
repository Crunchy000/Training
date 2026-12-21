# Example apps for Lemmas functions

Small, complete apps built on what Lemmas gives a function: tables of records,
singletons, object storage, outgoing requests, calls between functions,
tail functions, and snapshots. Each one is a folder with its code, the
tenant line it needs, and a walkthrough (its `README.md`) that explains the
code, shows how to deploy it on Lemmas, and ends with exercises.

Most of them also run in the browser, as lessons of the
[functions course](https://crunchy000.github.io/Lab/functions/), under
**Examples**, in the languages they're written in: the Flask blog is
listed under Python and the Hono blog under JavaScript.

| # | Example | What it shows | Languages | Runs in the course page |
|---|---|---|---|---|
| 1 | [Hit counter badge](hit-counter/) | Singletons: a counter for each page, a limiter for each visitor, an SVG answer | JS, Python | Yes |
| 2 | [Link shortener](link-shortener/) | A table, filters, atomic `increment`, a slug claimed with a singleton, redirects | JS, Python | Yes |
| 3 | [Blog on Hono](blog-hono/) | A real app with a framework: routes, HTML templates, middleware, forms, an admin area behind Basic auth | JS | Yes |
| 4 | [Blog on Flask](blog-flask/) | The same blog in Python, through Lemmas's WSGI adapter, with Jinja templates; it can share a database with the Hono blog | Python | Yes (on Lemmas it needs Lemmas PR 407) |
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

Lemmas's own docs are the reference: `core/DOCSTORE.md` in the Lemmas repository
for tables, singletons and snapshots, and `core/CAPABI.md` for everything
else a function can reach.

## How an example becomes a lesson

`examples/build.mjs` turns each folder's `example.json` (title, summary,
functions, and the requests to try, with the status each should answer)
and its code into `functions/examples.js`, which the course page loads
after its own lessons. Run it after changing an example:

```sh
node examples/build.mjs           # write functions/examples.js
node examples/build.mjs --check   # what CI runs: is it up to date?
```

`functions/test.mjs` then runs every example's requests in both languages,
in Node and in Chromium, and checks the statuses in `example.json`.

An example with vendored packages (the Flask blog) lists their folders
under `packages` in `example.json`. They aren't committed: run the
example's `vendor.sh` first, and `build.mjs` writes their `.py` files to
`functions/packages/`, which the page fetches when it deploys the example.
CI does both.
