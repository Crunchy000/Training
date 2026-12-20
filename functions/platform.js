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
// changed. Databases are SQLite (sql.js); each is saved, after a request
// that changed it, through `save` (the page keeps them in IndexedDB).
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

// Lab's document calls (docs/: its db task's db/src/docs.rs, built for the
// page as docs.wasm): an entry { docs: COLL, find | insert | ... } is made
// into SQL there and run here, on the batch's database, in its transaction,
// as Lab's db task runs it. `made` gets each statement it ran.
export function docsRunner(mod) {
  let db = null, made = null;
  let inst = null;
  const mem = () => new Uint8Array(inst.exports.memory.buffer);
  const put = (bytes) => { const p = inst.exports.alloc(bytes.length); mem().set(bytes, p); return p; };
  const give = (v) => { const b = enc.encode(JSON.stringify(v)); return (BigInt(put(b)) << 32n) | BigInt(b.length); };
  inst = new WebAssembly.Instance(mod, {
    env: {
      exec(p, n) {
        const { sql, params } = JSON.parse(dec.decode(mem().slice(p, p + n)));
        made.push([sql, params]);
        try { return give(runOne(db, sql, params)); } catch (e) { const m = String(e?.message ?? e); return give({ error: m, code: sqliteCode(m) }); }
      },
    },
  });
  return (d, entry, into) => {
    db = d; made = into;
    const b = enc.encode(JSON.stringify(entry));
    const r = inst.exports.run(put(b), b.length);
    const p = Number(r >> 32n), n = Number(r & 0xffffffffn);
    const out = JSON.parse(dec.decode(mem().slice(p, p + n)));
    if (n) inst.exports.free(p, n);
    return out;
  };
}

// Run one batch on a sql.js database: Lab's db task's answer. `docs` runs
// a document call (docsRunner); `made` gets, for each entry, the SQL a
// document call ran.
export function runBatch(db, batch, docs = null, made = []) {
  if (!Array.isArray(batch) || batch.length === 0 || batch.length > LIMITS.batch) return { error: `a batch is 1 to ${LIMITS.batch} statements`, kind: "sql" };
  for (const [i, s] of batch.entries()) {
    if (s && typeof s.docs_sql === "string") continue;
    if (s && typeof s.docs === "string") {
      if (s.sql !== undefined) return { error: `statement ${i + 1}: SQL ("sql") or a document call ("docs"), not both`, kind: "sql", code: "LAB_DOC_QUERY", statement: i + 1 };
      if (!docs) return { error: "document calls are not on this platform", kind: "sql" };
      continue;
    }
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
        try { results.push(runDocSql(db, s.docs_sql, s.params ?? [], runOne, made[made.length - 1])); } catch (e) {
          if (e?.code === "LAB_DOC_SQL") throw Object.assign(new Error(`statement ${at}: ${e.message}`), { lab: { code: e.code, statement: at } });
          throw e;
        }
        continue;
      }
      if (typeof s.docs === "string") {
        const o = docs(db, s, made[made.length - 1]);
        if (o.error !== undefined) throw Object.assign(new Error(`statement ${at}: ${o.error}`), { lab: { code: o.code, statement: at, hint: o.hint } });
        results.push(o);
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
// qjs, docs }: docs.wasm, Lab's document calls); `SQL` is sql.js's module; `lib` the runtime's files ({ "path":
// text } under /lab); `saved` the databases kept from before ({ key:
// bytes }).
export function makePlatform({ programs, SQL, lib, saved = {} }) {
  const docs = programs.docs ? docsRunner(programs.docs) : null;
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
  function databasesOf(fn, objects = false) {
    const out = [];
    if (fn.db) out.push([fn.name, `${tenant}/fn/${fn.name}`]);
    for (const n of fn.databases ?? []) out.push([n, `${tenant}/db/${n}`]);
    // A durable object's method runs with its namespace's database, where
    // each object's state is one document (PROTOTYPE).
    if (fn.__do) out.push([doLabel(fn.__do), `${tenant}/do/${fn.__do}`]);
    if (objects) for (const ns of Object.keys(fn.objects ?? {})) out.push([`${ns} (durable objects)`, `${tenant}/do/${ns}`]);
    return out;
  }
  const doLabel = (ns) => `do-${ns.toLowerCase().replace(/_/g, "-")}`;
  function lineOf(fn) {
    const parts = [fn.name, `tenant=${tenant}`, fn.lang === "python" ? "python" : "jsrt"];
    if (fn.calls?.length) parts.push(`call=${fn.calls.join(",")}`);
    if (fn.objects && Object.keys(fn.objects).length) parts.push(`do=${Object.entries(fn.objects).map(([n, c]) => `${n}:${c}`).join(",")}`);
    if (fn.db && fn.databases?.length) parts.push("db", `db=${fn.databases.join(",")}`);
    else if (fn.db) parts.push("db");
    else if (fn.databases?.length) parts.push(`db=${fn.databases.join(",")}`);
    return parts.join(" ");
  }

  // Run `fn` for `req` ({ method, path, headers, body }): its response
  // ({ status, headers, body }), with what it logged and did added to `ctx`.
  function run(fn, req, ctx, rpc = null) {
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
      ["do", new Device((bytes) => doDevice(fn, bytes, counts, ctx))],
    ]);
    const app = new Map(Object.entries(fn.files).map(([k, v]) => [k, new File(enc.encode(v))]));
    const root = new Map([["app", new Directory(app)], ["lab", libTree()], ["dev", new Directory(new Map([["lab", new Directory(devices)]]))], ["tmp", new Directory(new Map())]]);
    const stdin = enc.encode(JSON.stringify(rpc ? { rpc, objects: Object.keys(fn.objects ?? {}) } : { objects: Object.keys(fn.objects ?? {}), method: req.method, path: req.path, headers: req.headers, body: b64(req.body), url: req.url }));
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
    let req;
    try { req = JSON.parse(dec.decode(parseWire(bytes).body)); } catch (e) { return jsonAnswer({ error: `a request that is not JSON (${e.message})`, kind: "sql" }, 400); }
    const mine = databasesOf(fn);
    const what = (req.batch ?? []).map(describe);
    const refuse = (error) => { ctx.trace.push({ fn: fn.name, kind: "db", db: req.db ?? "(none)", sql: what, error }); return jsonAnswer({ error, kind: "refused" }, 403); };
    if (!mine.length) return refuse("this function has no database (no db on its tenant's line, or no db task)");
    if (++counts.db > LIMITS.dbCalls) return refuse(`too many database calls: this request has made all it may (${LIMITS.dbCalls})`);
    const found = req.db === undefined || req.db === null ? mine[0] : mine.find(([n]) => n === req.db);
    if (!found) return refuse(`${req.db} is not a database this function has (db=NAME on its tenant's line)`);
    const [label, key] = found;
    const made = [];
    const j = runBatch(database(key), req.batch, docs, made);
    if (j.results && j.results.some((r, i) => r.changes > 0 || r.count !== undefined || typeof req.batch[i].docs === "string")) ctx.dirty.add(key);
    ctx.trace.push({ fn: fn.name, kind: "db", db: label, own: key.includes("/fn/"), sql: what, params: req.batch.map((s) => s.params ?? []), made, error: j.error, rows: j.results?.reduce((a, r) => a + r.rows.length, 0), changes: j.results?.reduce((a, r) => a + r.changes, 0), ms: Math.round(performance.now() - t0) });
    return jsonAnswer(j, j.error ? 400 : 200);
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

  // /dev/lab/do: { ns, name, method, args }, a call to the durable object
  // NAME of the namespace NS (do=NS:CLASS on the function's line): its
  // class, in the same function, is run with the object's state, one call
  // at a time for each object. A PROTOTYPE of what Lab is building.
  function doDevice(fn, bytes, counts, ctx) {
    const answer = (v) => enc.encode(JSON.stringify(v));
    let m;
    try { m = JSON.parse(dec.decode(bytes)); } catch (e) { return answer({ error: `not JSON (${e.message})`, code: "LAB_DO" }); }
    const cls = (fn.objects ?? {})[m.ns];
    const label = `${m.ns}.get(${JSON.stringify(m.name)}).${m.method}`;
    const refuse = (error, code = "LAB_DO") => { ctx.trace.push({ fn: fn.name, kind: "do", what: label, error }); return answer({ error, code }); };
    if (!cls) return refuse(`${m.ns} is not a durable object namespace of this function (do=${m.ns}:CLASS on its tenant's line)`);
    if (typeof m.name !== "string" || !m.name || m.name.length > 256) return refuse("an object's name is a string of 1 to 256 characters");
    if (typeof m.method !== "string" || !/^[A-Za-z][A-Za-z0-9_]*$/.test(m.method)) return refuse(`${m.method} is not a method that can be called`);
    if (++counts.calls > LIMITS.calls) return refuse(`too many calls: this request has made all it may (${LIMITS.calls})`);
    const id = `${m.ns}/${m.name}`;
    ctx.active ??= new Set();
    if (ctx.active.has(id)) return refuse(`${label}: the object is running a call already (calls to one object run one at a time, and this one waits on itself)`, "LAB_DO_BUSY");
    if (ctx.depth + 1 >= LIMITS.depth) return refuse(`a chain of more than ${LIMITS.depth} calls`);
    const at = ctx.trace.length;
    ctx.trace.push(null);
    ctx.active.add(id); ctx.depth++;
    const r = run({ ...fn, __do: m.ns }, null, ctx, { ns: m.ns, cls, name: m.name, method: m.method, args: m.args ?? [], db: doLabel(m.ns) });
    ctx.depth--; ctx.active.delete(id);
    let v;
    try { v = JSON.parse(dec.decode(r.body)); } catch { v = { error: `${label} failed (see the log)`, code: "LAB_DO_FAILED" }; }
    ctx.trace[at] = { fn: fn.name, kind: "do", what: label, args: m.args ?? [], result: v.error === undefined ? v.result : undefined, error: v.error, ms: r.ms };
    return answer(v);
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
      for (const k of ctx.dirty) save[k] = dbs.get(k).export();
      return { ...r, log: ctx.log, trace: ctx.trace, save };
    },
    // Every database of the tenant: { label: { table: { columns, rows } } }.
    inspect() {
      const out = {};
      const keys = new Set();
      for (const f of fns.values()) for (const [label, key] of databasesOf(f, true)) keys.add(JSON.stringify([key.includes("/fn/") ? `${label} (its own)` : label, key]));
      for (const s of keys) {
        const [label, key] = JSON.parse(s);
        const d = database(key), tables = {};
        const names = d.exec("SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")[0]?.values.map((r) => r[0]) ?? [];
        for (const t of names) {
          const q = d.exec(`SELECT * FROM "${t.replace(/"/g, '""')}" LIMIT 100`)[0];
          const cols = q?.columns ?? d.exec(`PRAGMA table_info("${t.replace(/"/g, '""')}")`)[0].values.map((r) => r[1]);
          tables[t] = (q?.values ?? []).map((row) => Object.fromEntries(cols.map((c, i) => [c, row[i] instanceof Uint8Array ? `<${row[i].length} bytes>` : row[i]])));
        }
        out[label] = tables;
      }
      return out;
    },
    // Forget the tenant's databases (the keys dropped are returned).
    reset() {
      const gone = [];
      for (const [k, d] of dbs) if (k.startsWith(`${tenant}/`)) { d.close(); dbs.delete(k); gone.push(k); }
      for (const k of Object.keys(saved)) if (k.startsWith(`${tenant}/`)) { delete saved[k]; if (!gone.includes(k)) gone.push(k); }
      return gone;
    },
  };
}
