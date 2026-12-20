# Training

Hands-on courses that run in the browser.

**Live:** <https://crunchy000.github.io/Training/>

| Course | Live | Source |
|---|---|---|
| Kubernetes: a cluster in your browser | <https://crunchy000.github.io/Training/kubernetes/> | [`kubernetes/`](kubernetes/README.md) |
| Playgrounds: Python, Ruby and JavaScript | <https://crunchy000.github.io/Training/playground/> | [`playground/`](playground/) |

The Kubernetes course is a simulated three-node cluster with real Python,
Ruby and JavaScript (QuickJS) apps, compiled to WebAssembly and run by the
browser. See [kubernetes/README.md](kubernetes/README.md).

The playgrounds are short examples to read, run and change (`playground/lessons.js`),
on the same three interpreters, each run in a Web Worker that is stopped
after 10 seconds.

`site/` is the landing page. `./site.sh` stages the whole site into `_site/`
(after `kubernetes/build.sh`; `./site.sh serve` serves it), and
`.github/workflows/kubernetes.yml` builds, tests and publishes it to GitHub
Pages on every push to `main`.
