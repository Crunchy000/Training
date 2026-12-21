# Kubernetes course: a cluster in your browser

**Live:** <https://crunchy000.github.io/Training/kubernetes/>, built and
deployed by `.github/workflows/kubernetes.yml` on every push to `main`.

A hands-on course with lessons on the left (stages with goals checked
against the cluster), an Editor, a live Cluster view and a Browser, and a
terminal with `docker`, `kubectl`, `yamllint`, `curl` and `pip`. Nothing is
installed and nothing leaves the page (except `pip install`, which fetches
from PyPI).

```sh
./build.sh          # fetch the interpreters, bundle the page's libraries, run the Node checks
./build.sh serve    # the same, then open http://localhost:8000
```

Needs Node 22 and curl. No compiler: everything is JavaScript, plus three
prebuilt WebAssembly binaries.

## What is real and what is simulated

**Simulated, in page JavaScript:** the control plane (object store,
deployment, replica set, endpoint and Gateway API controllers, scheduler,
kubelet), the registry, the CLIs (`docker`, `kubectl`, `curl`, `http`,
`yamllint`, `pip`) and the network. Nothing goes over a socket: curl's
request is handed to the target as an object. The CLIs are written from the
Docker, kubectl, curl and HTTPie references, not taken from those projects;
manifests are parsed with js-yaml (pinned), so standard YAML works
unchanged.

**Real:** the programs in the containers. `python` is CPython 3.12, `ruby`
is CRuby 3.4 (with its standard library; no gems) and `qjs` is QuickJS-ng 0.18, each an unmodified prebuilt
WASI 0.1 build compiled to WebAssembly, run by the browser itself. Their
WASI calls (files, clock, stdin and stdout, environment) are answered by
[`@bjorn3/browser_wasi_shim`](https://github.com/bjorn3/browser_wasi_shim)
over an in-memory copy of the container's disk (`web/wasi.js`).

**In between:** the shell commands (`ls`, `cat`, `mkdir`, `grep`, `rg`,
`sort`... `web/coreutils.js`) are JavaScript versions of the coreutils,
and the shell itself (pipes, redirects, quotes, `;` and `&&`) is
`web/shell.js`.

Each worker node (`lab-worker`, `lab-worker2`, `lab-worker3`) is a Web
Worker, and so are the build node and the terminal. A program runs to its
end inside its worker; one that runs past its time limit (10 s) is stopped
by terminating the worker, which is also how `docker stop lab-worker3`
takes a node down.

This course began in [Crunchy000/Lemmas](https://github.com/Crunchy000/Lemmas)
(`core/wasm`), where it ran on that project's verified isolation core. It
no longer uses any of it.

## Files

| File | Role |
|---|---|
| `web/index.html`, `web/app.js`, `web/style.css` | The page: lessons, Editor, Cluster, Browser, Terminal and Logs |
| `web/kube/` | The lab: `node.js` / `node-worker.js` (a node: a Web Worker that runs commands), `runtime.js` (containers, CGI), `image.js` (images, Dockerfile builder, registry), `cluster.js` (control plane and kubelet), `net.js` (names and routing), `kubectl.js`, `cli.js` (docker, curl, http), `pip.js`, `samples.js`, `view.js` (the live cluster view and logs), `browser.js` (the Browser tab), `lint.js` (`yamllint`, and the editor's YAML checks), `course.js` (the lessons) |
| `web/host.js` | Runs a command: an interpreter (`wasi.js`) or one of the coreutils |
| `web/wasi.js` | Runs a WASI 0.1 program on a disk image |
| `web/coreutils.js` | The shell commands, in JavaScript |
| `web/vfs.js` | The disk: one byte string per container, and its limits (64 MiB, 16 MiB a file, 4096 entries) |
| `web/shell.js` | Pipes, redirects and quoting |
| `web/term.js` | The terminal (xterm.js) and the disk saved in IndexedDB |
| `fetch.sh`, `pack.mjs` | Fetch `python.wasm`, `ruby.wasm` and `qjs.wasm` into `web/`, pinned by URL and SHA-256, and pack Ruby's standard library into `web/ruby-lib.img.gz`, a disk image mounted read-only when ruby runs (none committed) |
| `yaml.js`, `wasi-shim.js`, `editor.js`, `package.json` | The page's libraries (js-yaml, browser_wasi_shim, CodeMirror 6), pinned in `package-lock.json` and bundled into `web/` by `build.sh` |
| `test/coreutils.mjs` | The coreutils, the shell, the disk limits and the three interpreters, under Node |
| `test/kube.mjs`, `test/pip.mjs`, `test/kube-storage.mjs`, `test/kube-nodes.mjs`, `test/kube-course.mjs` | The lab under Node |
| `test/browser-kube.mjs` | The course page in headless Chromium (needs playwright) |
| `../site.sh`, `../stamp.py` | Stage the whole site (this course at `/kubernetes/`) and version its references |

## The lab

A training environment in a web page: `docker` / `podman` / `buildah`,
a registry, `kubectl` against a three-node cluster, and `curl` / `http`.
The sample apps, Dockerfiles and manifests are written to `k8s/` on the
disk the first time the page runs (`k8s/README.txt` walks through them).

```
  docker build -t registry.lab/hello-py:v1 k8s/hello-py    # FROM python:3.12, WORKDIR, COPY, ENV, EXPOSE, CMD
  docker push registry.lab/hello-py:v1
  yamllint k8s/manifests                                    # YAML syntax and style, and manifest mistakes
  kubectl apply -f k8s/manifests                            # Namespace, Deployments, Services, Gateway, HTTPRoute
  curl http://hello-py.demo/api                             # service DNS name -> a pod -> one task
  curl -v http://hello-rb.lab.test/                         # Gateway -> HTTPRoute -> service -> pod
  browse http://hello-py.lab.test/                          # the same, as a page in the Browser tab
```

**The page.** The tutorial sits on the left. The main pane has tabs for
the Editor, the live Cluster view and a Browser; the bottom pane has the
Terminal and the pod Logs, with a splitter between them. Below 1100 px the
panes stack. The Browser (`web/kube/browser.js`) sends its requests through
the same in-page network as `curl`, with `Accept: text/html`, so the sample
apps answer it with an HTML page and curl with plain text. A page is shown
in an `<iframe sandbox="allow-scripts allow-forms">` (no
`allow-same-origin`, so an opaque origin that cannot touch the course page
or its storage), with a Content-Security-Policy that allows no
network at all. Its stylesheets, images and scripts are fetched through the
lab and inlined; links and forms are posted back as plain URLs, and a
script that navigates the frame elsewhere is put back.

**Images.** An image is a config plus one disk image of files
(`web/vfs.js`: at most 64 MiB, 16 MiB a file, 4096 entries). A build node
runs `docker build` and `docker run`; `RUN` runs its command in the image
being built. Base images: `python:3.12`, `ruby:3.4` and `quickjs:0.18`
(the interpreter plus the coreutils), `busybox` (the coreutils alone) and
`scratch`.

**Two kinds of container.** A container with a port (`containerPort` or
`EXPOSE`) is a server: each request runs its command once as a task, CGI
style (RFC 3875: the request in the environment, the body on stdin, the
response on stdout), with the pod's disk carried between requests. A
Python request takes about 60 ms. The kubelet sends one check request at
start (the readiness probe's path, or `/`); a failure is a restart and
`CrashLoopBackOff`. A container without a port is a process: one run
with no time limit, in a worker of its own so `kubectl delete` can
stop it; its output reaches `kubectl logs` when it ends. Why CGI: the
interpreters are WASI 0.1 programs, and WASI 0.1 cannot open a socket. The
Python and Ruby sample apps serve HTTP themselves when they are not run as
CGI, so the same Dockerfiles work under real Docker.

**Working directory.** The WASI libcs in these programs start in `/`. For
`WORKDIR` the runtime makes a relative script or path argument absolute,
and the Python and Ruby base images carry a two-line start-up hook
(`/etc/lab/sitecustomize.py` via `PYTHONPATH`, `/etc/lab/chdir.rb` via
`RUBYOPT`) that changes directory. QuickJS has no such hook: a script
opens its files by absolute path.

**kubectl:** apply / create / delete (`-f FILE|DIR|-`), get (`-o
wide|yaml|json|name|jsonpath`, `-l`, `-A`, `--show-labels`), describe,
logs, exec, run, expose, scale, set image, rollout
status|restart|history|undo, wait, label, taint, cordon / uncordon /
drain, config set-context --current --namespace; `kubectl help` in the
terminal lists them all, and `kubectl api-resources` the kinds
(Deployments, Services, the Gateway API, ConfigMaps and Secrets, volumes
and claims, Jobs and CronJobs, DaemonSets and more).

**Not yet:** sockets between programs, `kubectl logs -f` and live process
output, saving the cluster across page reloads.

Checks: `test/kube.mjs` (Node: build, push, `ErrImagePull`
before the push, rollout, spread over the nodes, services, gateway,
pod IPs, scale, rolling update and undo, drain, a crashing container, a
wrong `targetPort`, a route from a namespace the listener does not allow,
a process pod) and `test/browser-kube.mjs` (the course page in headless
Chromium: the walkthrough typed into the terminal, three node workers, a
long-running process pod stopped by `kubectl delete`, the cluster view and
its namespace filter).
