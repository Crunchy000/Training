# Training

Hands-on courses that run in the browser.

**Live:** <https://crunchy000.github.io/Training/>

| Course | Live | Source |
|---|---|---|
| Kubernetes: a cluster in your browser | <https://crunchy000.github.io/Training/kubernetes/> | [`kubernetes/`](kubernetes/README.md) |
| Functions, tables and singletons | <https://crunchy000.github.io/Training/functions/> | [`functions/`](functions/README.md) |
| Playgrounds: Python, Ruby and JavaScript | <https://crunchy000.github.io/Training/playground/> | [`playground/`](playground/) |
| Example apps for Lab functions | <https://crunchy000.github.io/Training/functions/> (under Examples) | [`examples/`](examples/README.md) |

The Kubernetes course is a simulated three-node cluster with real Python,
Ruby and JavaScript (QuickJS) apps, compiled to WebAssembly and run by the
browser. See [kubernetes/README.md](kubernetes/README.md).

The functions course is Lab's functions platform, simulated in the page:
Python and JavaScript functions that answer HTTP requests, call each other,
keep state in tables of records and singletons on Lab's own document store
(up to Lab main), and run when records change (automations), with a
browser that pretty-prints JSON. See [functions/README.md](functions/README.md).

The example apps (`examples/`) are small, complete apps on Lab's
functions, each with a walkthrough: a hit counter badge, a link
shortener, a ticket booth, a paste bin and an uptime checker in
JavaScript and Python, and a blog on Hono. Each also runs in the
functions course page, as a lesson under Examples. See
[examples/README.md](examples/README.md).

The playgrounds are short examples to read, run and change (`playground/lessons.js`),
on the same three interpreters, each run in a Web Worker that is stopped
after 10 seconds.

`site/` is the landing page. `./site.sh` stages the whole site into `_site/`
(after `kubernetes/build.sh`; `./site.sh serve` serves it), and
`.github/workflows/kubernetes.yml` builds, tests and publishes it to GitHub
Pages on every push to `main`.
