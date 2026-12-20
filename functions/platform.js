// A simulated Lab functions platform, in the page: functions written in
// Python or JavaScript answer HTTP requests, call each other, and keep
// state in tables of records and singletons, with the APIs Lab's runtimes give them
// (Lab's core/CAPABI.md: "Calls between functions", "Databases").
//
// Each request runs its function from scratch, as a fresh clone of a
// template does on Lab: python.wasm (CPython 3.12) or qjs.wasm (QuickJS)
// on an in-memory file system holding the function's files at /app and
// the runtime at /lab. What the function asks of the platform it writes
// to a device file and reads the answer back from it, synchronously:
//
//   /dev/lab/db       the db link: tables' and singletons' REST calls (lab_db / env.TABLES)
//   /dev/lab/call     an HTTP request for another function (call())
//   /dev/lab/respond  the function's response
//
// The answers are the wire answers Lab's db task and egress task give, so
// the runtime libraries (lib/) are Lab's own, with only their transport
// changed. Tables of records and singletons are kept as on Lab, in Lab's
// own native document store (docstore/, built as docstore.wasm) on an
// in-memory bucket, and what a request changed is saved through `save`
// (the page keeps it in IndexedDB). As on Lab since its PR 402, there is
// no SQL.
//
// It runs in a worker (worker.js) in the page, and in Node for the tests.
import { WASI, File, Directory, OpenFile, PreopenDirectory, ConsoleStdout } from "../kubernetes/wasi-shim.js";

const enc = new TextEncoder(), dec = new TextDecoder();
export const LIMITS = { calls: 32, dbCalls: 32, batch: 100, depth: 8, body: 1 << 20 };
const NAME = /^[a-z0-9-]{1,64}$/;
const OFLAGS_TRUNC = 8;

// A device file: what a run writes to it (opened for writing, so
// truncated) is handled when it closes, and the answer is what it then
// reads.
class Device extends File {
  constructor(handle) { super(new Uint8Array()); this.handle = handle; }
  path_open(oflags, rights, fdflags) {
    if (!(oflags & OFLAGS_TRUNC)) return { ret: 0, fd_obj: new OpenFile(this) };
    const dev = this, buf = new File(new Uint8Array());
    const fd = new OpenFile(buf);
    fd.fd_close = () => { dev.data = dev.handle(buf.data); return 0; };
    return { ret: 0, fd_obj: fd };
  }
}

const b64 = (bytes) => { let s = ""; for (let i = 0; i < bytes.length; i += 8192) s += String.fromCharCode.apply(null, bytes.subarray(i, i + 8192)); return btoa(s); };
const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
const cat = (bs) => { const b = new Uint8Array(bs.reduce((a, x) => a + x.length, 0)); let o = 0; for (const x of bs) { b.set(x, o); o += x.length; } return b; };
const REASONS = { 200: "OK", 201: "Created", 204: "No Content", 301: "Moved Permanently", 302: "Found", 304: "Not Modified", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden", 404: "Not Found", 405: "Method Not Allowed", 409: "Conflict", 422: "Unprocessable Content", 429: "Too Many Requests", 500: "Internal Server Error", 502: "Bad Gateway", 503: "Service Unavailable" };

// An HTTP/1.1 message as the runtimes write it: { line, headers, body }.
function parseWire(bytes) {
  let end = -1;
  for (let i = 0; i + 3 < bytes.length; i++) if (bytes[i] === 13 && bytes[i + 1] === 10 && bytes[i + 2] === 13 && bytes[i + 3] === 10) { end = i; break; }
  if (end < 0) throw new Error("an HTTP message with no end to its head");
  const [line, ...rest] = dec.decode(bytes.subarray(0, end)).split("\r\n");
  const headers = rest.map((l) => { const i = l.indexOf(":"); return [l.slice(0, i).trim().toLowerCase(), l.slice(i + 1).trim()]; });
  return { line, headers, body: bytes.slice(end + 4) };
}
function wireResponse(status, headers, body) {
  let head = `HTTP/1.1 ${status} ${REASONS[status] ?? "Status"}\r\n`;
  for (const [k, v] of headers) if (k !== "content-length" && k !== "transfer-encoding") head += `${k}: ${v}\r\n`;
  // Chunked, as Lab's egress and db tasks answer.
  const chunk = body.length ? [enc.encode(`${body.length.toString(16)}\r\n`), body, enc.encode("\r\n")] : [];
  return cat([enc.encode(head + "transfer-encoding: chunked\r\n\r\n"), ...chunk, enc.encode("0\r\n\r\n")]);
}
const jsonAnswer = (v, status = 200) => wireResponse(status, [["content-type", "application/json"]], enc.encode(JSON.stringify(v)));

// Lab's native document store (docstore/: Lab's core/guest/linux/docstore,
// built for the page as docstore.wasm), on an in-memory bucket. `saved` is
// the bucket as last saved (its JSON, as bytes). call({ op, db, ... }) is
// one of its calls (docstore/src/lib.rs); dump() the bucket, to save.
export function docstoreRunner(mod, saved) {
  const inst = new WebAssembly.Instance(mod, { env: { now: () => Date.now() } });
  const x = inst.exports;
  const call = (req) => {
    const b = enc.encode(JSON.stringify(req));
    const p = x.alloc(b.length);
    new Uint8Array(x.memory.buffer).set(b, p);
    const r = BigInt.asUintN(64, x.call(p, b.length));
    const at = Number(r >> 32n), n = Number(r & 0xffffffffn);
    const out = JSON.parse(dec.decode(new Uint8Array(x.memory.buffer).slice(at, at + n)));
    x.free(at, n);
    return out;
  };
  if (saved) { const r = call({ op: "load", objects: JSON.parse(dec.decode(saved)).objects }); if (r.error) throw new Error(`the saved documents could not be read: ${r.error}`); }
  return { call, dump: () => enc.encode(JSON.stringify(call({ op: "dump" }))) };
}

// The platform: `programs` are compiled WebAssembly.Modules ({ python,
// qjs, docstore }: docstore.wasm, Lab's native document store); `lib` the
// runtime's files ({ "path": text } under /lab); `saved` what was kept
// from before ({ STORE: the store's bucket }).
export const STORE = "docstore";
export function makePlatform({ programs, lib, saved = {} }) {
  const store = programs.docstore ? docstoreRunner(programs.docstore, saved[STORE]) : null;
  const libTree = () => {
    const root = new Map();
    for (const [p, text] of Object.entries(lib)) {
      const parts = p.split("/"), last = parts.pop();
      let m = root;
      for (const d of parts) { if (!m.has(d)) m.set(d, new Directory(new Map())); m = m.get(d).contents; }
      m.set(last, new File(enc.encode(text), { readonly: true }));
    }
    return new Directory(root);
  };
  let tenant = "default", fns = new Map();

  // A function's databases: [label, key], its first first.
  function databasesOf(fn) {
    const out = [];
    if (fn.db) out.push([fn.name, `${tenant}/fn/${fn.name}`]);
    for (const n of fn.databases ?? []) out.push([n, `${tenant}/db/${n}`]);
    return out;
  }
  function lineOf(fn) {
    const parts = [fn.name, `tenant=${tenant}`, fn.lang === "python" ? "python" : "jsrt"];
    if (fn.calls?.length) parts.push(`call=${fn.calls.join(",")}`);
    if (fn.vars && Object.keys(fn.vars).length) parts.push(`env=${fn.name}.env`);
    if (fn.db && fn.databases?.length) parts.push("db", `db=${fn.databases.join(",")}`);
    else if (fn.db) parts.push("db");
    else if (fn.databases?.length) parts.push(`db=${fn.databases.join(",")}`);
    return parts.join(" ");
  }

  // Run `fn` for `req` ({ method, path, headers, body }): its response
  // ({ status, headers, body }), with what it logged and did added to `ctx`.
  function run(fn, req, ctx) {
    const t0 = performance.now();
    const counts = { calls: 0, db: 0 };
    let response = null;
    // Lines as they come, each with its function's name (as a log tail).
    const log = (stream) => {
      let rest = "";
      const f = (d) => { rest += dec.decode(d, { stream: true }); const lines = rest.split("\n"); rest = lines.pop(); for (const l of lines) ctx.log.push({ fn: fn.name, stream, text: l }); };
      f.flush = () => { if (rest) ctx.log.push({ fn: fn.name, stream, text: rest }); rest = ""; };
      return f;
    };
    const out = log("out"), err = log("err");
    const devices = new Map([
      ["respond", new Device((bytes) => { try { response = JSON.parse(dec.decode(bytes)); } catch { response = null; } return new Uint8Array(); })],
      ["db", new Device((bytes) => dbDevice(fn, bytes, counts, ctx))],
      ["call", new Device((bytes) => callDevice(fn, bytes, counts, ctx))],
    ]);
    const app = new Map(Object.entries(fn.files).map(([k, v]) => [k, new File(enc.encode(v))]));
    const root = new Map([["app", new Directory(app)], ["lab", libTree()], ["dev", new Directory(new Map([["lab", new Directory(devices)]]))], ["tmp", new Directory(new Map())]]);
    const stdin = enc.encode(JSON.stringify({ method: req.method, path: req.path, headers: req.headers, body: b64(req.body), url: req.url }));
    const py = fn.lang === "python";
    const argv = py ? ["python", "-S", "/lab/run.py"] : ["qjs", "--std", "/lab/run.js"];
    // Its environment (env= on its line): `vars`, named in LAB_VARS for JS's env.
    const vars = Object.entries(fn.vars ?? {}).map(([k, v]) => `${k}=${v}`);
    if (vars.length) vars.push(`LAB_VARS=${Object.keys(fn.vars).join(",")}`);
    const w = new WASI(argv, ["HOME=/tmp", "PYTHONDONTWRITEBYTECODE=1", `LAB_FUNCTION=${fn.name}`, ...vars], [new OpenFile(new File(stdin)), new ConsoleStdout(out), new ConsoleStdout(err), new PreopenDirectory("/", root)], { debug: false });
    let code;
    try {
      const inst = new WebAssembly.Instance(py ? programs.python : programs.qjs, { wasi_snapshot_preview1: w.wasiImport });
      code = w.start(inst);
    } catch (e) {
      code = 134;
      err(enc.encode(`\n${fn.name}: the function stopped (${e?.message ?? e})\n`));
    }
    out.flush(); err.flush();
    const ms = Math.round(performance.now() - t0);
    if (!response) {
      if (code === 0) ctx.log.push({ fn: fn.name, stream: "err", text: `${fn.name}: the function ended without a response` });
      return { status: 500, headers: [["content-type", "text/plain; charset=utf-8"]], body: enc.encode("Internal Server Error\n"), ms };
    }
    return { status: response.status, headers: response.headers, body: unb64(response.body), ms };
  }

  // /dev/lab/db: the db link. Lab's db task takes REST calls on it:
  // tables of records and singletons (restCall).
  function dbDevice(fn, bytes, counts, ctx) {
    const t0 = performance.now();
    let m;
    try { m = parseWire(bytes); } catch (e) { return jsonAnswer({ error: e.message, kind: "refused", code: "LAB_BAD_REQUEST" }, 400); }
    const [method, target = ""] = m.line.split(" ");
    if (target.startsWith("/v0/") || target.startsWith("/singleton/")) return restCall(fn, databasesOf(fn), method, target, m.body, counts, ctx, t0);
    const error = "a request is /v0/BASE/TABLE (tables of records) or /singleton/BASE/KIND/NAME";
    ctx.trace.push({ fn: fn.name, kind: "rest", db: "?", what: `${method} ${target}`, error });
    return jsonAnswer({ error, kind: "refused", code: "LAB_BAD_REQUEST" }, 400);
  }

  // The db link's REST calls (Lab PR 402): tables of records,
  // /v0/BASE/TABLE[/RECORD] and /v0/BASE/batch, and singletons,
  // /singleton/BASE/KIND/NAME. BASE is _ for the function's own database
  // (its line's first), else a name its line gives it.
  function restCall(fn, mine, method, target, body, counts, ctx, t0) {
    const seg = target.split("?")[0].split("/")[2] ?? "";
    let base;
    try { base = decodeURIComponent(seg); } catch { base = seg; }
    const what = `${method} ${target}`;
    const text = dec.decode(body);
    const refuse = (error) => { ctx.trace.push({ fn: fn.name, kind: "rest", db: base, what, body: text, error }); return jsonAnswer({ error, kind: "refused" }, 403); };
    if (!mine.length) return refuse("this function has no database (no db on its tenant's line, or no db task)");
    if (++counts.db > LIMITS.dbCalls) return refuse(`too many database calls: this request has made all it may (${LIMITS.dbCalls})`);
    const found = base === "_" ? mine[0] : mine.find(([n]) => n === base);
    if (!found) return refuse(`${base} is not a database this function has (db=NAME on its tenant's line)`);
    if (!store) return refuse("tables are not on this platform");
    const [label, key] = found;
    const r = store.call({ op: "rest", db: key, method, target, body: text });
    if (r.status === 200 && !(method === "GET" || target.endsWith("/listRecords"))) ctx.dirty.add(STORE);
    ctx.trace.push({ fn: fn.name, kind: "rest", db: label, own: key.includes("/fn/"), what, body: text, status: r.status, error: r.status === 200 ? undefined : r.body?.error, answer: r.status === 200 ? r.body : undefined, ms: Math.round(performance.now() - t0) });
    return jsonAnswer(r.body ?? { error: r.error, kind: "sql", code: r.code }, r.status ?? 400);
  }

  // /dev/lab/call: "METHOD http://NAME/path HTTP/1.1", headers, body.
  function callDevice(fn, bytes, counts, ctx) {
    const refuse = (code, why, to = "?") => { ctx.trace.push({ fn: fn.name, kind: "call", to, error: why }); return enc.encode(`LAB-ERR ${code} ${why}\r\n`); };
    let m;
    try { m = parseWire(bytes); } catch (e) { return refuse("HTTP-request-denied", e.message); }
    const [method, target] = m.line.split(" ");
    const u = new URL(target);
    const name = u.hostname;
    if (!(fn.calls ?? []).includes(name)) return refuse("HTTP-request-denied", `${name} is not a function this one may call (call= on its tenant's line)`, name);
    if (++counts.calls > LIMITS.calls) return refuse("HTTP-request-denied", `too many calls: this request has made all it may (${LIMITS.calls})`, name);
    const callee = fns.get(name);
    if (!callee) return refuse("destination-not-found", `no function ${name} on this tenant`, name);
    if (ctx.depth + 1 >= LIMITS.depth) return refuse("loop-detected", `a chain of more than ${LIMITS.depth} calls`, name);
    const at = ctx.trace.length;
    ctx.trace.push(null);
    ctx.depth++;
    const r = run(callee, { method, path: u.pathname + u.search, url: `http://${name}.lab.test${u.pathname}${u.search}`, headers: m.headers.filter(([k]) => k !== "content-length").concat([["x-lab-caller", fn.name]]), body: m.body }, ctx);
    ctx.depth--;
    ctx.trace[at] = { fn: fn.name, kind: "call", to: name, method, path: u.pathname + u.search, status: r.status, ms: r.ms };
    return wireResponse(r.status, r.headers, r.body);
  }

  return {
    // Put a tenant's functions up: [{ name, lang, files, db, databases, calls }].
    deploy(name, list) {
      tenant = name;
      fns = new Map(list.map((f) => [f.name, f]));
      return list.map((f) => ({ name: f.name, line: lineOf(f) }));
    },
    // A request from the browser: { method, url, headers: [[k, v]], body }.
    request({ method = "GET", url, headers = [], body = new Uint8Array() }) {
      const ctx = { log: [], trace: [], dirty: new Set(), depth: 0 };
      const u = new URL(url);
      const name = u.hostname.endsWith(".lab.test") ? u.hostname.slice(0, -".lab.test".length) : null;
      const fn = name && fns.get(name);
      let r;
      if (!name) {
        // An address out of the lab, such as where a redirect leads: the
        // course reaches no other site, so it says where it would have gone.
        const esc = (s) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
        r = { status: 200, headers: [["content-type", "text/html; charset=utf-8"]], body: enc.encode(`<!doctype html><title>Outside the lab</title><body style="font:15px/1.5 system-ui,sans-serif;margin:2rem;color:#333"><h2 style="margin:0 0 .5rem">Outside the lab</h2><p>This browser only reaches the lesson's functions. On the internet it would now open <a href="${esc(u.href)}">${esc(u.href)}</a>.</p>`), ms: 0 };
      } else if (!fn) {
        const known = [...fns.keys()].map((n) => `http://${n}.lab.test/`);
        r = { status: 404, headers: [["content-type", "application/json"]], body: enc.encode(JSON.stringify({ error: `no function at ${u.host}`, functions: known })), ms: 0 };
      } else {
        const hs = headers.map(([k, v]) => [k.toLowerCase(), v]).filter(([k]) => k !== "host");
        // http://USER:PASSWORD@NAME.lab.test/: Basic credentials, as curl -u sends them.
        if (u.username && !hs.some(([k]) => k === "authorization")) hs.push(["authorization", `Basic ${btoa(`${decodeURIComponent(u.username)}:${decodeURIComponent(u.password)}`)}`]);
        u.username = ""; u.password = "";
        r = run(fn, { method: method.toUpperCase(), path: u.pathname + u.search, url: u.href, headers: [["host", u.host], ...hs, ...(body.length ? [["content-length", String(body.length)]] : [])], body }, ctx);
      }
      const save = {};
      if (ctx.dirty.size) save[STORE] = store.dump();
      return { ...r, log: ctx.log, trace: ctx.trace, save };
    },
    // Every database of the tenant: { label: { tables: { name: [record,
    // ...] }, singletons: [...] }, each part only if it holds something.
    inspect() {
      const out = {};
      const keys = new Set();
      for (const f of fns.values()) for (const [label, key] of databasesOf(f)) keys.add(JSON.stringify([key.includes("/fn/") ? `${label} (its own)` : label, key]));
      for (const s of keys) {
        const [label, key] = JSON.parse(s);
        const v = {};
        if (store) {
          const r = store.call({ op: "show", db: key });
          // A table's record is kept as the document {_id, c, f} (Lab's
          // docstore/src/tables.rs): shown as the record the API gives.
          const tables = {}, colls = {};
          for (const [c, docs] of Object.entries(r.collections ?? {})) {
            const isRec = (d) => typeof d._id === "string" && /^rec[0-9A-Za-z]{14}$/.test(d._id) && typeof d.c === "number" && d.f && typeof d.f === "object";
            if (docs.every(isRec)) tables[c] = docs.map((d) => ({ id: d._id, createdTime: new Date(d.c).toISOString(), fields: d.f }));
            else colls[c] = docs;
          }
          if (Object.keys(tables).length) v.tables = tables;
          if (Object.keys(colls).length) v.collections = colls;
          if (r.objects?.length) v.singletons = r.objects;
        }
        out[label] = v;
      }
      return out;
    },
    // Forget the tenant's databases: { gone: keys to delete, save: { key: bytes } to keep }.
    reset() {
      const gone = [], save = {};
      // (Keys of the SQL databases an older course kept.)
      for (const k of Object.keys(saved)) if (k.startsWith(`${tenant}/`)) { delete saved[k]; gone.push(k); }
      if (store) {
        for (const d of store.call({ op: "databases" }).databases ?? []) if (d.startsWith(`${tenant}/`)) store.call({ op: "drop", db: d });
        save[STORE] = store.dump();
      }
      return { gone, save };
    },
  };
}
