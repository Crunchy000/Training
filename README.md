# Training

Hands-on courses that run in the browser.

**Live:** <https://crunchy000.github.io/Training/>

| Course | Live | Source |
|---|---|---|
| Kubernetes: a cluster in your browser | <https://crunchy000.github.io/Training/kubernetes/> | [`kubernetes/`](kubernetes/README.md) |
| Lab functions, in three parts: Functions, Tables, Singletons | <https://crunchy000.github.io/Training/functions/> | [`functions/`](functions/README.md) |
| Playgrounds: Python, Ruby and JavaScript | <https://crunchy000.github.io/Training/playground/> | [`playground/`](playground/) |
| 3D in the page: six models that build themselves or come apart as you scroll | <https://crunchy000.github.io/Training/3d/> | [`3d/`](3d/README.md) |
| A globe of dots, with the places of a table on it | <https://crunchy000.github.io/Training/globe/> | [`globe/`](globe/README.md) |
| A launch page of animated emoji | <https://crunchy000.github.io/Training/liftoff/> | [`liftoff/`](liftoff/README.md) |
| A header of tiled emoji: a wallpaper of emoji and words you choose, alive under the pointer | <https://crunchy000.github.io/Training/emoji/> | [`emoji/`](emoji/README.md) |
| A film behind the title: three small sites, and fourteen pages each built around one film | <https://crunchy000.github.io/Training/films/> | [`films/`](films/README.md) |
| Pages lit by a gradient: one site template as a studio, an app and a record label, with a chooser of 167 gradients | <https://crunchy000.github.io/Training/gradients/> | [`gradients/`](gradients/README.md) |
| Example apps for Lab functions | On GitHub only: [`examples/`](examples/README.md) | [`examples/`](examples/README.md) |

The Kubernetes course is a simulated three-node cluster with real Python,
Ruby and JavaScript (QuickJS) apps, compiled to WebAssembly and run by the
browser. See [kubernetes/README.md](kubernetes/README.md).

The functions course is Lab's functions platform, simulated in the page:
Python and JavaScript functions that answer HTTP requests, call each other,
keep state in tables of records and singletons on Lab's own document store
(up to Lab main), and run when records change (automations), with a
browser that pretty-prints JSON. It is in three short parts (Functions,
Tables, Singletons). See [functions/README.md](functions/README.md).

The example apps (`examples/`) are small, complete apps on Lab's
functions, each with a walkthrough: a hit counter badge, a link
shortener, a ticket booth, a paste bin and an uptime checker in
JavaScript and Python, and a blog on Hono. They are read here on GitHub,
not on the course's page; the course's checks run each of them. See
[examples/README.md](examples/README.md).

The playgrounds are short examples to read, run and change (`playground/lessons.js`),
on the same three interpreters, each run in a Web Worker that is stopped
after 10 seconds.

`site/` is the landing page. `./site.sh` stages the whole site into `_site/`
(after `kubernetes/build.sh`; `./site.sh serve` serves it), and
`.github/workflows/kubernetes.yml` builds, tests and publishes it to GitHub
Pages on every push to `main`.
