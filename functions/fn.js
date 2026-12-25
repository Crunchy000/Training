// The functions course's page: a lesson's text and its requests to try on
// the left, the lesson's functions in an editor, and a browser that sends
// requests to them through the simulated platform (worker.js, platform.js).
// The course is in parts (Functions, Tables, Singletons), each a short
// list of lessons. JSON answers are pretty-printed by the browser
// (../kubernetes/kube/browser.js).
import { LESSONS as ALL, LANGS, PARTS } from "./lessons.js";

// Lessons marked hidden are kept in lessons.js but not shown.
const LESSONS = ALL.filter((l) => !l.hidden);
import { loadProgram } from "../kubernetes/host.js";
import { makeBrowser, jsonPage } from "../kubernetes/kube/browser.js";
// Lab's console's own field code (console/, copied unchanged): a field's
// kind, and how a cell shows a value of it.
import { KINDS, fieldKind, display } from "./console/fields.js";
import { el } from "./console/ui.js";

const RUNTIME = "../kubernetes/";
const LIMIT_MS = 15_000;
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
const dec = new TextDecoder();
const CSP = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'";
let lang = "python", at = 0, fnAt = 0, ed = null, browser = null;
// The language last chosen, for a link that names none.
const lastLang = () => { try { const l = localStorage.getItem("fn:lang"); return LANGS[l] ? l : "python"; } catch { return "python"; } };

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
  return LESSONS[at].fns.map((f, i) => ({ name: f.name, lang, db: !!f.db, databases: f.databases ?? [], calls: f.calls ?? [], vars: f.vars ?? {}, fetch: f.fetch ?? 0, obj: f.obj ?? 0, tail: f.tail ?? null, files: { [L.file]: srcOf(lang, at, i) } }));
}
async function deploy() {
  if (!worker) start();
  await ready;
  const fns = functions(), sig = JSON.stringify([tenant(), fns]);
  if (sig === deployed) return;
  await send({ op: "deploy", tenant: tenant(), fns });
  deployed = sig;
}

// ---- the browser's network: each request goes to the platform -------------
let busy = false, done = 0, pressed = null;   // pressed: the Try button whose request is on its way
function answered(status) {
  const b = pressed;
  pressed = null;
  if (!b?.isConnected) return;
  const got = b.querySelector(".got");
  got.textContent = status ?? "failed";
  got.className = `got s${String(status ?? 5)[0]}`;
}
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
        answered(null);
        return { error: { msg: `the function ran for more than ${LIMIT_MS / 1000} seconds and was stopped` } };
      }
      for (const [k, v] of Object.entries(r.save)) store((s) => s.put(v, k));
      logRequest(req, r, r.log, r.trace);
      status(`${r.status} in ${r.ms} ms`);
      answered(r.status);
      if (!$("p-db").hidden) showDatabases();
      return { res: { status: r.status, headers: r.headers, body: r.body } };
    } catch (e) {
      status(`failed: ${e.message}`);
      answered(null);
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

// The Databases tab: each table as a grid, as the Lab console's Tables
// view shows it (its .sheet, in fn.css, and its cells, console/fields.js),
// read-only here; then the singletons, in a grid of their own.
async function showDatabases() {
  const box = $("db-grids"), frame = $("db-frame");
  try {
    await deploy();
    const v = await send({ op: "inspect" });
    const parts = [], rest = {};
    for (const [label, d] of Object.entries(v)) {
      const { tables, fields, singletons, ...more } = d && typeof d === "object" && !Array.isArray(d) ? d : { other: d };
      for (const [name, records] of Object.entries(tables ?? {})) parts.push(tableGrid(label, name, records, fields?.[name] ?? [], tables));
      if (singletons?.length) parts.push(singletonGrid(label, singletons));
      if (Object.keys(more).length) rest[label] = more;
    }
    if (!parts.length && !Object.keys(rest).length) parts.push(el("p", { class: "muted db-none" }, "Nothing is stored yet. Press a request that adds something, and it appears here."));
    box.replaceChildren(...parts);
    // Anything else a database holds (none of the lessons' do) is shown as JSON.
    frame.hidden = !Object.keys(rest).length;
    if (!frame.hidden) frame.srcdoc = `<!doctype html><meta http-equiv="Content-Security-Policy" content="${CSP}">` + jsonPage(rest, JSON.stringify(rest, null, 2));
  } catch (e) { box.replaceChildren(el("p", { class: "muted db-none" }, e.message)); frame.hidden = true; }
}
// A linked record's name, as the console gives it: its Name, else its first text, else its id.
const recLabel = (r) => (typeof r.fields?.Name === "string" ? r.fields.Name : Object.values(r.fields ?? {}).find((x) => typeof x === "string" && x.length < 200) ?? r.id);
// Each field's kind, judged as the console judges it (its judgeKinds): by
// its rule (a link, a lookup, a formula, a type), else by its values.
function kindsOf(records, rules, tables) {
  const names = [...new Set([...rules.map((r) => r.name), ...records.flatMap((r) => Object.keys(r.fields ?? {}))])];
  const kinds = {};
  for (const c of names) {
    const r = rules.find((x) => x.name === c) ?? {}, values = records.map((x) => x.fields?.[c]);
    kinds[c] = r.link ? { kind: "link", labels: new Map((tables[r.link.table] ?? []).map((x) => [x.id, recLabel(x)])) }
      : r.auto ? { kind: "auto", auto: r.auto, of: { kind: r.auto.endsWith("Time") ? "datetime" : r.auto === "number" ? "number" : "text" } }
      : typeof r.formula === "string" ? { kind: "formula", of: fieldKind(null, values) }
      : r.lookup ? { kind: "lookup", of: fieldKind(null, values.flatMap((x) => (Array.isArray(x) ? x : [x]))) }
      : fieldKind(r.schema, values);
    kinds[c].rule = r;
  }
  return kinds;
}
const sheet = (title, count, head, rows) => el("section", { class: "db-table" },
  el("h4", {}, title, el("span", { class: "muted small" }, count)),
  el("div", { class: "grid-wrap" }, el("table", { class: "grid sheet" }, el("thead", {}, el("tr", {}, el("th", { class: "rownum" }, "#"), ...head, el("th", { class: "addcol" }))), el("tbody", {}, ...rows.map((cells, i) => el("tr", {}, el("td", { class: "rownum" }, String(i + 1)), ...cells, el("td", { class: "filler" })))))));
const th = (name, kind, title, marks = "") => el("th", {}, el("span", { class: "th-in" }, el("span", { class: "ficon", title }, KINDS[kind].icon), el("span", { class: "th-name" }, name), marks));
// A cell's value, shown by the console's display; a lookup through a link
// of several records shows each of their values, not the list as JSON.
const cell = (x, k) => (k.kind === "lookup" && Array.isArray(x) ? el("span", {}, ...x.flatMap((item, i) => [i ? ", " : "", display(item, k.of)])) : display(x, k));
function tableGrid(label, name, records, rules, tables) {
  const kinds = kindsOf(records, rules, tables), cols = Object.keys(kinds);
  const about = (k) => KINDS[k.kind].label + (k.rule.formula ? `: ${k.rule.formula}` : k.rule.lookup ? `: ${k.rule.lookup.field} of ${k.rule.lookup.link}` : k.rule.link ? `: ${k.rule.link.table}` : k.inferred ? " (from its values)" : "");
  // A field's rules beside its name, as in the console: * required, ¹ unique.
  const marks = (r) => (r.required || r.unique ? el("span", { class: "rule-marks" }, r.required ? el("span", { title: "Required: every record has it" }, "*") : "", r.unique ? el("span", { title: "Unique: no two records the same" }, "¹") : "") : "");
  const head = [...cols.map((c) => th(c, kinds[c].kind, about(kinds[c]), marks(kinds[c].rule))), th("id", "text", "The record's id"), th("createdTime", "datetime", "When the record was made")];
  const rows = records.map((r) => [
    ...cols.map((c) => { const x = r.fields?.[c]; return el("td", { class: `k-${kinds[c].kind}`, title: typeof x === "string" && x.length > 40 ? x.slice(0, 500) : null }, cell(x, kinds[c])); }),
    el("td", { class: "id" }, r.id), el("td", { class: "id" }, display(r.createdTime, { kind: "datetime" })),
  ]);
  return sheet(name, ` ${records.length} record${records.length === 1 ? "" : "s"} · ${label}`, head, rows);
}
function singletonGrid(label, singletons) {
  const head = [th("kind", "text", "The singleton's kind"), th("name", "text", "Its name"), th("state", "json", "What it holds")];
  const rows = singletons.map((o) => [el("td", {}, o.kind), el("td", {}, o.name), el("td", { class: "state" }, JSON.stringify(o.state))]);
  return sheet("Singletons", ` ${singletons.length} · ${label}`, head, rows);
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
// The lessons of a part, as [lesson, its index] pairs.
const inPart = (part) => LESSONS.map((x, k) => [x, k]).filter(([x]) => x.part === part);
function open(l, i, push = true) {
  keep();
  lang = LANGS[l] ? l : "python";
  try { localStorage.setItem("fn:lang", lang); } catch {}
  at = Math.min(Math.max(0, i | 0), LESSONS.length - 1);
  const L = LESSONS[at];
  document.body.dataset.lang = lang;   // the lesson's text shows this language's words (fn.css)
  for (const b of document.querySelectorAll(".langs button")) b.setAttribute("aria-selected", String(b.dataset.lang === lang));
  // The course's parts, and the lessons of this one.
  const part = PARTS.find((p) => p.id === L.part) ?? PARTS[0], shown = inPart(part.id), n = shown.findIndex(([, k]) => k === at);
  $("parts").replaceChildren(...PARTS.map((p) => {
    const b = document.createElement("button");
    b.type = "button"; b.setAttribute("role", "tab"); b.dataset.part = p.id; b.textContent = p.title;
    b.setAttribute("aria-selected", String(p === part));
    return b;
  }));
  $("lessons").replaceChildren(...shown.map(([x, k]) => {
    const li = document.createElement("li"), b = document.createElement("button");
    b.type = "button"; b.textContent = x.title; b.dataset.i = k;
    if (k === at) b.setAttribute("aria-current", "true");
    li.append(b);
    return li;
  }));
  showList(false);
  $("lesson-n").textContent = `${part.title} · lesson ${n + 1} of ${shown.length}`;
  $("lesson-title").textContent = L.title;
  $("lesson-text").innerHTML = L.text;
  $("tries").replaceChildren(...L.tries.map((t, k) => {
    const li = document.createElement("li"), b = document.createElement("button");
    const m = t.method ?? "GET";
    b.type = "button"; b.dataset.k = k;
    b.innerHTML = `${t.say ? `<span class="say">${esc(t.say)}</span>` : ""}<span class="req"><span class="m ${m}">${m}</span> ${esc(t.url.replace(/^http:\/\//, ""))}${t.body ? ` <span class="b">${esc(t.body.length > 60 ? t.body.slice(0, 57) + "…" : t.body)}</span>` : ""}</span><span class="got"></span>`;
    b.title = `${m} ${t.url}${t.body ? "\n" + t.body : ""}`;
    li.append(b); return li;
  }));
  // Back and Next: within the part, then on to the next part's first lesson.
  const before = shown[n - 1]?.[1] ?? inPart(PARTS[PARTS.indexOf(part) - 1]?.id).at(-1)?.[1];
  const after = shown[n + 1]?.[1] ?? inPart(PARTS[PARTS.indexOf(part) + 1]?.id)[0]?.[1];
  const step = (b, k, label) => { b.hidden = k === undefined; if (k !== undefined) { b.dataset.i = k; b.textContent = label(LESSONS[k]); } };
  step($("prev"), before, () => "← Back");
  step($("next"), after, (x) => `Next: ${x.part === L.part ? x.title : PARTS.find((p) => p.id === x.part).title} →`);
  $("fn-tabs").replaceChildren(...L.fns.map((f, k) => {
    const b = document.createElement("button");
    b.type = "button"; b.setAttribute("role", "tab"); b.dataset.i = k; b.textContent = `${f.name}/${LANGS[lang].file}`;
    return b;
  }));
  fnAt = 0;
  showFn(0, false);
  document.title = `${L.title} · ${part.title} (${LANGS[lang].title})`;
  if (push) history.replaceState(null, "", `#${lang}/${L.id}`);
  if (browser) { browser.show(intro()); document.querySelector("#browser .br-url input").value = L.tries[0].url; }
  if (!$("p-db").hidden) showDatabases();
}
// The list of the part's lessons, folded away until asked for.
function showList(on) {
  $("lessons").hidden = !on;
  $("toggle-lessons").setAttribute("aria-expanded", String(on));
}
const intro = () => `<!doctype html><meta http-equiv="Content-Security-Policy" content="${CSP}"><body style="font:15px/1.5 system-ui,sans-serif;margin:1.5rem;color:#333"><h2 style="margin:0 0 .5rem">${esc(LESSONS[at].title)}</h2><p>Answers appear here. Press a request under <b>Try it</b>, or type an address such as <code>${esc(LESSONS[at].tries[0].url)}</code> and press Go.</p>`;
function tryIt(t) {
  // A try's body is JSON, or a form's fields with `form: true`.
  browser.open(t.url, t.method && t.method !== "GET" ? { method: t.method, body: t.body ?? "", json: !t.form } : {});
}
// #LANG/ID (a lesson by its id), #LANG/N (the Nth lesson), or #ID alone
// (the landing page's links to each part: in the language last chosen).
const fromHash = () => {
  const m = /^#([\w-]+)(?:\/([\w-]+))?/.exec(location.hash);
  if (!m) return [lastLang(), 0];
  const [l, what] = LANGS[m[1]] ? [m[1], m[2]] : [lastLang(), m[1]];
  const byId = LESSONS.findIndex((x) => x.id === what);
  return [l, byId >= 0 ? byId : (+what || 1) - 1];
};

document.querySelector(".langs").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(b.dataset.lang, at); });
$("parts").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(lang, inPart(b.dataset.part)[0][1]); });
$("toggle-lessons").addEventListener("click", () => showList($("lessons").hidden));
$("lessons").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) open(lang, +b.dataset.i); });
for (const id of ["prev", "next"]) $(id).addEventListener("click", (e) => { open(lang, +e.currentTarget.dataset.i); $("lesson-title").scrollIntoView({ block: "nearest" }); });
$("fn-tabs").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) showFn(+b.dataset.i); });
$("tries").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b || busy) return;
  pressed = b;
  b.querySelector(".got").textContent = "…";
  tryIt(LESSONS[at].tries[+b.dataset.k]);
  // On a narrow screen the browser is below: bring its answer into view.
  $("browser").scrollIntoView({ block: "nearest", behavior: "smooth" });
});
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
window.__fn = { open, tryIt, get lang() { return lang; }, get at() { return at; }, get editor() { return ed; }, get browser() { return browser; }, get busy() { return busy; }, get done() { return done; }, showDatabases, ready: () => ready };
