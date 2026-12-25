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
//   /dev/lab/db       the db link: tables' and singletons' REST calls (lemmas_db / env.TABLES)
//   /dev/lab/call     an HTTP request for another function (call())
//   /dev/lab/fetch    an outgoing request (fetch()): the course's internet
//                     is the tenant's own functions, at http://NAME.lab.test/
//   /dev/lab/obj      an object call (env.OBJECTS / lemmas_objects): the
//                     tenant's object storage, kept as the store's bucket is
//   /dev/lab/respond  the function's response
//
// A function whose line names a tail (`tail`) has its log posted to that
// function after each request, as Lab's tail task posts it in batches.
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
export const LIMITS = { calls: 32, dbCalls: 32, batch: 100, depth: 8, body: 1 << 20, object: 8 << 20 };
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
export const STORE = "docstore", OBJECTS = "objects";
export function makePlatform({ programs, lib, saved = {} }) {
  const store = programs.docstore ? docstoreRunner(programs.docstore, saved[STORE]) : null;
  // Object storage: "TENANT/KEY" -> { body (base64), type, etag, uploaded }.
  const objects = new Map(saved[OBJECTS] ? Object.entries(JSON.parse(dec.decode(saved[OBJECTS]))) : []);
  const dumpObjects = () => enc.encode(JSON.stringify(Object.fromEntries(objects)));
  // A tree of files from { "path/to/file": text }: the runtime's (read
  // only) at /lab, a function's at /app (an example's may have folders,
  // the Flask blog's packages).
  const tree = (files, readonly) => {
    const root = new Map();
    for (const [p, text] of Object.entries(files)) {
      const parts = p.split("/"), last = parts.pop();
      let m = root;
      for (const d of parts) { if (!m.has(d)) m.set(d, new Directory(new Map())); m = m.get(d).contents; }
      m.set(last, new File(typeof text === "string" ? enc.encode(text) : text, readonly ? { readonly: true } : undefined));
    }
    return new Directory(root);
  };
  const libTree = () => tree(lib, true);
  let tenant = "default", fns = new Map(), tails = new Set();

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
    if (fn.fetch) parts.push(`fetch=${fn.fetch}`);
    if (fn.obj) parts.push(`obj=${fn.obj}`);
    if (fn.tail) parts.push(`tail=${fn.tail}`);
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
    const counts = { calls: 0, db: 0, fetch: 0, obj: 0 };
    let response = null;
    // Lines as they come, each with its function's name (as a log tail),
    // and this run's own, with their times, for its tail.
    const lines = [];
    const push = (stream, text) => { ctx.log.push({ fn: fn.name, stream, text }); lines.push({ time: new Date().toISOString(), line: text }); };
    const log = (stream) => {
      let rest = "";
      const f = (d) => { rest += dec.decode(d, { stream: true }); const ls = rest.split("\n"); rest = ls.pop(); for (const l of ls) push(stream, l); };
      f.flush = () => { if (rest) push(stream, rest); rest = ""; };
      return f;
    };
    const out = log("out"), err = log("err");
    const devices = new Map([
      ["respond", new Device((bytes) => { try { response = JSON.parse(dec.decode(bytes)); } catch { response = null; } return new Uint8Array(); })],
      ["db", new Device((bytes) => dbDevice(fn, bytes, counts, ctx))],
      ["call", new Device((bytes) => callDevice(fn, bytes, counts, ctx))],
      ["fetch", new Device((bytes) => fetchDevice(fn, bytes, counts, ctx))],
      ["obj", new Device((bytes) => objDevice(fn, bytes, counts, ctx))],
    ]);
    const root = new Map([["app", tree(fn.files, false)], ["lab", libTree()], ["dev", new Directory(new Map([["lab", new Directory(devices)]]))], ["tmp", new Directory(new Map())]]);
    const stdin = enc.encode(JSON.stringify({ method: req.method, path: req.path, headers: req.headers, body: b64(req.body), url: req.url }));
    const py = fn.lang === "python";
    const argv = py ? ["python", "-S", "/lab/run.py"] : ["qjs", "--std", "/lab/run.js"];
    // Its environment (env= on its line): `vars`, named in LEMMAS_VARS for JS's env.
    const vars = Object.entries(fn.vars ?? {}).map(([k, v]) => `${k}=${v}`);
    if (vars.length) vars.push(`LEMMAS_VARS=${Object.keys(fn.vars).join(",")}`);
    const w = new WASI(argv, ["HOME=/tmp", "PYTHONDONTWRITEBYTECODE=1", `LEMMAS_FUNCTION=${fn.name}`, ...vars], [new OpenFile(new File(stdin)), new ConsoleStdout(out), new ConsoleStdout(err), new PreopenDirectory("/", root)], { debug: false });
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
    // How the run ended, for a tail: as the core's "[core] end OUTCOME" line says.
    if (fn.tail) ctx.runs.push({ fn: fn.name, outcome: code === 0 ? "ok" : code === 134 ? "crash" : "exit", wall_us: ms * 1000, lines });
    if (!response) {
      if (code === 0) ctx.log.push({ fn: fn.name, stream: "err", text: `${fn.name}: the function ended without a response` });
      return { status: 500, headers: [["content-type", "text/plain; charset=utf-8"]], body: enc.encode("Internal Server Error\n"), ms };
    }
    return { status: response.status, headers: response.headers, body: unb64(response.body), ms };
  }

  // /dev/lab/db: the db link. Lab's db task takes REST calls on it:
  // tables of records, attachments and singletons (restCall), and
  // automations and their events.
  function dbDevice(fn, bytes, counts, ctx) {
    const t0 = performance.now();
    let m;
    try { m = parseWire(bytes); } catch (e) { return jsonAnswer({ error: e.message, kind: "refused", code: "LEMMAS_BAD_REQUEST" }, 400); }
    const [method, target = ""] = m.line.split(" ");
    if (/^\/(v0|singleton|attachments|automations|events)\//.test(target)) return restCall(fn, databasesOf(fn), method, target, m.body, counts, ctx, t0);
    const error = "a request is /v0/BASE/TABLE[/RECORD] (tables of records), /v0/BASE/batch, /singleton/BASE/KIND/NAME or /automations/BASE[/NAME]";
    ctx.trace.push({ fn: fn.name, kind: "rest", db: "?", what: `${method} ${target}`, error });
    return jsonAnswer({ error, kind: "refused", code: "LEMMAS_BAD_REQUEST" }, 400);
  }

  // The tenant's functions as Lab's registry lists them, and each of the
  // page's database keys as Lab's (a function's own: its name; the
  // tenant's: 0.NAME), for the db task's check of an automation's
  // function (its line must give it the database).
  function registry() {
    const lines = [], keys = {};
    for (const f of fns.values()) {
      if (tails.has(f.name)) continue;
      lines.push([f.name, "tenant=0", ...(f.db ? ["db"] : []), ...(f.databases?.length ? [`db=${f.databases.join(",")}`] : [])].join(" "));
      for (const [label, key] of databasesOf(f)) keys[key] = key.includes("/fn/") ? label : `0.${label}`;
    }
    return { lines: lines.join("\n"), keys };
  }

  // The db link's REST calls (Lab PR 402 and since): tables of records,
  // /v0/BASE/TABLE[/RECORD] and /v0/BASE/batch, attachments,
  // /attachments/BASE/ID, singletons, /singleton/BASE/KIND/NAME, and
  // automations, /automations/BASE[/NAME] and /events/BASE/ID. BASE is _
  // for the function's own database (its line's first), else a name its
  // line gives it. The answer is the db task's, as it sends it.
  function restCall(fn, mine, method, target, body, counts, ctx, t0) {
    const seg = target.split("?")[0].split("/")[2] ?? "";
    let base;
    try { base = decodeURIComponent(seg); } catch { base = seg; }
    const what = `${method} ${target}`;
    const binary = /\/uploadAttachment(\?|$)/.test(target);
    const text = binary ? `(${body.length} bytes)` : dec.decode(body);
    const refuse = (error) => { ctx.trace.push({ fn: fn.name, kind: "rest", db: base, what, body: text, error }); return jsonAnswer({ error, kind: "refused", code: "LEMMAS_NO_DATABASE" }, 403); };
    if (!mine.length) return refuse("this function has no database (no db on its tenant's line, or no db task)");
    if (++counts.db > LIMITS.dbCalls) return refuse(`too many database calls: this request has made all it may (${LIMITS.dbCalls})`);
    const found = base === "_" ? mine[0] : mine.find(([n]) => n === base);
    if (!found) return refuse(`${base} is not a database this function has (db=NAME on its tenant's line)`);
    if (!store) return refuse("tables are not on this platform");
    const [label, key] = found;
    const reg = /^\/automations\//.test(target) ? registry() : null;
    const r = store.call({ op: "rest", db: key, method, target, ...(binary ? { body64: b64(body) } : { body: text }), by: `fn:${fn.name}`, ...(reg ? { lines: reg.lines, key: reg.keys[key] } : {}) });
    const reads = method === "GET" || /\/(listRecords|totals)$/.test(target.split("?")[0]) || target.startsWith("/events/");
    if (r.status === 200 && !reads) ctx.dirty.add(STORE);
    const file = r.status === 200 && r.body && typeof r.body.file === "string" && typeof r.body.type === "string";
    ctx.trace.push({ fn: fn.name, kind: "rest", db: label, own: key.includes("/fn/"), what, body: text, status: r.status, error: r.status === 200 ? undefined : r.body?.error, answer: r.status === 200 ? (file ? { type: r.body.type, bytes: atob(r.body.file).length } : r.body) : undefined, ms: Math.round(performance.now() - t0) });
    return r.wire ? unb64(r.wire) : jsonAnswer(r.body ?? { error: r.error, kind: "refused", code: r.code }, r.status ?? 400);
  }

  // The automations' events (Lab's db task's auto_task and send): those
  // the request's writes made, and what a sweep finds due (schedules,
  // alarms, tries again), each sent to its function as a request through
  // the gateway, as a visitor's would be. How the function answered
  // (2xx: done; 408, 429, 5xx: again later; else given up) goes back to
  // the store. An event's function may write records that make more
  // events: those go in the next round, up to 8.
  function deliverEvents(ctx) {
    if (!store) return;
    for (let round = 0; round < 8; round++) {
      const reg = registry();
      const { jobs = [] } = store.call({ op: "jobs", lines: reg.lines, keys: reg.keys });
      if (!jobs.length) return;
      ctx.dirty.add(STORE);
      for (const j of jobs) {
        const f = fns.get(j.function);
        if (j.refused || !f) { ctx.trace.push({ fn: j.function, kind: "automation", automation: j.automation, event: j.id, error: j.refused ?? `no function ${j.function}` }); continue; }
        const m = parseWire(unb64(j.request));
        const [method, path] = m.line.split(" ");
        const t0 = performance.now(), at = ctx.trace.length;
        ctx.trace.push(null);
        const r = run(f, { method, path, url: `http://${f.name}.lab.test${path}`, headers: [["host", `${f.name}.lab.test`], ...m.headers.filter(([k]) => k !== "host" && k !== "connection")], body: m.body }, ctx);
        const ms = Math.round(performance.now() - t0);
        ctx.trace[at] = { fn: f.name, kind: "automation", automation: j.automation, event: j.id, method, path, status: r.status, ms };
        store.call({ op: "finish", id: j.id, status: r.status, ms });
      }
    }
  }

  // /dev/lab/fetch: "METHOD URL HTTP/1.1", headers, body, as Lab's egress
  // task takes it (fetch= on the line, a count per request). The course
  // reaches no other site, so its internet is the tenant's functions at
  // http://NAME.lab.test/ (a tail's isn't public).
  function fetchDevice(fn, bytes, counts, ctx) {
    const t0 = performance.now();
    const refuse = (code, why, to = "?") => { ctx.trace.push({ fn: fn.name, kind: "fetch", to, error: why }); return enc.encode(`LAB-ERR ${code} ${why}\r\n`); };
    let m;
    try { m = parseWire(bytes); } catch (e) { return refuse("HTTP-request-denied", e.message); }
    const [method, target] = m.line.split(" ");
    let u;
    try { u = new URL(target); } catch { return refuse("HTTP-request-URI-invalid", `${target}: not a URL`); }
    if (!fn.fetch) return refuse("HTTP-request-denied", "this function may make no outgoing requests (no fetch= on its tenant's line)", u.host);
    if (++counts.fetch > fn.fetch) return refuse("HTTP-request-denied", `too many subrequests: this request has made all its tenant allows (fetch=${fn.fetch})`, u.host);
    const name = u.hostname.endsWith(".lab.test") ? u.hostname.slice(0, -".lab.test".length) : null;
    const callee = name && fns.get(name);
    if (!callee || tails.has(name)) return refuse("destination-not-found", `${u.host}: the course's internet is this lesson's functions, at http://NAME.lab.test/`, u.host);
    if (ctx.depth + 1 >= LIMITS.depth) return refuse("loop-detected", `a chain of more than ${LIMITS.depth} requests`, u.host);
    const at = ctx.trace.length;
    ctx.trace.push(null);
    ctx.depth++;
    const r = run(callee, { method, path: u.pathname + u.search, url: u.href, headers: [["host", u.host], ...m.headers.filter(([k]) => k !== "content-length" && k !== "host")], body: m.body }, ctx);
    ctx.depth--;
    ctx.trace[at] = { fn: fn.name, kind: "fetch", to: u.host, method, path: u.pathname + u.search, status: r.status, ms: Math.round(performance.now() - t0) };
    return wireResponse(r.status, r.headers, r.body);
  }

  // /dev/lab/obj: one object call, as Lab's objects task takes it (obj= on
  // the line): GET, HEAD, PUT (If-Match, If-None-Match: *) and DELETE
  // /KEY, and GET /?prefix=&after=&limit=&delimiter= for a listing. Every
  // function of the tenant shares its objects; no other tenant sees them.
  function objDevice(fn, bytes, counts, ctx) {
    const answer = (status, fields = [], body = new Uint8Array(), note) => {
      ctx.trace.push({ fn: fn.name, kind: "obj", what: `${method} ${target}`, status, note, error: status >= 400 && status !== 404 && status !== 412 ? dec.decode(body) : undefined });
      return wireResponse(status, fields, body);
    };
    let m, method = "?", target = "?";
    try { m = parseWire(bytes); [method, target] = m.line.split(" "); } catch (e) { return answer(400, [], enc.encode(e.message)); }
    if (!fn.obj) return answer(403, [], enc.encode("this function may not use object storage (no obj= on its tenant's line)"));
    if (++counts.obj > fn.obj) return answer(429, [], enc.encode(`too many object calls: this request has made all its tenant allows (obj=${fn.obj})`));
    const q = target.indexOf("?"), path = q < 0 ? target : target.slice(0, q);
    const header = (k) => m.headers.find(([h]) => h === k)?.[1];
    if (path === "/" && method === "GET") {
      const p = new URLSearchParams(q < 0 ? "" : target.slice(q + 1));
      const prefix = p.get("prefix") ?? "", after = p.get("after") ?? "", delim = p.get("delimiter"), limit = Math.min(Math.max(+(p.get("limit") ?? 1000) || 1000, 1), 1000);
      const mine = [...objects.keys()].filter((k) => k.startsWith(`${tenant}/`)).map((k) => k.slice(tenant.length + 1)).filter((k) => k.startsWith(prefix) && k > after).sort();
      const out = { objects: [], prefixes: [], truncated: false };
      for (const k of mine) {
        if (out.objects.length + out.prefixes.length >= limit) { out.truncated = true; break; }
        const rest = k.slice(prefix.length), d = delim ? rest.indexOf(delim) : -1;
        if (d >= 0) { const pre = prefix + rest.slice(0, d + delim.length); if (!out.prefixes.includes(pre)) out.prefixes.push(pre); out.cursor = k; continue; }
        const o = objects.get(`${tenant}/${k}`);
        out.objects.push({ key: k, size: atob(o.body).length, etag: `"${o.etag}"`, uploaded: o.uploaded });
        out.cursor = k;
      }
      if (!out.truncated) delete out.cursor;
      return answer(200, [["content-type", "application/json"]], enc.encode(JSON.stringify(out)), `${out.objects.length} objects`);
    }
    let key;
    try { key = path.slice(1).split("/").map(decodeURIComponent).join("/"); } catch { return answer(400, [], enc.encode("a key is UTF-8")); }
    if (!key || key.length > 1024 || /[\x00-\x1f\x7f\\]/.test(key) || key.split("/").slice(0, key.endsWith("/") ? -1 : undefined).some((s) => s === "" || s === "." || s === "..")) return answer(400, [], enc.encode(`${key}: a key is 1 to 1024 bytes, no control character or \\, and no empty, . or .. part`));
    const id = `${tenant}/${key}`, o = objects.get(id);
    const fields = (x) => [["etag", `"${x.etag}"`], ["size", String(atob(x.body).length)], ...(x.type ? [["content-type", x.type]] : []), ["last-modified", new Date(x.uploaded).toUTCString()]];
    if (method === "GET" || method === "HEAD") return o ? answer(200, fields(o), method === "GET" ? unb64(o.body) : new Uint8Array()) : answer(404);
    if (method === "DELETE") { if (objects.delete(id)) ctx.dirty.add(OBJECTS); return answer(204); }
    if (method === "PUT") {
      if (m.body.length > LIMITS.object) return answer(413, [], enc.encode(`an object is at most ${LIMITS.object >> 20} MiB`));
      const im = header("if-match"), inm = header("if-none-match");
      if ((inm === "*" && o) || (im !== undefined && (!o || im.replace(/"/g, "") !== o.etag))) return answer(412);
      // An ETag of its bytes, as S3's is (MD5 there; a hash of our own here).
      let h = 0x811c9dc5;
      for (const b of m.body) h = Math.imul(h ^ b, 0x01000193) >>> 0;
      const x = { body: b64(m.body), type: header("content-type"), etag: `${h.toString(16).padStart(8, "0")}${m.body.length.toString(16)}`, uploaded: new Date().toISOString() };
      objects.set(id, x);
      ctx.dirty.add(OBJECTS);
      return answer(200, fields(x).filter(([k]) => k !== "content-type"), new Uint8Array(), `${m.body.length} bytes`);
    }
    return answer(405);
  }

  // A tailed function's log, posted to its tail after each request, as
  // Lab's tail task posts a batch: POST /tail, X-Lemmas-Tail: the function,
  // its lines grouped by run (core/README.md, "Tail functions"). On Lab a
  // batch goes once its first line has waited flush_ms (1 s), or 64 KiB.
  function deliverTails(ctx) {
    const by = new Map();
    for (const r of ctx.runs) { if (!by.has(r.fn)) by.set(r.fn, []); by.get(r.fn).push(r); }
    for (const [name, runs] of by) {
      const f = fns.get(name), tail = fns.get(f.tail);
      if (!tail) continue;
      const events = runs.map((r) => ({ run: ++runSeq, outcome: r.outcome, cpu_us: r.wall_us, wall_us: r.wall_us, error: null, logs: r.lines.map((l) => { const o = { time: l.time, offset: offsets.get(name) ?? 0, core: false, line: l.line }; offsets.set(name, o.offset + enc.encode(l.line).length + 1); return o; }) }));
      const body = enc.encode(JSON.stringify({ function: name, dropped_lines: 0, lost_bytes: 0, events }));
      const t0 = performance.now(), at = ctx.trace.length;
      ctx.trace.push(null);
      const r = run(tail, { method: "POST", path: "/tail", url: `http://${tail.name}.lab.test/tail`, headers: [["host", `${tail.name}.lab.test`], ["content-type", "application/json"], ["x-lemmas-tail", name], ["content-length", String(body.length)]], body }, ctx);
      ctx.trace[at] = { fn: name, kind: "tail", to: tail.name, method: "POST", path: "/tail", status: r.status, ms: Math.round(performance.now() - t0), note: `${events.reduce((a, e) => a + e.logs.length, 0)} lines` };
    }
  }
  let runSeq = 0;
  const offsets = new Map();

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
    const r = run(callee, { method, path: u.pathname + u.search, url: `http://${name}.lab.test${u.pathname}${u.search}`, headers: m.headers.filter(([k]) => k !== "content-length").concat([["x-lemmas-caller", fn.name]]), body: m.body }, ctx);
    ctx.depth--;
    ctx.trace[at] = { fn: fn.name, kind: "call", to: name, method, path: u.pathname + u.search, status: r.status, ms: r.ms };
    return wireResponse(r.status, r.headers, r.body);
  }

  return {
    // Put a tenant's functions up: [{ name, lang, files, db, databases, calls }].
    deploy(name, list) {
      tenant = name;
      fns = new Map(list.map((f) => [f.name, f]));
      // As Lab's boot checks: a tail is another function of the tenant, with no tail of its own.
      tails = new Set(list.filter((f) => f.tail).map((f) => f.tail));
      for (const f of list) if (f.tail && (!fns.has(f.tail) || f.tail === f.name || fns.get(f.tail).tail)) throw new Error(`${f.name}: tail=${f.tail} must name another of the tenant's functions, one with no tail of its own`);
      for (const f of list) for (const c of f.calls ?? []) if (tails.has(c)) throw new Error(`${f.name}: call=${c} names a tail function, which takes no calls`);
      return list.map((f) => ({ name: f.name, line: lineOf(f) }));
    },
    // A request from the browser: { method, url, headers: [[k, v]], body }.
    request({ method = "GET", url, headers = [], body = new Uint8Array() }) {
      const ctx = { log: [], trace: [], dirty: new Set(), depth: 0, runs: [] };
      const u = new URL(url);
      const name = u.hostname.endsWith(".lab.test") ? u.hostname.slice(0, -".lab.test".length) : null;
      const fn = name && fns.get(name);
      let r;
      if (!name) {
        // An address out of the lab, such as where a redirect leads: the
        // course reaches no other site, so it says where it would have gone.
        const esc = (s) => s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
        r = { status: 200, headers: [["content-type", "text/html; charset=utf-8"]], body: enc.encode(`<!doctype html><title>Outside the lab</title><body style="font:15px/1.5 system-ui,sans-serif;margin:2rem;color:#333"><h2 style="margin:0 0 .5rem">Outside the lab</h2><p>This browser only reaches the lesson's functions. On the internet it would now open <a href="${esc(u.href)}">${esc(u.href)}</a>.</p>`), ms: 0 };
      } else if (fn && tails.has(name)) {
        // The gateway reaches no tail: only the tail task does.
        r = { status: 404, headers: [["content-type", "application/json"]], body: enc.encode(JSON.stringify({ error: `${name} is a tail function: it takes its functions' logs, not requests` })), ms: 0 };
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
      deliverEvents(ctx);
      if (ctx.runs.length) deliverTails(ctx);
      const save = {};
      if (ctx.dirty.has(STORE)) save[STORE] = store.dump();
      if (ctx.dirty.has(OBJECTS)) save[OBJECTS] = dumpObjects();
      return { ...r, log: ctx.log, trace: ctx.trace, save };
    },
    // Every database of the tenant: { label: { tables: { name: [record,
    // ...] }, fields: { name: [a field and its rule, ...] }, singletons:
    // [...] }, each part only if it holds something.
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
          if (Object.keys(tables).length) {
            v.tables = tables;
            // Each table's field rules (a link, a lookup, a formula, a type), for the page's grid.
            v.fields = {};
            for (const t of Object.keys(tables)) {
              const f = store.call({ op: "rest", db: key, method: "GET", target: `/v0/_/${encodeURIComponent(t)}/_fields`, body: "", by: "fn:course" });
              v.fields[t] = f.status === 200 ? f.body?.fields ?? f.body ?? [] : [];
            }
          }
          if (Object.keys(colls).length) v.collections = colls;
          if (r.objects?.length) v.singletons = r.objects;
        }
        out[label] = v;
      }
      // The tenant's object storage, if any function has obj= and it holds anything.
      const mine = [...objects.entries()].filter(([k]) => k.startsWith(`${tenant}/`));
      if (mine.length) out["object storage"] = Object.fromEntries(mine.map(([k, o]) => [k.slice(tenant.length + 1), { size: atob(o.body).length, type: o.type ?? null, etag: o.etag, uploaded: o.uploaded }]));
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
      for (const k of [...objects.keys()]) if (k.startsWith(`${tenant}/`)) objects.delete(k);
      save[OBJECTS] = dumpObjects();
      return { gone, save };
    },
  };
}
