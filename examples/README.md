# Example apps for Lab functions

Small, complete apps built on what Lab gives a function: tables of records,
singletons, object storage, outgoing requests, calls between functions,
tail functions, and snapshots. Each one is a folder with its code, the
tenant line it needs, and a walkthrough (its `README.md`) that explains the
code, shows how to deploy it on Lab, and ends with exercises.

Most of them also run in the browser, as lessons of the
[functions course](https://crunchy000.github.io/Training/functions/), under
**Examples**.

| # | Example | What it shows | Languages | Runs in the course page |
|---|---|---|---|---|
| 1 | [Hit counter badge](hit-counter/) | Singletons: a counter for each page, a limiter for each visitor, an SVG answer | JS, Python | Yes |
| 2 | [Link shortener](link-shortener/) | A table, filters, atomic `increment`, a slug claimed with a singleton, redirects | JS, Python | Yes |
| 3 | [Blog on Hono](blog-hono/) | A real app with a framework: routes, HTML templates, middleware, forms, an admin area behind Basic auth | JS | Yes |
| 4 | Blog on Flask | The same blog in Python, through the WSGI adapter | Python | After Flask lands on Lab |
| 5 | [Ticket booth](ticket-booth/) | Transactions, `increment` with `when`, never overselling | JS, Python | Yes |
| 6 | Paste bin | Object storage for bodies, a table for the index | JS, Python | Planned |
| 7 | Uptime checker | `fetch`, `call()` between functions, a tail function | JS, Python | Planned |

The first ones use the low-level API: a plain handler, `fetch(request, env,
ctx)` in JavaScript or `handle(request, env)` in Python, with no framework.
In both languages `env` has the same bindings:

| | JavaScript | Python |
|---|---|---|
| A table of the function's own database | `env.TABLES.Links` | `env.TABLES.Links` |
| Several calls, all or nothing | `env.DB.transaction([...])` | `env.DB.transaction([...])` |
| Singletons | `env.SINGLETONS.counter("hits")` | `env.SINGLETONS.counter("hits")` |
| A shared database the line names | `env.DATABASES.blog` | `env.DATABASES.blog` |
| Its environment (`env=` file) | `env.GREETING` | `env.GREETING` |

Lab's own docs are the reference: `core/DOCSTORE.md` in the Lab repository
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
