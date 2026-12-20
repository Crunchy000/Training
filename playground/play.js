// The playground: pick a language and an example, edit it, run it. The
// interpreters are the WebAssembly builds the Kubernetes course uses
// (../kubernetes/: fetched on first use), run in a worker (worker.js) that
// is stopped if a program runs longer than LIMIT_MS.
import { LANGS } from "./lessons.js";

const RUNTIME = "../kubernetes/";
const LIMIT_MS = 10_000, MAX_OUT = 200_000;
const $ = (id) => document.getElementById(id);
const dec = new TextDecoder();
let lang = "python", at = 0, ed = null, running = false;

// What the visitor has typed, per example, in this browser.
const key = (l, i) => `play:${l}:${i}`;
const load = (l, i) => { try { return localStorage.getItem(key(l, i)); } catch { return null; } };
const save = (l, i, v) => { try { if (v === LANGS[l].lessons[i][1]) localStorage.removeItem(key(l, i)); else localStorage.setItem(key(l, i), v); } catch {} };

// The interpreters: compiled once each, posted to the worker.
const compiled = {};
function program(name) {
  return (compiled[name] ??= (async () => {
    const L = LANGS[name];
    $("status").textContent = `fetching ${L.title} (${L.size}, first run only)…`;
    const r = await fetch(RUNTIME + L.wasm);
    if (!r.ok) throw new Error(`${L.wasm}: ${r.status}`);
    return /wasm/.test(r.headers.get("content-type") ?? "") && WebAssembly.compileStreaming ? WebAssembly.compileStreaming(r) : WebAssembly.compile(await r.arrayBuffer());
  })().catch((e) => { delete compiled[name]; throw e; }));
}
let worker = null, seq = 0, sent = new Set();
const pending = new Map();
function call(msg) {
  if (!worker) {
    worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
    sent = new Set();
    worker.onmessage = ({ data: m }) => { const p = pending.get(m.id); if (!p) return; pending.delete(m.id); m.err ? p.rej(new Error(m.err)) : p.res(m.r); };
    worker.onerror = (e) => { for (const p of pending.values()) p.rej(new Error(e.message || "the worker failed")); pending.clear(); };
  }
  const id = ++seq;
  return new Promise((res, rej) => { pending.set(id, { res, rej }); worker.postMessage({ ...msg, id }); });
}
function stop() { worker?.terminate(); worker = null; pending.clear(); }

function show(parts) {
  const out = $("out");
  out.replaceChildren(...parts.filter(([, t]) => t).map(([cls, t]) => { const s = document.createElement("span"); if (cls) s.className = cls; s.textContent = t; return s; }));
}
const clip = (t) => (t.length > MAX_OUT ? t.slice(0, MAX_OUT) + "\n… (output cut)\n" : t);

async function run() {
  if (running || !ed) return;
  running = true; $("run").disabled = true;
  const L = LANGS[lang], code = ed.text;
  save(lang, at, code);
  try {
    const module = await program(lang);
    if (!worker || !sent.has(lang)) { await call({ op: "program", name: lang, module }); sent.add(lang); }
    $("status").textContent = "running…";
    const t0 = performance.now();
    let timer;
    const r = await Promise.race([
      call({ op: "run", name: lang, argv: L.argv, file: L.file, code, stdin: $("stdin").value }),
      new Promise((res) => { timer = setTimeout(() => res(null), LIMIT_MS); }),
    ]);
    clearTimeout(timer);
    const ms = performance.now() - t0;
    if (r === null) {
      stop();
      show([["note", `Stopped: the program ran for more than ${LIMIT_MS / 1000} seconds (an endless loop?).\n`]]);
      $("status").textContent = "stopped"; $("took").textContent = "";
    } else {
      const o = clip(dec.decode(r.stdout)), e = clip(dec.decode(r.stderr));
      show([[null, o], ["err", e], ["note", !o && !e ? "(no output)\n" : ""], ["note", r.code ? `\nexit code ${r.code}\n` : ""]]);
      $("status").textContent = r.code ? "finished with an error" : "done";
      $("took").textContent = `${ms.toFixed(0)} ms`;
    }
  } catch (e) {
    stop();
    show([["err", `Could not run: ${e.message}\n`]]);
    $("status").textContent = "failed";
  } finally { running = false; $("run").disabled = false; }
}

function open(l, i, push = true) {
  if (ed) save(lang, at, ed.text);
  lang = LANGS[l] ? l : "python";
  const L = LANGS[lang];
  at = Math.min(Math.max(0, i | 0), L.lessons.length - 1);
  const [name, code, stdin] = L.lessons[at];
  for (const b of document.querySelectorAll(".langs button")) b.setAttribute("aria-selected", String(b.dataset.lang === lang));
  $("title").textContent = `${L.title} playground`;
  $("about").textContent = `${L.about}, compiled to WebAssembly and run by your browser.`;
  $("file").textContent = L.file.slice(1);
  $("lessons").replaceChildren(...L.lessons.map(([n], k) => {
    const li = document.createElement("li"), b = document.createElement("button");
    b.type = "button"; b.textContent = n; b.dataset.i = k;
    if (k === at) b.setAttribute("aria-current", "true");
    li.append(b); return li;
  }));
  $("stdin").value = stdin ?? "";
  $("stdin-box").open = stdin != null;
  ed?.set(load(lang, at) ?? code, L.mode);
  document.title = `${name} · ${L.title} playground`;
  if (push) history.replaceState(null, "", `#${lang}/${at + 1}`);
}
const fromHash = () => { const m = /^#(\w+)(?:\/(\d+))?/.exec(location.hash); return m ? [m[1], (+m[2] || 1) - 1] : ["python", 0]; };

document.querySelector(".langs").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(b.dataset.lang, 0); });
$("lessons").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(lang, +b.dataset.i); });
$("run").addEventListener("click", run);
$("reset").addEventListener("click", () => { try { localStorage.removeItem(key(lang, at)); } catch {} ed?.set(LANGS[lang].lessons[at][1], LANGS[lang].mode); });
addEventListener("hashchange", () => open(...fromHash(), false));
addEventListener("pagehide", () => { if (ed) save(lang, at, ed.text); });

open(...fromHash(), false);
try {
  const { makeEditor } = await import(RUNTIME + "editor.js");
  const L = LANGS[lang];
  ed = makeEditor($("ed"), { doc: load(lang, at) ?? L.lessons[at][1], lang: L.mode, onRun: (go = true) => (go ? run() : save(lang, at, ed.text)) });
  $("status").textContent = "ready";
} catch (e) {
  $("status").textContent = `the editor could not load (${e.message})`;
}
window.__play = { run, open, get lang() { return lang; }, get running() { return running; }, get editor() { return ed; } };
