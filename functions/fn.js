// The functions course's page: lessons on the left, the lesson's functions
// in an editor, and a browser that sends requests to them through the
// simulated platform (worker.js, platform.js). JSON answers are
// pretty-printed by the browser (../kubernetes/kube/browser.js).
import { LESSONS as ALL, LANGS } from "./lessons.js";

// Lessons marked hidden are kept in lessons.js but not shown.
const LESSONS = ALL.filter((l) => !l.hidden);
import { loadProgram } from "../kubernetes/host.js";
import { makeBrowser, jsonPage } from "../kubernetes/kube/browser.js";

const RUNTIME = "../kubernetes/";
const LIMIT_MS = 15_000;
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const dec = new TextDecoder();
const CSP = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'";
let lang = "python", at = 0, fnAt = 0, ed = null, browser = null;

// ---- what the visitor typed, per lesson, language and function -----------
const key = (l, i, f) => `fn:${l}:${LESSONS[i].id}:${f}`;
const srcOf = (l, i, f) => { const fn = LESSONS[i].fns[f]; try { return localStorage.getItem(key(l, i, fn.name)) ?? fn[LANGS[l].key]; } catch { return fn[LANGS[l].key]; } };
function keep() {
  if (!ed) return;
  const fn = LESSONS[at].fns[fnAt], text = ed.text;
  try { if (text === fn[LANGS[lang].key]) localStorage.removeItem(key(lang, at, fn.name)); else localStorage.setItem(key(lang, at, fn.name), text); } catch {}
}

// ---- the databases, kept in IndexedDB between visits ----------------------
const idb = new Promise((res) => {
  try {
    const r = indexedDB.open("functions-course", 1);
    r.onupgradeneeded = () => r.result.createObjectStore("dbs");
    r.onsuccess = () => res(r.result);
    r.onerror = () => res(null);
  } catch { res(null); }
});
async function store(fn) { const d = await idb; if (!d) return null; return new Promise((res) => { const t = d.transaction("dbs", "readwrite"); const out = fn(t.objectStore("dbs")); t.oncomplete = () => res(out?.result ?? null); t.onerror = () => res(null); }); }
async function loadSaved() {
  const d = await idb;
  if (!d) return {};
  return new Promise((res) => {
    const out = {}, c = d.transaction("dbs").objectStore("dbs").openCursor();
    c.onsuccess = () => { const cur = c.result; if (!cur) return res(out); out[cur.key] = cur.value; cur.continue(); };
    c.onerror = () => res(out);
  });
}

// ---- the platform worker ----------------------------------------------------
const compiled = {};
const program = (name) => (compiled[name] ??= loadProgram(name, async (f) => { const r = await fetch(RUNTIME + f); if (!r.ok) throw new Error(`${f}: ${r.status}`); return r.arrayBuffer(); }).catch((e) => { delete compiled[name]; throw e; }));
let worker = null, ready = null, seq = 0;
const pending = new Map();
function send(msg) {
  const id = ++seq;
  return new Promise((res, rej) => { pending.set(id, { res, rej }); worker.postMessage({ ...msg, id }); });
}
function start() {
  worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  worker.onmessage = ({ data: m }) => { const p = pending.get(m.id); if (!p) return; pending.delete(m.id); m.err ? p.rej(new Error(m.err)) : p.res(m.r); };
  worker.onerror = (e) => { for (const p of pending.values()) p.rej(new Error(e.message || "the platform failed")); pending.clear(); };
  ready = (async () => {
    status(`fetching Python and QuickJS (25 MB, first visit only)…`);
    const [py, qjs, saved] = await Promise.all([program("python"), program("qjs"), loadSaved()]);
    await send({ op: "init", programs: { python: py.module, qjs: qjs.module }, saved });
    status("ready");
  })();
  ready.catch((e) => status(`the platform could not start: ${e.message}`));
  deployed = null;
}
function stop() { worker?.terminate(); worker = null; for (const p of pending.values()) p.rej(new Error("stopped")); pending.clear(); }
const status = (t) => { $("status").textContent = t; };

// The lesson's functions as they are in the editor now.
const tenant = () => `${lang}-${LESSONS[at].id}`;
let deployed = null;
function functions() {
  keep();
  const L = LANGS[lang];
  // An example's function may have more files than app.py / app.js (a
  // framework, vendored): they are deployed beside it, as they are.
  return LESSONS[at].fns.map((f, i) => ({ name: f.name, lang, db: !!f.db, databases: f.databases ?? [], calls: f.calls ?? [], vars: f.vars ?? {}, fetch: f.fetch ?? 0, obj: f.obj ?? 0, tail: f.tail ?? null, files: { ...(f[`${L.key}Files`] ?? {}), [L.file]: srcOf(lang, at, i) } }));
}
// And its vendored packages (Flask, say): too big for the lessons, they are
// fetched the first time they're deployed, from packages/ (examples/build.mjs).
const packages = new Map();
const packagesOf = (path) => {
  if (!packages.has(path)) packages.set(path, fetch(new URL(path, import.meta.url).href + new URL(import.meta.url).search).then((r) => {
    if (!r.ok) throw new Error(`${path}: ${r.status} (the example's packages are not on this site)`);
    return r.json();
  }).catch((e) => { packages.delete(path); throw e; }));
  return packages.get(path);
};
async function deploy() {
  if (!worker) start();
  await ready;
  const fns = functions(), sig = JSON.stringify([tenant(), fns]);
  if (sig === deployed) return;
  const vendored = LESSONS[at].fns.map((f) => f[`${LANGS[lang].key}Packages`]);
  if (vendored.some(Boolean)) status("fetching the example's packages…");
  const more = await Promise.all(vendored.map((p) => p ? packagesOf(p) : {}));
  await send({ op: "deploy", tenant: tenant(), fns: fns.map((f, i) => ({ ...f, files: { ...more[i], ...f.files } })) });
  deployed = sig;
}

// ---- the browser's network: each request goes to the platform -------------
let busy = false, done = 0;
const net = {
  async request(req) {
    if (busy) return { error: { msg: "a request is still running" } };
    busy = true;
    let timer;
    try {
      await deploy();
      status(`${req.method} ${req.url}…`);
      const r = await Promise.race([send({ op: "request", req }), new Promise((res) => { timer = setTimeout(() => res(null), LIMIT_MS); })]);
      if (r === null) {
        stop();
        logRequest(req, null, [{ fn: "platform", stream: "err", text: `stopped: the request ran for more than ${LIMIT_MS / 1000} s (an endless loop?)` }], []);
        status("stopped");
        return { error: { msg: `the function ran for more than ${LIMIT_MS / 1000} seconds and was stopped` } };
      }
      for (const [k, v] of Object.entries(r.save)) store((s) => s.put(v, k));
      logRequest(req, r, r.log, r.trace);
      status(`${r.status} in ${r.ms} ms`);
      if (!$("p-db").hidden) showDatabases();
      return { res: { status: r.status, headers: r.headers, body: r.body } };
    } catch (e) {
      status(`failed: ${e.message}`);
      return { error: { msg: e.message } };
    } finally { clearTimeout(timer); busy = false; done++; }
  },
};

// ---- the log: one block per request ------------------------------------------
function logRequest(req, r, log, trace) {
  const box = $("p-log");
  if (box.querySelector("p.muted")) box.replaceChildren();
  const u = new URL(req.url);
  const lines = [`<p class="req">${esc(req.method)} ${esc(u.host + u.pathname + u.search)} ${r ? `<span class="s${String(r.status)[0]}">${r.status}</span> <span class="muted">${r.ms} ms</span>` : ""}</p>`];
  // The calls and database calls, then what was printed (each tagged by function).
  for (const t of trace) {
    if (t.kind === "fetch" || t.kind === "tail") lines.push(t.error ? `<p class="bad"><span class="fnn">${esc(t.fn)}</span> ${t.kind} ${esc(t.to)}: ${esc(t.error)}</p>` : `<p class="call"><span class="fnn">${esc(t.fn)}</span> → ${t.kind === "tail" ? `its log to its tail, ${esc(t.to)}` : "fetch"} ${esc(t.method)} ${esc(t.kind === "tail" ? t.path : `http://${t.to}${t.path}`)} <span class="s${String(t.status)[0]}">${t.status}</span> <span class="muted">${t.note ? esc(t.note) + " · " : ""}${t.ms} ms</span></p>`);
    else if (t.kind === "obj") lines.push(`<p class="sql"><span class="fnn">${esc(t.fn)}</span> objects ${esc((() => { try { return decodeURIComponent(t.what); } catch { return t.what; } })())} ${t.error ? `<span class="bad">✗ ${esc(t.error)}</span>` : `<span class="s${String(t.status)[0]}">${t.status}</span>${t.note ? ` <span class="muted">${esc(t.note)}</span>` : ""}`}</p>`);
    else if (t.kind === "automation") lines.push(t.error ? `<p class="bad"><span class="fnn">${esc(t.fn)}</span> automation ${esc(t.automation)}: ${esc(t.error)}</p>` : `<p class="call"><span class="fnn">${esc(t.fn)}</span> ← automation ${esc(t.automation)}'s event ${esc(t.event)}, ${esc(t.method)} ${esc(t.path)} <span class="s${String(t.status)[0]}">${t.status}</span> <span class="muted">${t.ms} ms</span></p>`);
    else if (t.kind === "call") lines.push(t.error ? `<p class="bad"><span class="fnn">${esc(t.fn)}</span> call ${esc(t.to)}: ${esc(t.error)}</p>` : `<p class="call"><span class="fnn">${esc(t.fn)}</span> → call ${esc(t.to)} ${esc(t.method)} ${esc(t.path)} <span class="s${String(t.status)[0]}">${t.status}</span> <span class="muted">${t.ms} ms</span></p>`);
    else {
      // A table's or a singleton's call on the db link: METHOD /v0/..., its body, its answer.
      const tgt = (() => { try { return decodeURIComponent(t.what); } catch { return t.what; } })();
      const body = t.body ? ` <span class="muted">${esc(t.body.length > 200 ? t.body.slice(0, 200) + "…" : t.body)}</span>` : "";
      const n = t.answer?.records ? `${t.answer.records.length} record${t.answer.records.length === 1 ? "" : "s"}` : t.answer?.results ? `${t.answer.results.length} results` : JSON.stringify(t.answer ?? null).slice(0, 120);
      const res = t.error ? `<span class="bad">✗ ${esc(t.error)}</span>` : `<span class="s2">${t.status}</span> <span class="muted">${esc(n)} · ${t.ms} ms</span>`;
      lines.push(`<p class="sql"><span class="fnn">${esc(t.fn)}</span> db ${esc(tgt)}${t.own ? "" : ` <span class="muted">(${esc(t.db)})</span>`}${body} ${res}</p>`);
    }
  }
  for (const l of log) lines.push(`<p class="${l.stream === "err" ? "err" : "out"}"><span class="fnn">${esc(l.fn)}</span> ${esc(l.text)}</p>`);
  const div = document.createElement("div");
  div.innerHTML = lines.join("");
  box.append(div);
  while (box.children.length > 30) box.firstElementChild.remove();
  box.scrollTop = box.scrollHeight;
}

async function showDatabases() {
  try {
    await deploy();
    const v = await send({ op: "inspect" });
    const empty = !Object.keys(v).length;
    $("db-frame").srcdoc = `<!doctype html><meta http-equiv="Content-Security-Policy" content="${CSP}">` + (empty ? `<p style="font:14px system-ui;margin:1rem;color:#57606a">This lesson's functions have no database or objects.</p>` : jsonPage(v, JSON.stringify(v, null, 2)));
  } catch (e) { $("db-frame").srcdoc = `<p>${esc(e.message)}</p>`; }
}

// ---- the page ------------------------------------------------------------
function showFn(i, save = true) {
  if (save) keep();
  fnAt = i;
  const f = LESSONS[at].fns[i];
  for (const b of $("fn-tabs").children) b.setAttribute("aria-selected", String(+b.dataset.i === i));
  const parts = [f.name, `tenant=${tenant()}`, lang === "python" ? "python" : "jsrt"];
  if (f.calls?.length) parts.push(`call=${f.calls.join(",")}`);
  if (f.fetch) parts.push(`fetch=${f.fetch}`);
  if (f.obj) parts.push(`obj=${f.obj}`);
  if (f.tail) parts.push(`tail=${f.tail}`);
  if (f.vars) parts.push(`env=${f.name}.env`);
  if (f.db) parts.push("db");
  if (f.databases?.length) parts.push(`db=${f.databases.join(",")}`);
  $("line").textContent = parts.join(" ");
  ed?.set(srcOf(lang, at, i), LANGS[lang].mode);
}
function open(l, i, push = true) {
  keep();
  lang = LANGS[l] ? l : "python";
  at = Math.min(Math.max(0, i | 0), LESSONS.length - 1);
  // An example in one language only (the blogs: Flask in Python, Hono in
  // JavaScript) is listed in that language only. Asked for in the other
  // (by switching language, or a link), it opens in its own language.
  const langs = LESSONS[at].langs ?? Object.keys(LANGS);
  if (!langs.includes(lang)) lang = langs[0];
  const L = LESSONS[at];
  for (const b of document.querySelectorAll(".langs button")) b.setAttribute("aria-selected", String(b.dataset.lang === lang));
  // The lessons in this language, then the examples under a heading of their own.
  const shown = LESSONS.map((x, k) => [x, k]).filter(([x]) => inLang(x, lang));
  $("lessons").replaceChildren(...shown.flatMap(([x, k], n) => {
    const li = document.createElement("li"), b = document.createElement("button");
    b.type = "button"; b.textContent = x.title; b.dataset.i = k;
    if (k === at) b.setAttribute("aria-current", "true");
    li.append(b);
    if (x.group && x.group !== shown[n - 1]?.[0].group) {
      const h = document.createElement("li");
      h.className = "group"; h.textContent = x.group;
      return [h, li];
    }
    return [li];
  }));
  $("lesson-title").textContent = L.title;
  $("lesson-text").innerHTML = L.text;
  $("tries").replaceChildren(...L.tries.map((t, k) => {
    const li = document.createElement("li"), b = document.createElement("button");
    const m = t.method ?? "GET";
    b.type = "button"; b.dataset.k = k;
    b.innerHTML = `<span class="m ${m}">${m}</span>${esc(t.url.replace(/^http:\/\//, ""))}${t.body ? ` <span class="b">${esc(t.body.length > 60 ? t.body.slice(0, 57) + "…" : t.body)}</span>` : ""}`;
    b.title = `${m} ${t.url}${t.body ? "\n" + t.body : ""}`;
    li.append(b); return li;
  }));
  $("fn-tabs").replaceChildren(...L.fns.map((f, k) => {
    const b = document.createElement("button");
    b.type = "button"; b.setAttribute("role", "tab"); b.dataset.i = k; b.textContent = `${f.name}/${LANGS[lang].file}`;
    return b;
  }));
  fnAt = 0;
  showFn(0, false);
  document.title = `${L.title} · Functions, tables and singletons (${LANGS[lang].title})`;
  if (push || lang !== l) history.replaceState(null, "", `#${lang}/${L.group ? L.id : at + 1}`);
  if (browser) { browser.show(intro()); document.querySelector("#browser .br-url input").value = L.tries[0].url; }
  if (!$("p-db").hidden) showDatabases();
}
const intro = () => `<!doctype html><meta http-equiv="Content-Security-Policy" content="${CSP}"><body style="font:15px/1.5 system-ui,sans-serif;margin:1.5rem;color:#333"><h2 style="margin:0 0 .5rem">${esc(LESSONS[at].title)}</h2><p>This browser sends its requests to the lesson's functions, running in this page. Pick one of the requests under <b>Try</b>, or type an address such as <code>${esc(LESSONS[at].tries[0].url)}</code>.</p>`;
function tryIt(t) {
  // A try's body is JSON, or a form's fields with `form: true`.
  browser.open(t.url, t.method && t.method !== "GET" ? { method: t.method, body: t.body ?? "", json: !t.form } : {});
}
// #LANG/N (the Nth lesson) or #LANG/ID (a lesson by its id: the examples' write-ups link to theirs).
const fromHash = () => {
  const m = /^#(\w+)(?:\/([\w-]+))?/.exec(location.hash);
  if (!m) return ["python", 0];
  const byId = LESSONS.findIndex((l) => l.id === m[2]);
  return [m[1], byId >= 0 ? byId : (+m[2] || 1) - 1];
};

const inLang = (x, l) => (x.langs ?? Object.keys(LANGS)).includes(l);
// Switching language on an example the other language hasn't opens its
// twin there (the Flask blog for the Hono one), or else the first example.
const switchTo = (l) => {
  const L = LESSONS[at];
  if (inLang(L, l)) return at;
  const twin = LESSONS.findIndex((x) => x.id === L.twin);
  return twin >= 0 && inLang(LESSONS[twin], l) ? twin : LESSONS.findIndex((x) => x.group === L.group && inLang(x, l));
};
document.querySelector(".langs").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(b.dataset.lang, switchTo(b.dataset.lang)); });
$("lessons").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(lang, +b.dataset.i); });
$("fn-tabs").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) showFn(+b.dataset.i); });
$("tries").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) tryIt(LESSONS[at].tries[+b.dataset.k]); });
$("reset-code").addEventListener("click", () => {
  const f = LESSONS[at].fns[fnAt];
  try { localStorage.removeItem(key(lang, at, f.name)); } catch {}
  ed?.set(f[LANGS[lang].key], LANGS[lang].mode);
});
$("reset-data").addEventListener("click", async () => {
  await deploy();
  const { gone, save } = await send({ op: "reset" });
  await store((s) => { for (const k of gone) s.delete(k); for (const [k, v] of Object.entries(save)) s.put(v, k); });
  status("this lesson's databases are empty again");
  if (!$("p-db").hidden) showDatabases();
});
document.querySelector(".ptabs").addEventListener("click", (e) => {
  const b = e.target.closest("[data-p]");
  if (!b) return;
  for (const x of document.querySelectorAll(".ptabs [data-p]")) x.setAttribute("aria-selected", String(x === b));
  $("p-log").hidden = b.dataset.p !== "log";
  $("p-db").hidden = b.dataset.p !== "db";
  if (b.dataset.p === "db") showDatabases();
});
addEventListener("hashchange", () => open(...fromHash(), false));
addEventListener("pagehide", keep);

open(...fromHash(), false);
browser = makeBrowser($("browser"), { net, config: {} }, { home: LESSONS[at].tries[0].url, methods: true, intro: intro() });
start();
try {
  const { makeEditor } = await import(RUNTIME + "editor.js");
  ed = makeEditor($("ed"), { doc: srcOf(lang, at, fnAt), lang: LANGS[lang].mode, onRun: (go = true) => { keep(); if (go) browser.open(browser.url ?? LESSONS[at].tries[0].url); } });
} catch (e) {
  status(`the editor could not load (${e.message})`);
}
window.__fn = { open, tryIt, get lang() { return lang; }, get at() { return at; }, get editor() { return ed; }, get browser() { return browser; }, get busy() { return busy; }, get done() { return done; }, ready: () => ready };
