# Training

Hands-on courses that run in the browser.

**Live:** <https://crunchy000.github.io/Training/>

| Course | Live | Source |
|---|---|---|
| Kubernetes: a cluster in your browser | <https://crunchy000.github.io/Training/kubernetes/> | [`kubernetes/`](kubernetes/README.md) |

The Kubernetes course is a simulated three-node cluster with real Python,
Ruby and JavaScript (QuickJS) apps, compiled to WebAssembly and run by the
browser. See [kubernetes/README.md](kubernetes/README.md).

`site/` is the landing page; `.github/workflows/kubernetes.yml` builds,
tests and publishes everything to GitHub Pages on every push to `main`.
