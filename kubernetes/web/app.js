// The Kubernetes course page: the lessons (kube/course.js), the Editor,
// Cluster and Browser tabs, and a terminal. The terminal's commands are the
// lab's coreutils (coreutils.js, JavaScript) and three interpreters
// compiled to WebAssembly: CPython 3.12, CRuby 3.4 and QuickJS (prebuilt
// WASI 0.1 builds, run by wasi.js), each fetched the first time it is
// used. Commands run in a Web Worker that is stopped if one runs past its
// time limit; the files are one disk image, saved in this browser.
import { makeTasks, PROGRAMS } from "./host.js";
import { makeShell } from "./shell.js";
import { makeConsole, diskGet, diskPut, wireWipe } from "./term.js";
import { makeCourse } from "./kube/course.js";
import { workerNode } from "./kube/node.js";
import { makeLab } from "./kube/cli.js";
import { diskIo, SAMPLE_FILES, SAMPLE_DIRS } from "./kube/samples.js";
import { SITE_HOOK, pipArgs, pipCommand } from "./kube/pip.js";
import { makeClusterView } from "./kube/view.js";
import { makeBrowser } from "./kube/browser.js";
import { lintYaml } from "./kube/lint.js";
import { WORKERS } from "./kube/cluster.js";

const st = (id, html) => { const e = document.getElementById(id); e.replaceChildren(); e.append(...html); };
const b = (t) => { const x = document.createElement("b"); x.textContent = t; return x; };
const tx = (t) => document.createTextNode(t);
const nl = (s) => s.replace(/\r?\n/g, "\r\n");

const HELP = `The lab's terminal. Each command runs in a Web Worker that is stopped at
its 10 s time limit; the files are one disk, saved in this browser.
commands: base64 basename cat comm cp cut date dirname echo env expr factor
  false fold grep head ls mkdir mv nl od paste printf pwd rg rm rmdir seq
  sleep sort tac tail tee touch tr true uname uniq wc yes
  rg PATTERN [PATH] searches files (recursively), grep PATTERN FILE... too
interpreters (prebuilt WASI 0.1 builds, compiled to WebAssembly, fetched on first use):
  python   CPython 3.12 with its standard library (25 MB): python -c '...', python f.py
  ruby     CRuby 3.4, no standard library (25 MB): ruby -e '...', ruby f.rb
  qjs      QuickJS-ng 0.18 (1.5 MB), std and os as globals: qjs -e '...', qjs f.js
  pip      install, list, show, uninstall: pure-Python wheels from PyPI
kubernetes lab (k8s/README.txt has a walkthrough):
  docker | podman | buildah   build -t registry.lab/NAME:TAG DIR, images, push,
                              run [-d -p 8080:8080], ps, logs, exec, rm
  kubectl                     apply -f, get, describe, logs, exec, scale, set image,
                              rollout status|undo|restart, delete, drain, taint, wait...
  yamllint FILE|DIR           YAML syntax and style, and Kubernetes manifest checks
                              (also as you type a .yaml file in the editor)
  curl | http                 to services (NAME.NS), pod IPs, NodePorts, gateway
                              hostnames, localhost ports from docker run -p
  three worker nodes, each its own Web Worker; a server container runs its
  command once per request (CGI), a process container as one long run.
shell: pipes (a | b), redirects (< > >>), 'quotes', ';', history (up/down).
built in: help, clear (or cls), edit FILE (opens FILE in the Editor tab),
  browse URL (opens a page served in the cluster in the Browser tab).
editor: Save writes the file to the disk; Run (or Ctrl/Cmd-Enter) saves and
  runs it here: .py with python, .rb with ruby, .js with qjs.
`;
// The arguments an interpreter always gets in the terminal.
const ARGS = { ruby: ["--disable-gems"], qjs: ["--std"] };
const INTERPRETERS = { python: "python", python3: "python", ruby: "ruby", qjs: "qjs", quickjs: "qjs" };

// The layout: a main pane (Editor, Cluster, Browser) over a bottom pane
// (Terminal, Logs), with the tutorial beside them; on a narrow screen they
// stack. Each pane remembers its tab in this browser.
const GROUPS = { main: ["editor", "cluster", "browser"], bottom: ["terminal", "logs"] };
const BADGES = { editor: "files on the lab's disk", cluster: "pods = WebAssembly programs", browser: "pages from pods, sandboxed", terminal: "Python, Ruby, QuickJS on WASI", logs: "kubectl logs, live" };
const groupOf = (name) => Object.keys(GROUPS).find((g) => GROUPS[g].includes(name));
const cur = { main: "editor", bottom: "terminal" };
const dot = (name, on) => { const d = document.querySelector(`#tab-${name} .dot`); if (d) d.hidden = !on; };
function showTab(name, focus = false, scroll = true) {
  const g = groupOf(name);
  if (!g) return;
  cur[g] = name;
  for (const t of GROUPS[g]) {
    const b = document.getElementById("tab-" + t), on = t === name;
    b.setAttribute("aria-selected", String(on));
    b.tabIndex = on ? 0 : -1;
    document.getElementById("pane-" + t).hidden = !on;
    if (on && focus) b.focus();
  }
  dot(name, false);
  document.getElementById("badge-" + g).textContent = BADGES[name];
  try { localStorage.setItem("tab-" + g, name); } catch {}
  const w = document.getElementById("pane-" + name).closest(".win").getBoundingClientRect();
  if (scroll && (w.top < 0 || w.top > innerHeight - 120)) document.getElementById("pane-" + name).closest(".win").scrollIntoView({ block: "start", behavior: "smooth" });
}
for (const list of document.querySelectorAll(".wtabs")) {
  list.addEventListener("click", (e) => { const b = e.target.closest("[role=tab]"); if (b) showTab(b.id.slice(4)); });
  list.addEventListener("keydown", (e) => {
    const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
    const names = [...list.querySelectorAll("[role=tab]")].map((b) => b.id.slice(4));
    const g = groupOf(names[0]);
    if (d) { e.preventDefault(); showTab(names[(names.indexOf(cur[g]) + d + names.length) % names.length], true); }
  });
}
for (const g of Object.keys(GROUPS)) { try { const t = localStorage.getItem("tab-" + g); if (t && t !== cur[g]) showTab(t, false, false); } catch {} }
// The splitter between the main and bottom panes (desktop layout): drag, or
// arrow keys; the main pane's share of the height is remembered.
{
  const ide = document.querySelector(".ide"), split = document.querySelector(".ide-split");
  const set = (f) => { f = Math.min(0.8, Math.max(0.25, f)); ide.style.setProperty("--split", f.toFixed(3)); ide.style.setProperty("--main", f.toFixed(3) + "fr"); ide.style.setProperty("--bottom", (1 - f).toFixed(3) + "fr"); try { localStorage.setItem("split", f); } catch {} };
  try { const f = +localStorage.getItem("split"); if (f) set(f); } catch {}
  const frac = () => +getComputedStyle(ide).getPropertyValue("--split") || 0.6;
  split.addEventListener("pointerdown", (e) => {
    const main = document.querySelector(".ide-main").getBoundingClientRect(), bottom = document.querySelector(".ide-bottom").getBoundingClientRect();
    const total = bottom.bottom - main.top;
    split.setPointerCapture(e.pointerId);
    const move = (m) => set((m.clientY - main.top) / total);
    split.addEventListener("pointermove", move);
    split.addEventListener("pointerup", () => split.removeEventListener("pointermove", move), { once: true });
  });
  split.addEventListener("keydown", (e) => { const d = { ArrowUp: -0.05, ArrowDown: 0.05 }[e.key]; if (d) { e.preventDefault(); set(frac() + d); } });
}
let browser = null;
async function browse(url) {
  if (!browser) { con.write("browse: the cluster has not started yet\r\n"); return; }
  if (!url) { con.write("usage: browse URL   (for example browse http://hello-py.lab.test/)\r\n"); return; }
  showTab("browser");
  await browser.open(url);
}

const termEl = document.getElementById("term");
let line = "", cpos = 0, ready = false, paths = [];
const hist = [];
let hpos = 0, sh, saved = null, busy = false;
const con = makeConsole(termEl, key);
const prompt = () => con.write("\x1b[38;5;208mlab\x1b[0m:/$ ");
con.write("\x1b[2mstarting the lab…\x1b[0m\r\n");

// Every file on the disk (paths from the root), from `ls -R1p /`: a header
// per directory ("/notes:"), then its entries, directories ending in "/".
async function files() {
  try {
    const r = await sh.exec(["ls", "-R1p", "/"]);
    const list = [], all = [];
    let dir = "";
    for (const l of new TextDecoder().decode(r.stdout).split("\n")) {
      if (!l) continue;
      if (l.endsWith(":")) { dir = l.slice(0, -1).replace(/^\/+/, ""); continue; }
      const path = dir ? `${dir}/${l}` : l;
      all.push(path);
      if (!l.endsWith("/")) list.push(path);
    }
    paths = all;
    st("st-files", [tx(`files: ${list.length}`)]);
    fillPicker(list.sort());
  } catch {}
}

// Split a line at `;` outside quotes.
function splitSemis(l) {
  const out = []; let cur = "", q = null;
  for (const c of l) {
    if (q) { if (c === q) q = null; } else if (c === "'" || c === '"') q = c; else if (c === ";") { out.push(cur); cur = ""; continue; }
    cur += c;
  }
  out.push(cur);
  return out.filter((x) => x.trim());
}

let course = null;
async function runLine(l) {
  const t = l.trim();
  for (const part of splitSemis(t)) course?.note(part);
  if (t === "help") con.write(nl(HELP));
  else if (t === "clear" || t === "cls") con.clear();
  else if (/^edit(\s|$)/.test(t)) await editFile(t.slice(4).trim());
  else if (/^browse(\s|$)/.test(t)) await browse(t.slice(6).trim());
  else if (t) {
    for (const part of splitSemis(t)) {
      const t0 = performance.now();
      const r = await sh.run(part.trim());
      if (r.out) con.write(nl(r.out));
      if (r.err) con.write("\x1b[31m" + nl(r.err) + "\x1b[0m");
      st("st-main", [b("ready"), tx(` · last command ${(performance.now() - t0).toFixed(1)} ms`)]);
    }
    if (sh.disk !== saved) { saved = sh.disk; diskPut(saved ?? new Uint8Array()); }
    await files();
  }
  busy = false;
  prompt();
}

// The line being typed, edited in place: `cpos` is the cursor's index in it.
// The terminal cursor moves back with \b (reverse wraparound is on, so this
// crosses wrapped rows), and everything after an edit is redrawn.
function redraw(from) { // cursor is at `from`: rewrite from there, clear the rest, back to cpos
  con.write(line.slice(from) + "\x1b[J" + "\b".repeat(line.length - cpos));
}
function setLine(l) {
  con.write("\b".repeat(cpos));
  line = l; cpos = l.length;
  redraw(0);
}

// Tab completion: the first word of a command from the commands in HELP,
// any other word from the disk's paths (directories end in "/").
const COMMANDS = [...new Set([
  ...HELP.match(/commands:([\s\S]*?)\n  rg/)[1].trim().split(/\s+/),
  "python", "python3", "ruby", "qjs", "pip", "docker", "podman", "buildah", "kubectl", "yamllint", "curl", "http",
  "help", "clear", "cls", "edit", "browse",
])].sort();
function complete() {
  const before = line.slice(0, cpos);
  const word = /[^\s|<>;'"]*$/.exec(before)[0];
  const first = /(^|[|;])\s*$/.test(before.slice(0, before.length - word.length));
  let cands;
  if (first && !word.includes("/")) cands = COMMANDS.filter((c) => c.startsWith(word));
  else {
    const lead = /^(\.?\/)*/.exec(word)[0], w = word.slice(lead.length); // "/x" and "./x" are paths from the root
    cands = [...new Set(paths.filter((f) => f !== w && f.startsWith(w)).map((f) => {
      const rest = f.slice(w.length), j = rest.indexOf("/");
      return lead + w + (j < 0 ? rest : rest.slice(0, j + 1));
    }))].sort();
  }
  if (!cands.length) return;
  let pre = cands[0];
  for (const c of cands) while (!c.startsWith(pre)) pre = pre.slice(0, -1);
  let add = pre.slice(word.length);
  if (cands.length === 1 && !pre.endsWith("/")) add += " ";
  if (add) {
    line = line.slice(0, cpos) + add + line.slice(cpos); cpos += add.length;
    redraw(cpos - add.length);
  } else if (cands.length > 1) { // nothing more in common: list them, then the line again
    con.write(line.slice(cpos) + "\r\n" + cands.map((c) => c.slice(c.lastIndexOf("/", c.length - 2) + 1)).join("  ") + "\r\n");
    prompt(); con.write(line + "\b".repeat(line.length - cpos));
  }
}

function key(s) {
  if (!ready || busy) return;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === "\x1b") {
      // A key's escape sequence (CSI or SS3): act on the ones we know, swallow the rest.
      const m = /^\x1b(?:\[([0-9;]*)([~A-Za-z])|O([A-Za-z]))/.exec(s.slice(i));
      if (!m) continue;
      i += m[0].length - 1;
      const k = m[3] ?? (m[2] === "~" ? { "1": "H", "7": "H", "4": "F", "8": "F", "3": "DEL" }[m[1]] : m[2]);
      if (k === "A" || k === "B") {
        hpos = Math.max(0, Math.min(hist.length, hpos + (k === "A" ? -1 : 1)));
        setLine(hist[hpos] ?? "");
      } else if (k === "D") { if (cpos > 0) { cpos--; con.write("\b"); } }
      else if (k === "C") { if (cpos < line.length) con.write(line[cpos++]); }
      else if (k === "H") { con.write("\b".repeat(cpos)); cpos = 0; }
      else if (k === "F") { con.write(line.slice(cpos)); cpos = line.length; }
      else if (k === "DEL") { if (cpos < line.length) { line = line.slice(0, cpos) + line.slice(cpos + 1); redraw(cpos); } }
    } else if (c === "\r") {
      con.write(line.slice(cpos) + "\r\n");
      if (line.trim()) hist.push(line);
      hpos = hist.length;
      const l = line; line = ""; cpos = 0;
      busy = true;
      runLine(l);
    } else if (c === "\x7f" || c === "\b") {
      if (cpos > 0) { line = line.slice(0, cpos - 1) + line.slice(cpos); cpos--; con.write("\b"); redraw(cpos); }
    } else if (c === "\t") complete();
    else if (c === "\x01") { con.write("\b".repeat(cpos)); cpos = 0; } // Ctrl-A
    else if (c === "\x05") { con.write(line.slice(cpos)); cpos = line.length; } // Ctrl-E
    else if (c === "\x03") { con.write(line.slice(cpos) + "^C\r\n"); line = ""; cpos = 0; prompt(); }
    else if (c >= " ") { line = line.slice(0, cpos) + c + line.slice(cpos); cpos++; redraw(cpos - 1); }
  }
}

// Type a command into the terminal and run it, as if typed.
function typeCmd(cmd, focus = true) {
  if (!ready || busy) return;
  if (cur.bottom !== "terminal") showTab("terminal", false, false);
  setLine(cmd); key("\r");
  if (focus) con.focus();
}

// ----------------------------------------------------------- editor --
// CodeMirror (editor.js, bundled by build.sh). It reads and writes files
// through the same commands as the shell: `cat` to open, the shell's `>` to
// save.
const SAMPLE = `# Edit me, then press Run (or Ctrl/Cmd-Enter).
import sys, json

def fib(n):
    a, b = 0, 1
    for _ in range(n):
        a, b = b, a + b
    return a

print(sys.version.split()[0], [fib(i) for i in range(12)])
print(json.dumps({"files": __import__("os").listdir("/")}))
`;
const edName = document.getElementById("ed-name");
const edFiles = document.getElementById("ed-files");
// The file picker: the disk's files, the open one selected.
function fillPicker(list) {
  const cur = cleanName();
  edFiles.replaceChildren(new Option(list.length ? "open a file from the disk…" : "no files on the disk yet", ""), ...list.map((f) => new Option(f, f, false, f === cur)));
  edFiles.append(new Option("+ new file", "\u0000new"));
}
edFiles.addEventListener("change", async () => {
  const f = edFiles.value;
  if (!f) return;
  if (edDirty && !confirmDiscard(f)) { edFiles.value = cleanName(); return; }
  if (f === "\u0000new") {
    edFiles.value = "";
    edName.value = "";
    if (ed) { ed.set("", "text"); edDirty = false; }
    edStatus("new file: type its name (.py, .rb or .js), then Save");
    edName.focus();
    return;
  }
  if (!ready || busy) { edStatus("busy: try again in a moment"); return; }
  busy = true;
  try { await editFile(f); } finally { busy = false; }
});
// Unsaved changes: keep them unless the user picks again within 3 s.
let discardFor = null, discardAt = 0;
function confirmDiscard(f) {
  const now = performance.now();
  if (discardFor === f && now - discardAt < 3000) { discardFor = null; return true; }
  discardFor = f; discardAt = now;
  edStatus(`${cleanName()} has unsaved changes: Save, or pick again to discard them`);
  return false;
}
let ed = null, edDirty = false;
const langOf = (f) => (/\.py$/.test(f) ? "python" : /\.rb$/.test(f) ? "ruby" : /\.m?js$/.test(f) ? "javascript" : /\.ya?ml$/.test(f) ? "yaml" : /(^|\/)(Docker|Container)file$/.test(f) ? "dockerfile" : "text");
const edStatus = (t) => { document.getElementById("ed-st").textContent = t; };
const cleanName = () => edName.value.trim().replace(/^\/+/, "");
async function saveFile() {
  const f = cleanName();
  if (!f || /[\s'"|<>;]/.test(f)) { edStatus("file name: no spaces, quotes or | < > ;"); return null; }
  if (!ready || busy) { edStatus("busy: try again in a moment"); return null; }
  busy = true;
  try {
    const e = await sh.put(f, new TextEncoder().encode(ed.text), false);
    if (e) { edStatus(`could not save ${f} (error ${e}: disk full, or no such directory?)`); return null; }
    if (sh.disk !== saved) { saved = sh.disk; diskPut(saved ?? new Uint8Array()); }
    edDirty = false;
    edStatus(`saved ${f} · ${ed.text.length} bytes`);
    await files();
    edFiles.value = f;
    return f;
  } finally { busy = false; }
}
async function runFile() {
  const f = await saveFile();
  if (!f) return;
  const lang = langOf(f);
  if (lang === "python") typeCmd(`python ${f}`, false);
  else if (lang === "ruby") typeCmd(`ruby ${f}`, false);
  else if (lang === "javascript") typeCmd(`qjs ${f}`, false);
  else if (lang === "yaml") typeCmd(`kubectl apply -f ${f}`, false);
  else if (lang === "dockerfile") { const dir = f.includes("/") ? f.slice(0, f.lastIndexOf("/")) : "."; typeCmd(`docker build -t registry.lab/${(dir === "." ? "app" : dir.split("/").pop()).toLowerCase().replace(/[^a-z0-9-]/g, "-")}:dev ${dir}`, false); }
  else typeCmd(`cat ${f}`, false);
}
// `edit FILE`: open it (an empty buffer if it does not exist yet).
async function editFile(f) {
  if (!ed) { con.write("edit: the editor has not loaded\r\n"); return; }
  if (!f) { con.write("usage: edit FILE\r\n"); return; }
  const r = await sh.exec(["cat", f]);
  const text = r.code ? "" : new TextDecoder().decode(r.stdout);
  edName.value = f;
  if ([...edFiles.options].some((o) => o.value === f)) edFiles.value = f;
  ed.set(text, langOf(f));
  edDirty = false;
  edStatus(r.code ? `new file ${f}` : `opened ${f} · ${text.length} bytes`);
  showTab("editor");
}
import("./editor.js").then(({ makeEditor }) => {
  ed = makeEditor(document.getElementById("ed"), {
    doc: SAMPLE, lang: "python",
    onRun: (run = true) => (run ? runFile() : saveFile()),
    onChange: () => { if (!edDirty) { edDirty = true; edStatus(`${cleanName()} · not saved`); } },
    // YAML is linted as you type: marks in the gutter, a count in the status bar.
    lint: (text, lang) => (lang === "yaml" ? lintYaml(text) : null),
    onLint: (found) => {
      const el = document.getElementById("ed-lint");
      el.hidden = !found;
      if (!found) return;
      const e = found.filter((p) => p.severity === "error").length, w = found.length - e;
      el.className = e ? "bad" : w ? "warn" : "good";
      el.textContent = found.length ? `yamllint: ${[e && `${e} error${e === 1 ? "" : "s"}`, w && `${w} warning${w === 1 ? "" : "s"}`].filter(Boolean).join(", ")} · line ${found[0].line}: ${found[0].message}` : "yamllint: no problems";
      el.title = found.map((p) => `${p.line}:${p.col} ${p.severity} ${p.message}`).join("\n");
    },
  });
  edStatus("hello.py · not saved");
  edName.addEventListener("change", () => { ed.setLang(langOf(cleanName())); });
  document.getElementById("ed-save").onclick = saveFile;
  document.getElementById("ed-run").onclick = runFile;
}, (e) => edStatus(`the editor could not load (${e.message})`));
wireWipe(document.getElementById("wipe"));

try {
  const t0 = performance.now();
  const disk = await diskGet();
  // The interpreters, fetched and compiled once, the first time one is used,
  // and posted to the workers that run them.
  const compiled = {};
  const bundles = (name) => (compiled[name] ??= (async () => {
    st("st-main", [b("loading"), tx(` · fetching ${name}…`)]);
    const r = await fetch(PROGRAMS[name]);
    if (!r.ok) throw new Error(`${PROGRAMS[name]}: ${r.status}`);
    const m = await (WebAssembly.compileStreaming && /wasm/.test(r.headers.get("content-type") ?? "") ? WebAssembly.compileStreaming(r) : r.arrayBuffer().then((x) => WebAssembly.compile(x)));
    st("st-main", [b("ready")]);
    return m;
  })().catch((e) => { delete compiled[name]; throw e; }));
  // The terminal's commands run in a worker of their own, on one disk.
  const term = makeTasks(workerNode("terminal", bundles));
  term.disk = disk && disk.length ? disk : null;
  sh = term;
  saved = sh.disk;
  const shellExec = async (argv, stdin, lim, opts = {}) => {
    const prog = INTERPRETERS[String(argv[0]).split("/").pop()];
    const env = prog === "python" ? { PYTHONPATH: "/etc/lab", HOME: "/", PYTHONUNBUFFERED: "1" } : { HOME: "/", PWD: "/" };
    const r = await term.exec(prog ? [argv[0], ...(ARGS[prog] ?? []), ...argv.slice(1)] : argv, stdin, lim, { env: { ...env, ...opts.env } });
    return r;
  };

  // The Kubernetes lab: three worker nodes and a build node, each a Web
  // Worker; the interpreters are compiled here once and posted to them.
  const nodes = Object.fromEntries(WORKERS.map((w) => [w, workerNode(w, bundles)]));
  let forks = 0;
  const io = diskIo((argv) => term.exec(argv));
  const lab = makeLab({
    runners: nodes, buildNode: workerNode("build", bundles),
    forkRunner: (n) => workerNode(`${n}-proc${++forks}`, bundles),
    io: { read: (p) => io.read(p), list: (p) => io.list(p), put: (p, d) => term.put(p, d, false) },
  });
  // pip in the terminal: wheels on this disk (see kube/pip.js).
  const pipIo = {
    ...diskIo((argv) => shellExec(argv)),
    put: (p, d) => term.put(p, d, false),
    rm: (p) => shellExec(["rm", p]),
    mkdir: (d) => shellExec(["mkdir", "-p", d]),
    hook: async () => { await shellExec(["mkdir", "-p", "/etc/lab"]); await term.put("/etc/lab/sitecustomize.py", new TextEncoder().encode(SITE_HOOK), false); },
    python: (argv) => shellExec(argv, new Uint8Array(), { timeMs: 60_000 }),
  };
  const exec = async (argv, stdin, lim) => {
    const pa = pipArgs(argv);
    if (pa) {
      const r = await pipCommand(pa, pipIo);
      const e = new TextEncoder();
      return { code: r.code, stdout: e.encode(r.out), stderr: e.encode(r.err), disk: sh.disk };
    }
    const k = lab.commands[argv[0]];
    if (!k) return shellExec(argv, stdin, lim);
    const r = await k(argv.slice(1), stdin ?? new Uint8Array());
    return { ...r, disk: sh.disk };
  };
  sh = { exec, put: (p, d, a) => term.put(p, d, a), get disk() { return term.disk; } };
  sh.run = makeShell(sh.exec, sh.put).run;
  // The sample apps and manifests, the first time; a sample directory
  // added since (hello-js) is written once too.
  const fresh = (await term.exec(["cat", "k8s/README.txt"])).code !== 0;
  const missing = [];
  for (const d of SAMPLE_DIRS) if (fresh || (await term.exec(["ls", d])).code !== 0) missing.push(d);
  if (missing.length) {
    await term.exec(["mkdir", "-p", ...missing]);
    for (const [p, c] of Object.entries(SAMPLE_FILES)) if (fresh || missing.some((d) => p.startsWith(d + "/"))) await term.put(p, new TextEncoder().encode(c));
    saved = sh.disk; diskPut(saved ?? new Uint8Array());
  }
  browser = makeBrowser(document.getElementById("browser"), lab);
  makeClusterView(document.getElementById("kube"), lab, { run: (c) => typeCmd(c), open: (u) => { showTab("browser"); browser.open(u); }, logsRoot: document.getElementById("logs") });
  // A dot on the Cluster and Logs tabs when they change while hidden.
  lab.cluster.onChange(() => { if (cur.main !== "cluster") dot("cluster", true); });
  lab.cluster.onLog(() => { if (cur.bottom !== "logs") dot("logs", true); });
  window.__lab = lab;
  // The course: stages with lessons, goals checked against the cluster, Next.
  course = makeCourse(document.getElementById("cmds"), lab, { run: (c) => typeCmd(c) });
  ready = true;
  const ms = (performance.now() - t0).toFixed(0);
  con.write(`\x1b[2mlab up in ${ms} ms. Type help. The course is on the left; k8s/README.txt has the walkthrough.\x1b[0m\r\n`);
  st("st-main", [b("ready"), tx(` · loaded in ${ms} ms`)]);
  files();
  prompt();
  con.focus();
} catch (e) {
  st("st-main", [b("failed"), tx(" · " + e.message)]);
  con.write(`\r\n\x1b[31mcould not start: ${e.message}\x1b[0m\r\n`);
}
window.__demo = { key, showTab, get course() { return course; }, get browser() { return browser; }, get ready() { return ready; }, get busy() { return busy; }, get editor() { return ed; }, get dirty() { return edDirty; } };
