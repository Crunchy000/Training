// A simulated Lab functions platform, in the page: functions written in
// Python or JavaScript answer HTTP requests, call each other, and keep
// state in SQL databases, with the APIs Lab's runtimes give them
// (Lab's core/CAPABI.md: "Calls between functions", "Databases").
//
// Each request runs its function from scratch, as a fresh clone of a
// template does on Lab: python.wasm (CPython 3.12) or qjs.wasm (QuickJS)
// on an in-memory file system holding the function's files at /app and
// the runtime at /lab. What the function asks of the platform it writes
// to a device file and reads the answer back from it, synchronously:
//
//   /dev/lab/db       a batch of SQL statements (lab_db / env.DB)
//   /dev/lab/call     an HTTP request for another function (call())
//   /dev/lab/respond  the function's response
//
// The answers are the wire answers Lab's db task and egress task give, so
// the runtime libraries (lib/) are Lab's own, with only their transport
// changed. Tables of records, singletons and documents are kept as on
// Lab, in Lab's own
// native document store (docstore/, built as docstore.wasm) on an
// in-memory bucket; SQL statements go to SQLite (sql.js), as on Lab, and
// the two never meet in one batch. What a request changed is saved
// through `save` (the page keeps it in IndexedDB).
//
// It runs in a worker (worker.js) in the page, and in Node for the tests.
import { runDocSql } from "./docsql.js";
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

// SQL that a function may not run: Lab's db task holds the transaction
// itself (a batch is one), and keeps the database's settings.
function refusedSql(sql) {
  const s = sql.replace(/^(\s|--[^\n]*\n|\/\*[\s\S]*?\*\/)*/, "");
  if (/^(BEGIN|COMMIT|END|ROLLBACK|SAVEPOINT|RELEASE)\b/i.test(s)) return "transactions are the platform's: a batch is one transaction (batch([...]))";
  if (/^(ATTACH|DETACH)\b/i.test(s)) return "ATTACH and DETACH are refused: each database is its own";
  if (/^PRAGMA\s+[\w.]+\s*(=|\()/i.test(s) && !/^PRAGMA\s+(table_info|table_xinfo|index_list|index_info|foreign_key_list)\b/i.test(s)) return "a PRAGMA that sets something is refused";
  if (/^VACUUM\b/i.test(s)) return "VACUUM is the platform's";
  return null;
}
const param = (v) => (v !== null && typeof v === "object" && typeof v.blob === "string" ? unb64(v.blob) : v);
const value = (v) => (v instanceof Uint8Array ? { blob: b64(v) } : v);

// One statement with its parameters on a sql.js database: Lab's Out
// ({ columns, rows, changes, last_row_id }), or why it failed.
function runOne(db, sql, params) {
  const one = (q) => db.exec(q)[0].values[0][0];
  const before = one("SELECT total_changes()");
  const it = db.iterateStatements(sql);
  const first = it.next();
  if (first.done) throw new Error("no statement in the SQL");
  const st = first.value;
  try {
    if (it.getRemainingSQL().replace(/(\s|;|--[^\n]*(\n|$)|\/\*[\s\S]*?\*\/)+/g, "")) throw new Error("prepare takes one statement (exec runs several)");
    const ps = (params ?? []).map(param);
    if (ps.length) st.bind(ps);
    const rows = [];
    while (st.step()) rows.push(st.get().map(value));
    return { columns: st.getColumnNames(), rows, changes: one("SELECT total_changes()") - before, last_row_id: one("SELECT last_insert_rowid()") };
  } finally { st.free(); }
}

// Lab's code for an error sql.js gives only as a message (db/src/fail.rs).
function sqliteCode(msg) {
  if (/UNIQUE constraint failed: [^,]*\._id$/.test(msg)) return "SQLITE_CONSTRAINT_PRIMARYKEY";
  if (/UNIQUE constraint failed/.test(msg)) return "SQLITE_CONSTRAINT_UNIQUE";
  if (/CHECK constraint failed/.test(msg)) return "SQLITE_CONSTRAINT_CHECK";
  if (/NOT NULL constraint failed/.test(msg)) return "SQLITE_CONSTRAINT_NOTNULL";
  if (/FOREIGN KEY constraint failed/.test(msg)) return "SQLITE_CONSTRAINT_FOREIGNKEY";
  return "SQLITE_ERROR";
}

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

// The refusal Lab's db task gives a batch that mixes the two
// (core/guest/linux/db/src/native.rs).
const MIXED = "SQL and document calls in one batch: send them as two batches (documents are kept apart from the SQL tables)";

// A batch of document calls on the store: the db task's answer. `db`
// names the database in the store.
export function runStoreBatch(store, db, batch) {
  const r = store.call({ op: "batch", db, entries: batch });
  if (r.error !== undefined) return { error: r.at ? `statement ${r.at}: ${r.error}` : r.error, kind: "sql", code: r.code, ...(r.at ? { statement: r.at } : {}) };
  return { results: r.results.map((o) => ({ ...o, last_row_id: 0 })) };
}

// Run one batch: Lab's db task's answer. SQL runs on `db` (a sql.js
// database, or a function that opens it); a batch of document calls, or
// goes to `store` (batch => answer: on the
// document store, runStoreBatch), and a batch of both is refused, as on
// Lab. `made` gets, for each SQL-over-documents entry, the SQL it ran.
export function runBatch(db, batch, store = null, made = []) {
  if (!Array.isArray(batch) || batch.length === 0 || batch.length > LIMITS.batch) return { error: `a batch is 1 to ${LIMITS.batch} statements`, kind: "sql" };
  // Documents are the store's; SQL is SQLite's.
  const kindOf = (s) => (s && typeof s.docs === "string" ? (s.sql !== undefined ? "both" : "docs") : s && typeof s.docs_sql === "string" ? "docs_sql" : "sql");
  const kinds = batch.map(kindOf);
  const both = kinds.indexOf("both");
  if (both >= 0) return { error: `statement ${both + 1}: SQL ("sql") or a document call ("docs"), not both`, kind: "sql", code: "LAB_DOC_QUERY", statement: both + 1 };
  if (kinds.includes("docs")) {
    if (new Set(kinds).size > 1) return { error: MIXED, kind: "sql", code: "LAB_MIXED" };
    if (!store) return { error: "document calls are not on this platform", kind: "sql" };
    return store(batch);
  }
  if (typeof db === "function") db = db();
  for (const [i, s] of batch.entries()) {
    if (s && typeof s.docs_sql === "string") continue;
    const why = typeof s.sql === "string" && s.sql.trim() ? refusedSql(s.sql) : "a statement is non-empty SQL text";
    if (why) return { error: why, kind: "sql" };
  }
  const one = (q) => db.exec(q)[0].values[0][0];
  const results = [];
  db.run("BEGIN IMMEDIATE");
  let at = 0;
  try {
    for (const s of batch) {
      at++;
      made.push([]);
      if (typeof s.docs_sql === "string") {
        try {
          const o = runDocSql(db, s.docs_sql, s.params ?? [], !!s.scan, runOne, made[made.length - 1]);
          // On the wire as one row: { columns, rows, plan }.
          results.push({ columns: ["answer"], rows: [[o]], changes: 0, last_row_id: 0 });
        } catch (e) {
          if (e?.code === "invalid" || e?.code === "scan") throw Object.assign(new Error(e.message), { lab: { code: e.code, statement: at } });
          throw e;
        }
        continue;
      }
      if (s.exec) {
        const before = one("SELECT total_changes()");
        let count = 0;
        for (const st of db.iterateStatements(s.sql)) {
          const why = refusedSql(st.getSQL());
          if (why) { st.free(); throw new Error(why); }
          while (st.step());
          count++;
        }
        results.push({ columns: [], rows: [], changes: one("SELECT total_changes()") - before, last_row_id: one("SELECT last_insert_rowid()"), count });
        continue;
      }
      results.push(runOne(db, s.sql, s.params));
    }
    db.run("COMMIT");
    return { results };
  } catch (e) {
    try { db.run("ROLLBACK"); } catch {}
    const lab = e?.lab ? Object.fromEntries(Object.entries(e.lab).filter(([, v]) => v !== undefined)) : {};
    return { error: String(e?.message ?? e), kind: "sql", ...lab };
  }
}

// A batch entry as the log shows it: its SQL, or a document call as
// COLL.VERB FILTER (users.find {"age":{"$gt":30}}).
const VERBS = ["insert", "find", "count", "update", "replace", "delete", "index", "drop_index", "drop"];
function describe(s) {
  if (s && typeof s.docs_sql === "string") return `sql over documents: ${s.docs_sql}`;
  if (!s || typeof s.docs !== "string") return typeof s?.sql === "string" ? s.sql : String(s?.sql);
  const verb = VERBS.find((v) => s[v] !== undefined) ?? "?";
  const arg = (v) => (typeof v === "string" ? v : JSON.stringify(v));
  const rest = verb === "drop" ? "" : ` ${arg(s[verb])}${s.with !== undefined ? ` with ${arg(s.with)}` : ""}`;
  return `${s.docs}.${verb}${rest}`;
}

// The platform: `programs` are compiled WebAssembly.Modules ({ python,
// qjs, docstore }: docstore.wasm, Lab's native document store); `SQL` is
// sql.js's module; `lib` the runtime's files ({ "path": text } under
// /lab); `saved` what was kept from before ({ key: bytes }: each SQL
// database's, and the document store's under STORE).
export const STORE = "docstore";
export function makePlatform({ programs, SQL, lib, saved = {} }) {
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
  const dbs = new Map();
  let tenant = "default", fns = new Map();

  function database(key) {
    let d = dbs.get(key);
    if (!d) { d = new SQL.Database(saved[key] ?? undefined); dbs.set(key, d); }
    return d;
  }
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
    const w = new WASI(argv, ["HOME=/tmp", "PYTHONDONTWRITEBYTECODE=1", `LAB_FUNCTION=${fn.name}`], [new OpenFile(new File(stdin)), new ConsoleStdout(out), new ConsoleStdout(err), new PreopenDirectory("/", root)], { debug: false });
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

  // /dev/lab/db: { batch: [{ sql, params } | { sql, exec: true } | { docs, ... }], db? }.
  function dbDevice(fn, bytes, counts, ctx) {
    const t0 = performance.now();
    let m, req;
    try { m = parseWire(bytes); } catch (e) { return jsonAnswer({ error: e.message, kind: "sql" }, 400); }
    const mine = databasesOf(fn);
    const [method, target = ""] = m.line.split(" ");
    if (target.startsWith("/v0/") || target.startsWith("/singleton/")) return restCall(fn, mine, method, target, m.body, counts, ctx, t0);
    try { req = JSON.parse(dec.decode(m.body)); } catch (e) { return jsonAnswer({ error: `a request that is not JSON (${e.message})`, kind: "sql" }, 400); }
    const what = (req.batch ?? []).map(describe);
    const refuse = (error) => { ctx.trace.push({ fn: fn.name, kind: "db", db: req.db ?? "(none)", sql: what, error }); return jsonAnswer({ error, kind: "refused" }, 403); };
    if (!mine.length) return refuse("this function has no database (no db on its tenant's line, or no db task)");
    if (++counts.db > LIMITS.dbCalls) return refuse(`too many database calls: this request has made all it may (${LIMITS.dbCalls})`);
    const found = req.db === undefined || req.db === null ? mine[0] : mine.find(([n]) => n === req.db);
    if (!found) return refuse(`${req.db} is not a database this function has (db=NAME on its tenant's line)`);
    const [label, key] = found;
    const made = [];
    let stored = false;
    const j = runBatch(() => database(key), req.batch, store && ((b) => { stored = true; return runStoreBatch(store, key, b); }), made);
    if (j.results) {
      if (stored) ctx.dirty.add(STORE);
      else if (j.results.some((r) => r.changes > 0 || r.count !== undefined)) ctx.dirty.add(key);
    }
    ctx.trace.push({ fn: fn.name, kind: "db", db: label, own: key.includes("/fn/"), sql: what, params: req.batch.map((s) => s.params ?? []), made, error: j.error, rows: j.results?.reduce((a, r) => a + r.rows.length, 0), changes: j.results?.reduce((a, r) => a + r.changes, 0), ms: Math.round(performance.now() - t0) });
    return jsonAnswer(j, j.error ? 400 : 200);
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
      if (!fn) {
        const known = [...fns.keys()].map((n) => `http://${n}.lab.test/`);
        r = { status: 404, headers: [["content-type", "application/json"]], body: enc.encode(JSON.stringify({ error: `no function at ${u.host}`, functions: known })), ms: 0 };
      } else {
        const hs = headers.map(([k, v]) => [k.toLowerCase(), v]).filter(([k]) => k !== "host");
        r = run(fn, { method: method.toUpperCase(), path: u.pathname + u.search, url: u.href, headers: [["host", u.host], ...hs, ...(body.length ? [["content-length", String(body.length)]] : [])], body }, ctx);
      }
      const save = {};
      for (const k of ctx.dirty) save[k] = k === STORE ? store.dump() : dbs.get(k).export();
      return { ...r, log: ctx.log, trace: ctx.trace, save };
    },
    // Every database of the tenant: { label: { tables: { name: [record,
    // ...] }, singletons: [...], collections: { name: [document, ...] }, "SQL tables": { table:
    // [row, ...] } } }, each part only if it holds something.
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
          for (const [c, rows] of Object.entries(r.collections ?? {})) {
            const docs = rows.map(([id, doc]) => ({ _id: id, ...JSON.parse(doc) }));
            const isRec = (d) => typeof d._id === "string" && /^rec[0-9A-Za-z]{14}$/.test(d._id) && typeof d.c === "number" && d.f && typeof d.f === "object";
            if (docs.every(isRec)) tables[c] = docs.map((d) => ({ id: d._id, createdTime: new Date(d.c).toISOString(), fields: d.f }));
            else colls[c] = docs;
          }
          if (Object.keys(tables).length) v.tables = tables;
          if (Object.keys(colls).length) v.collections = colls;
          if (r.objects?.length) v.singletons = r.objects;
        }
        if (dbs.has(key) || saved[key]) {
          const d = database(key), tables = {};
          const names = d.exec("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")[0]?.values.map((r) => r[0]) ?? [];
          for (const t of names) {
            const q = d.exec(`SELECT * FROM "${t.replace(/"/g, '""')}" LIMIT 100`)[0];
            const cols = q?.columns ?? d.exec(`PRAGMA table_info("${t.replace(/"/g, '""')}")`)[0].values.map((r) => r[1]);
            tables[t] = (q?.values ?? []).map((row) => Object.fromEntries(cols.map((c, i) => [c, row[i] instanceof Uint8Array ? `<${row[i].length} bytes>` : row[i]])));
          }
          if (names.length) v["SQL tables"] = tables;
        }
        out[label] = v;
      }
      return out;
    },
    // Forget the tenant's databases: { gone: keys to delete, save: { key: bytes } to keep }.
    reset() {
      const gone = [], save = {};
      for (const [k, d] of dbs) if (k.startsWith(`${tenant}/`)) { d.close(); dbs.delete(k); gone.push(k); }
      for (const k of Object.keys(saved)) if (k.startsWith(`${tenant}/`)) { delete saved[k]; if (!gone.includes(k)) gone.push(k); }
      if (store) {
        for (const d of store.call({ op: "databases" }).databases ?? []) if (d.startsWith(`${tenant}/`)) store.call({ op: "drop", db: d });
        save[STORE] = store.dump();
      }
      return { gone, save };
    },
  };
}
