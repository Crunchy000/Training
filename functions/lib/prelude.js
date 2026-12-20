// The Web APIs and Lab bindings a JavaScript function sees, for the
// functions course's QuickJS: in the shape of Lab's jsrt prelude
// (core/guest/linux/jsrt/src/prelude.js) and of a Cloudflare Worker's:
// Headers, Request, Response, URL, URLSearchParams, TextEncoder,
// TextDecoder, setTimeout, crypto.randomUUID; `call` for the tenant's
// other functions; env.DB and env.DATABASES for its databases, env.DOCS
// for collections of JSON documents in them.
//
// What a binding asks of the platform is written to a device file
// (/dev/lab/db, /dev/lab/call) and the answer read back, at once.
/* global std, os */

// ---- text ----------------------------------------------------------------
class TextEncoder {
  get encoding() { return "utf-8"; }
  encode(s = "") {
    s = String(s);
    const out = [];
    for (let i = 0; i < s.length; i++) {
      let c = s.charCodeAt(i);
      if (c >= 0xd800 && c < 0xdc00 && i + 1 < s.length) { const d = s.charCodeAt(i + 1); if (d >= 0xdc00 && d < 0xe000) { c = 0x10000 + ((c - 0xd800) << 10) + (d - 0xdc00); i++; } }
      if (c < 0x80) out.push(c);
      else if (c < 0x800) out.push(0xc0 | (c >> 6), 0x80 | (c & 63));
      else if (c < 0x10000) out.push(0xe0 | (c >> 12), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
      else out.push(0xf0 | (c >> 18), 0x80 | ((c >> 12) & 63), 0x80 | ((c >> 6) & 63), 0x80 | (c & 63));
    }
    return new Uint8Array(out);
  }
}
class TextDecoder {
  get encoding() { return "utf-8"; }
  decode(b) {
    if (b === undefined) return "";
    const u = b instanceof Uint8Array ? b : ArrayBuffer.isView(b) ? new Uint8Array(b.buffer, b.byteOffset, b.byteLength) : new Uint8Array(b);
    let s = "";
    for (let i = 0; i < u.length;) {
      const c = u[i++];
      let p;
      if (c < 0x80) p = c;
      else if (c >= 0xf0) { p = ((c & 7) << 18) | ((u[i++] & 63) << 12) | ((u[i++] & 63) << 6) | (u[i++] & 63); }
      else if (c >= 0xe0) { p = ((c & 15) << 12) | ((u[i++] & 63) << 6) | (u[i++] & 63); }
      else if (c >= 0xc0) { p = ((c & 31) << 6) | (u[i++] & 63); }
      else p = 0xfffd;
      s += String.fromCodePoint(p);
    }
    return s;
  }
}
const enc = new TextEncoder(), dec = new TextDecoder();
const toBytes = (v) => {
  if (v === null || v === undefined) return new Uint8Array();
  if (typeof v === "string") return enc.encode(v);
  if (v instanceof ArrayBuffer) return new Uint8Array(v);
  if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  if (v instanceof URLSearchParams) return enc.encode(v.toString());
  return enc.encode(String(v));
};
const b64 = (bytes) => { let s = ""; for (let i = 0; i < bytes.length; i++) s += String.fromCharCode(bytes[i]); return btoa(s); };
const unb64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

// ---- URL -----------------------------------------------------------------
class URLSearchParams {
  constructor(init = "") {
    this._list = [];
    if (typeof init === "string") {
      for (const part of init.replace(/^\?/, "").split("&")) {
        if (!part) continue;
        const i = part.indexOf("="), k = i < 0 ? part : part.slice(0, i), v = i < 0 ? "" : part.slice(i + 1);
        const d = (x) => { try { return decodeURIComponent(x.replace(/\+/g, " ")); } catch { return x; } };
        this._list.push([d(k), d(v)]);
      }
    } else if (init && typeof init[Symbol.iterator] === "function") for (const [k, v] of init) this._list.push([String(k), String(v)]);
    else if (init) for (const k of Object.keys(init)) this._list.push([k, String(init[k])]);
  }
  get(k) { const p = this._list.find((x) => x[0] === k); return p ? p[1] : null; }
  getAll(k) { return this._list.filter((x) => x[0] === k).map((x) => x[1]); }
  has(k) { return this._list.some((x) => x[0] === k); }
  set(k, v) { this.delete(k); this._list.push([k, String(v)]); }
  append(k, v) { this._list.push([k, String(v)]); }
  delete(k) { this._list = this._list.filter((x) => x[0] !== k); }
  entries() { return this._list[Symbol.iterator](); }
  keys() { return this._list.map((x) => x[0])[Symbol.iterator](); }
  values() { return this._list.map((x) => x[1])[Symbol.iterator](); }
  forEach(cb, self) { for (const [k, v] of this._list) cb.call(self, v, k, this); }
  [Symbol.iterator]() { return this.entries(); }
  get size() { return this._list.length; }
  toString() { const e = (x) => encodeURIComponent(x).replace(/%20/g, "+"); return this._list.map(([k, v]) => `${e(k)}=${e(v)}`).join("&"); }
}
class URL {
  constructor(input, base) {
    input = String(input);
    let m = /^([a-z][a-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/i.exec(input);
    if (!m) {
      if (base === undefined) throw new TypeError(`Invalid URL: ${input}`);
      const b = new URL(base);
      let path = input, rest = "";
      const q = input.search(/[?#]/);
      if (q >= 0) { path = input.slice(0, q); rest = input.slice(q); }
      if (!path) path = b.pathname;
      else if (!path.startsWith("/")) path = b.pathname.replace(/[^/]*$/, "") + path;
      m = /^([a-z][a-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)(\?[^#]*)?(#.*)?$/i.exec(`${b.protocol}//${b.host}${path}${rest || (path === b.pathname && !input ? b.search : "")}`);
    }
    this.protocol = m[1].toLowerCase() + ":";
    this.host = m[2].toLowerCase();
    const parts = [];
    for (const s of (m[3] || "/").split("/").slice(1)) { if (s === "..") parts.pop(); else if (s !== ".") parts.push(s); }
    this.pathname = "/" + parts.join("/");
    this.searchParams = new URLSearchParams(m[4] || "");
    this._search = m[4] && m[4] !== "?" ? m[4] : "";
    this.hash = m[5] && m[5] !== "#" ? m[5] : "";
  }
  get hostname() { return this.host.replace(/:\d+$/, ""); }
  get port() { const m = /:(\d+)$/.exec(this.host); return m ? m[1] : ""; }
  get origin() { return `${this.protocol}//${this.host}`; }
  get search() { const s = this.searchParams.toString(); return s ? "?" + s : this._search && !this.searchParams.size ? "" : ""; }
  get href() { return `${this.origin}${this.pathname}${this.search}${this.hash}`; }
  toString() { return this.href; }
  toJSON() { return this.href; }
}

// ---- Headers, Request, Response ------------------------------------------
class Headers {
  constructor(init) {
    this._list = [];
    if (init instanceof Headers) init = init._list;
    if (Array.isArray(init)) for (const [k, v] of init) this.append(k, v);
    else if (init) for (const k of Object.keys(init)) this.append(k, init[k]);
  }
  append(k, v) { this._list.push([String(k).toLowerCase(), String(v)]); }
  set(k, v) { this.delete(k); this.append(k, v); }
  get(k) { const all = this._list.filter((x) => x[0] === String(k).toLowerCase()).map((x) => x[1]); return all.length ? all.join(", ") : null; }
  has(k) { return this.get(k) !== null; }
  delete(k) { k = String(k).toLowerCase(); this._list = this._list.filter((x) => x[0] !== k); }
  entries() { return this._list.slice()[Symbol.iterator](); }
  keys() { return this._list.map((x) => x[0])[Symbol.iterator](); }
  values() { return this._list.map((x) => x[1])[Symbol.iterator](); }
  forEach(cb, self) { for (const [k, v] of this._list) cb.call(self, v, k, this); }
  [Symbol.iterator]() { return this.entries(); }
}
class Body {
  _init(body, headers) {
    this.headers = new Headers(headers);
    if (body === null || body === undefined) { this._bytes = null; return; }
    if (typeof body === "string" && !this.headers.has("content-type")) this.headers.set("content-type", "text/plain;charset=UTF-8");
    if (body instanceof URLSearchParams && !this.headers.has("content-type")) this.headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
    this._bytes = toBytes(body);
  }
  get body() { return this._bytes; }
  get bodyUsed() { return !!this._used; }
  _take() { if (this._used) throw new TypeError("the body has already been read"); this._used = true; return this._bytes ?? new Uint8Array(); }
  async arrayBuffer() { return this._take().slice().buffer; }
  async bytes() { return this._take().slice(); }
  async text() { return dec.decode(this._take()); }
  async json() { return JSON.parse(await this.text()); }
  async formData() { return new URLSearchParams(await this.text()); }
}
class Request extends Body {
  constructor(input, init = {}) {
    super();
    const from = input instanceof Request ? input : null;
    this.url = from ? from.url : new URL(String(input)).href;
    this.method = String(init.method ?? from?.method ?? "GET").toUpperCase();
    this._init(init.body !== undefined ? init.body : from ? from._bytes : null, init.headers ?? from?.headers);
    this.cf = undefined;
  }
  clone() { return new Request(this); }
}
class Response extends Body {
  constructor(body = null, init = {}) {
    super();
    this.status = init.status ?? 200;
    this.statusText = init.statusText ?? "";
    this._init(body, init.headers);
    this.url = "";
    this.redirected = false;
  }
  get ok() { return this.status >= 200 && this.status < 300; }
  clone() { return new Response(this._bytes, { status: this.status, headers: this.headers }); }
  static json(value, init = {}) {
    const h = new Headers(init.headers);
    if (!h.has("content-type")) h.set("content-type", "application/json");
    return new Response(JSON.stringify(value), { ...init, headers: h });
  }
  static redirect(url, status = 302) { return new Response(null, { status, headers: { location: String(url) } }); }
}

// ---- timers, crypto --------------------------------------------------------
const setTimeout = (f, ms = 0, ...a) => os.setTimeout(() => f(...a), ms);
const clearTimeout = (t) => os.clearTimeout(t);
const crypto = {
  getRandomValues(a) { for (let i = 0; i < a.length; i++) a[i] = Math.floor(Math.random() * 256); return a; },
  randomUUID() { const b = crypto.getRandomValues(new Uint8Array(16)); b[6] = (b[6] & 15) | 64; b[8] = (b[8] & 63) | 128; const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join(""); return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`; },
};

// ---- the platform's devices -----------------------------------------------
function exchange(dev, bytes) {
  const f = std.open(dev, "w");
  f.write(bytes.buffer, bytes.byteOffset, bytes.length);
  f.close();
  const g = std.open(dev, "r");
  const chunks = [];
  for (;;) { const ab = new ArrayBuffer(65536), n = g.read(ab, 0, ab.byteLength); if (n <= 0) break; chunks.push(new Uint8Array(ab, 0, n)); }
  g.close();
  const out = new Uint8Array(chunks.reduce((a, c) => a + c.length, 0));
  let o = 0;
  for (const c of chunks) { out.set(c, o); o += c.length; }
  return out;
}
function wire(method, target, headers, body) {
  let head = `${method} ${target} HTTP/1.1\r\n`;
  for (const [k, v] of headers) if (k !== "content-length" && k !== "host") head += `${k}: ${v}\r\n`;
  if (body && body.length) head += `content-length: ${body.length}\r\n`;
  const h = enc.encode(head + "\r\n");
  const out = new Uint8Array(h.length + (body ? body.length : 0));
  out.set(h);
  if (body) out.set(body, h.length);
  return out;
}
function down(raw) {
  const s = dec.decode(raw.subarray(0, Math.min(raw.length, 512)));
  if (s.startsWith("LAB-ERR ")) {
    const line = s.slice(8).split("\r\n")[0], i = line.indexOf(" ");
    const e = new TypeError(i < 0 ? line : line.slice(i + 1));
    e.code = i < 0 ? line : line.slice(0, i);
    throw e;
  }
  let end = 0;
  while (end + 3 < raw.length && !(raw[end] === 13 && raw[end + 1] === 10 && raw[end + 2] === 13 && raw[end + 3] === 10)) end++;
  const [line, ...rest] = dec.decode(raw.subarray(0, end)).split("\r\n");
  const headers = rest.map((l) => { const i = l.indexOf(":"); return [l.slice(0, i).trim(), l.slice(i + 1).trim()]; });
  let body = raw.slice(end + 4);
  if (headers.some(([k, v]) => k.toLowerCase() === "transfer-encoding" && /chunked/i.test(v))) {
    const parts = [];
    for (let at = 0; ;) {
      let nl = at;
      while (nl + 1 < body.length && !(body[nl] === 13 && body[nl + 1] === 10)) nl++;
      const n = parseInt(dec.decode(body.subarray(at, nl)), 16);
      if (!(n > 0)) break;
      parts.push(body.subarray(nl + 2, nl + 2 + n));
      at = nl + 2 + n + 2;
    }
    const out = new Uint8Array(parts.reduce((a, p) => a + p.length, 0));
    let o = 0;
    for (const p of parts) { out.set(p, o); o += p.length; }
    body = out;
  }
  return { status: Number(line.split(" ")[1]), headers: headers.filter(([k]) => k.toLowerCase() !== "transfer-encoding"), body };
}

// call(name, input, init): a call to another function of this tenant (one
// its line's call= names). input is a path ("/x?y", the default "/"), a
// URL (its path and query are used) or a Request; init as fetch's. Its
// Response, as the function answered.
const CALL_NAME = /^[a-z0-9-]{1,64}$/;
async function call(name, input = "/", init) {
  if (typeof name !== "string" || !CALL_NAME.test(name)) throw new TypeError(`call: ${String(name)} is not a function's name`);
  const req = new Request(input instanceof Request ? input : new URL(String(input), `http://${name}/`).href, init);
  const u = new URL(req.url);
  const target = `http://${name}${u.pathname}${u.search}`;
  let r;
  try { r = down(exchange("/dev/lab/call", wire(req.method, target, req.headers, req._bytes))); } catch (e) { throw new TypeError(`call: ${e.message}`); }
  const res = new Response(r.body.length ? r.body : null, { status: r.status, headers: r.headers.filter(([k]) => k !== "content-length") });
  res.url = target;
  return res;
}
async function fetch() {
  throw new TypeError("fetch: the course's functions make no outgoing requests: use call() for another function");
}

// ---- DB: the function's SQL databases, in the shape of a D1 binding -------
class DbError extends Error {
  constructor(message, kind, j = {}) {
    super(j.hint ? `${message}. Hint: ${j.hint}` : message);
    this.name = "DbError"; this.kind = kind; this.retryable = kind === "retry";
    this.code = j.code; this.statement = j.statement; this.hint = j.hint;
  }
}
function dbParam(v) {
  if (v === null || v === undefined) return null;
  if (typeof v === "boolean") return v ? 1 : 0;
  if (typeof v === "number") { if (!Number.isFinite(v)) throw new TypeError("db: a parameter is a finite number"); return v; }
  if (typeof v === "bigint") return Number(v);
  if (typeof v === "string") return v;
  if (v instanceof ArrayBuffer || ArrayBuffer.isView(v)) return { blob: b64(toBytes(v)) };
  throw new TypeError(`db: a parameter is null, a number, a string, a boolean or bytes, not ${typeof v}`);
}
const dbValue = (v) => (v !== null && typeof v === "object" && typeof v.blob === "string" ? unb64(v.blob) : v);
function dbCall(stmts, db) {
  const req = { batch: stmts.map((s) => (s.docs ? s.docs : s.exec ? { sql: s.sql, exec: true } : { sql: s.sql, params: s.params })) };
  if (db !== undefined) req.db = db;
  const t0 = Date.now();
  const r = down(exchange("/dev/lab/db", wire("POST", "/", [["content-type", "application/json"]], enc.encode(JSON.stringify(req)))));
  const j = JSON.parse(dec.decode(r.body));
  if (j.results) { const ms = Date.now() - t0; return j.results.map((x) => ({ x, ms })); }
  throw new DbError(`db: ${j.error}`, j.kind, j);
}
function dbResult({ x, ms }) {
  const results = x.rows.map((row) => { const o = {}; x.columns.forEach((c, i) => { o[c] = dbValue(row[i]); }); return o; });
  return { success: true, results, meta: { changes: x.changes, last_row_id: x.last_row_id, changed_db: x.changes > 0, duration: ms, rows_read: x.rows.length, rows_written: x.changes } };
}
class PreparedStatement {
  constructor(sql, params, db) {
    if (typeof sql !== "string" || sql.length === 0) throw new TypeError("db: prepare takes the statement's SQL, a non-empty string");
    this.sql = sql; this.params = params; this.db = db;
  }
  bind(...values) { return new PreparedStatement(this.sql, values.map(dbParam), this.db); }
  async all() { return dbResult(dbCall([this], this.db)[0]); }
  async run() { return this.all(); }
  async first(column) {
    const r = dbCall([this], this.db)[0].x;
    if (r.rows.length === 0) return null;
    if (column !== undefined) {
      const i = r.columns.indexOf(column);
      if (i < 0) throw new DbError(`db: no column ${column}`, "sql");
      return dbValue(r.rows[0][i]);
    }
    return dbResult({ x: { ...r, rows: [r.rows[0]] }, ms: 0 }).results[0];
  }
  async raw(opts = {}) {
    const r = dbCall([this], this.db)[0].x;
    const rows = r.rows.map((row) => row.map(dbValue));
    return opts.columnNames ? [r.columns, ...rows] : rows;
  }
}
const dbs = new Map();
function database(name) {
  if (name !== undefined && (typeof name !== "string" || !/^[a-z0-9-]{1,64}$/.test(name))) throw new TypeError("db: a database's name is 1 to 64 of a-z, 0-9 and -");
  if (dbs.has(name)) return dbs.get(name);
  const d = Object.freeze({
    prepare(sql) { return new PreparedStatement(sql, [], name); },
    async batch(stmts) {
      if (!Array.isArray(stmts) || stmts.length === 0) throw new TypeError("db: batch takes a non-empty array of prepared statements");
      for (const s of stmts) {
        if (!(s instanceof PreparedStatement)) throw new TypeError("db: batch takes prepared statements (DB.prepare)");
        if (s.db !== name) throw new TypeError("db: a batch's statements are all prepared on the database it runs on");
      }
      return dbCall(stmts, name).map(dbResult);
    },
    async exec(sql) {
      if (typeof sql !== "string" || sql.trim().length === 0) throw new TypeError("db: exec takes SQL text, a non-empty string");
      const o = dbCall([{ sql, exec: true }], name)[0];
      return { count: o.x.count, duration: o.ms };
    },
    database,
    collection(c) { return collection(name, c); },
    docsSql(q, ...p) { return docsSql(name, q, ...p); },
    // A table of records in this database, and calls on several at once.
    table(t) { return table(name, t); },
    transaction(calls) { return transaction(name, calls); },
    // Its singletons.
    get singletons() { return singletons(name); },
  });
  dbs.set(name, d);
  return d;
}
const DB = database(undefined);
const DATABASES = new Proxy(Object.freeze(Object.create(null)), { get(_, k) { return typeof k === "string" ? database(k) : undefined; } });

// ---- Collections of JSON documents, in the shape of MongoDB's driver ------
// (Lab's jsrt prelude): env.DOCS.users (the function's first database), or
// env.DATABASES.shop.collection("orders"). A collection is made on its
// first write; each call is one database call, kept by Lab's native
// document store (here: docstore.wasm, the same code).
function docsKeys(k, what) {
  // {age: -1, name: 1} (in its order), "age", or [["age", -1], ...].
  if (typeof k === "string") return [[k, 1]];
  if (Array.isArray(k)) return k.map((p) => (Array.isArray(p) ? p : [p, 1]));
  if (k !== null && typeof k === "object") return Object.entries(k);
  throw new TypeError(`db: ${what} is {field: 1 or -1, ...}`);
}
function docsFilter(f) {
  if (f === undefined || f === null) return {};
  if (typeof f !== "object" || Array.isArray(f)) throw new TypeError("db: a filter is an object: {} for every document, {age: 36}, {age: {$gt: 30}}");
  return f;
}
function docsText(d, what) {
  if (d === null || typeof d !== "object" || Array.isArray(d)) throw new TypeError(`db: ${what} is an object`);
  return JSON.stringify(d);
}
// A row of a find: [_id, the document's JSON text without its _id].
const docOf = (row) => Object.assign({ _id: row[0] }, JSON.parse(row[1]));
class Cursor {
  constructor(c, filter, o) { this.c = c; this.filter = docsFilter(filter); this.o = { ...o }; }
  sort(k) { this.o.sort = k; return this; }
  skip(n) { this.o.skip = n; return this; }
  limit(n) { this.o.limit = n; return this; }
  async toArray() {
    const e = { docs: this.c.name, find: this.filter };
    if (this.o.sort !== undefined) e.sort = docsKeys(this.o.sort, "sort");
    if (this.o.skip) e.skip = this.o.skip;
    if (this.o.limit) e.limit = this.o.limit;
    return this.c.call(e).rows.map(docOf);
  }
  async *[Symbol.asyncIterator]() { for (const d of await this.toArray()) yield d; }
}
class Collection {
  constructor(db, name) {
    if (typeof name !== "string" || !/^[A-Za-z_][A-Za-z0-9_]{0,63}$/.test(name)) throw new TypeError("db: a collection's name is a letter or _, then letters, digits and _ (at most 64)");
    this.db = db;
    this.name = name;
  }
  call(e) { return dbCall([{ docs: e }], this.db)[0].x; }
  async insertOne(doc) {
    const x = this.call({ docs: this.name, insert: `[${docsText(doc, "a document")}]` });
    return { acknowledged: true, insertedId: x.rows[0][0] };
  }
  async insertMany(docs) {
    if (!Array.isArray(docs) || docs.length === 0) throw new TypeError("db: insertMany takes a non-empty array of documents");
    const x = this.call({ docs: this.name, insert: `[${docs.map((d) => docsText(d, "a document")).join(",")}]` });
    return { acknowledged: true, insertedCount: x.rows.length, insertedIds: Object.fromEntries(x.rows.map((r, i) => [i, r[0]])) };
  }
  find(filter, options = {}) { return new Cursor(this, filter, options); }
  async findOne(filter, options = {}) {
    const r = await new Cursor(this, filter, { ...options, limit: 1 }).toArray();
    return r.length ? r[0] : null;
  }
  async countDocuments(filter) { return this.call({ docs: this.name, count: docsFilter(filter) }).rows[0][0]; }
  async update(filter, update, options, many) {
    if (update === null || typeof update !== "object" || Array.isArray(update)) throw new TypeError("db: an update is an object of operators: {$set: {...}}");
    return updated(this.call({ docs: this.name, update: docsFilter(filter), with: update, many, upsert: !!(options && options.upsert) }));
  }
  updateOne(filter, update, options) { return this.update(filter, update, options, false); }
  updateMany(filter, update, options) { return this.update(filter, update, options, true); }
  async replaceOne(filter, doc, options) {
    return updated(this.call({ docs: this.name, replace: docsFilter(filter), with: docsText(doc, "a document"), upsert: !!(options && options.upsert) }));
  }
  async deleteOne(filter) { return { acknowledged: true, deletedCount: this.call({ docs: this.name, delete: docsFilter(filter), many: false }).rows[0][0] }; }
  async deleteMany(filter) { return { acknowledged: true, deletedCount: this.call({ docs: this.name, delete: docsFilter(filter), many: true }).rows[0][0] }; }
  // The index's name, as MongoDB makes it (age_1).
  async createIndex(keys, options = {}) { return this.call({ docs: this.name, index: docsKeys(keys, "an index"), unique: !!options.unique }).rows[0][0]; }
  async dropIndex(name) { return this.call({ docs: this.name, drop_index: name }).rows[0][0] === 1; }
  async drop() { return this.call({ docs: this.name, drop: true }).rows[0][0] === 1; }
}
function updated(x) {
  const [matched, modified, id] = x.rows[0];
  return { acknowledged: true, matchedCount: matched, modifiedCount: modified, upsertedCount: id === null ? 0 : 1, upsertedId: id };
}
const colls = new Map();
function collection(db, name) {
  const k = `${db === undefined ? "" : db}/${name}`;
  if (!colls.has(k)) colls.set(k, new Collection(db, name));
  return colls.get(k);
}
// SQL over a database's collections (a PROTOTYPE, in the course only: its
// name may change): env.DOCS.sql("SELECT title FROM books WHERE year > ?",
// 2000), a read-only SELECT on one collection, its columns field paths.
// An array of row objects; for SELECT *, the documents.
async function docsSql(db, sql, ...params) {
  if (typeof sql !== "string" || !sql.trim()) throw new TypeError("db: sql takes a SELECT, a non-empty string");
  const x = dbCall([{ docs: { docs_sql: sql, params: params.map(dbParam) } }], db)[0].x;
  return x.rows.map((row) => {
    if (x.columns.length === 1 && x.columns[0] === "*") return row[0];
    const o = {};
    x.columns.forEach((c, i) => { o[c] = dbValue(row[i]); });
    return o;
  });
}
const DOCS = new Proxy(Object.freeze(Object.create(null)), { get(_, k) { return k === "sql" ? (q, ...p) => docsSql(undefined, q, ...p) : typeof k === "string" ? collection(undefined, k) : undefined; } });

// console.log of objects as a Worker's console shows them.
const show = (v) => (typeof v === "string" ? v : v instanceof Error ? `${v.name}: ${v.message}` : (() => { try { return JSON.stringify(v, (k, x) => (typeof x === "bigint" ? `${x}n` : x instanceof Uint8Array ? `Uint8Array(${x.length})` : x)) ?? String(v); } catch { return String(v); } })());
const line = (args) => args.map(show).join(" ") + "\n";
const console = {
  log: (...a) => std.out.puts(line(a)), info: (...a) => std.out.puts(line(a)), debug: (...a) => std.out.puts(line(a)),
  warn: (...a) => std.err.puts(line(a)), error: (...a) => std.err.puts(line(a)),
};

// From Lab PR 402's jsrt prelude, its transport the page's.
// ---- Tables of records (DOCSTORE.md, "The API"), in the shape of
// Airtable's API and its JS client: env.TABLES.Tasks (the function's
// first database), or env.DATABASES.shop.table("Tasks"). Each call is
// one REST request on the db link (/v0/BASE/TABLE...), run on the native
// store and answered once it is stored. A record is {id, createdTime,
// fields}; a field set to null is emptied.
//
//   const tasks = env.TABLES.Tasks;
//   const r = await tasks.create({ Name: "ship", Points: 3 });
//   await tasks.update(r.id, { Points: 5 });
//   await tasks.find(r.id);
//   await tasks.select({ filter: { Points: { ">": 2 } }, sort: [{ field: "Points", direction: "desc" }] }).all();
//   await tasks.upsert([{ fields: { Name: "ship", Points: 8 } }], { fieldsToMergeOn: ["Name"] });
//   await tasks.destroy(r.id);
//   await env.DB.transaction([{ table: "Tasks", create: [...] }, { table: "Log", create: [...] }]);  // all or nothing
// (Here the db link is /dev/lab/db, answered at once.)
async function rest(method, path, body) {
  const b = body === undefined ? new Uint8Array(0) : enc.encode(JSON.stringify(body));
  const w = wire(method, path, [["content-type", "application/json"]], b);
  for (let tries = 0; ; tries++) {
    const r = down(exchange("/dev/lab/db", w));
    let j;
    try { j = JSON.parse(dec.decode(r.body)); } catch (_) { throw new DbError(`db: an answer that is not JSON (${r.status})`, "unknown"); }
    if (r.status === 200) return j;
    if (j.kind === "retry" && tries < 2) continue;
    throw new DbError(`db: ${j.error}`, j.kind, j);
  }
}
const basePath = (db) => `/v0/${db === undefined ? "_" : encodeURIComponent(db)}`;
const isFields = (f) => f !== null && typeof f === "object" && !Array.isArray(f);
// A select's pages: firstPage(), eachPage(fn) (fn(records) may return
// false to stop), all(); or for await (const r of query).
class Query {
  constructor(t, opts) { this.t = t; this.opts = { ...opts }; }
  async page(offset) {
    const o = { ...this.opts };
    if (offset !== undefined) o.offset = offset;
    return rest("POST", `${this.t.path}/listRecords`, o);
  }
  async firstPage() { return (await this.page()).records; }
  async eachPage(fn) {
    let off;
    do {
      const p = await this.page(off);
      if ((await fn(p.records)) === false) return;
      off = p.offset;
    } while (off !== undefined);
  }
  async all() {
    const out = [];
    await this.eachPage((rs) => { out.push(...rs); });
    return out;
  }
  async *[Symbol.asyncIterator]() {
    let off;
    do {
      const p = await this.page(off);
      for (const r of p.records) yield r;
      off = p.offset;
    } while (off !== undefined);
  }
}
class Table {
  constructor(db, name) {
    if (typeof name !== "string" || name.length === 0 || name.length > 64 || name.includes("\0")) throw new TypeError("db: a table's name is 1 to 64 bytes");
    this.db = db;
    this.name = name;
    this.path = `${basePath(db)}/${encodeURIComponent(name)}`;
  }
  // create(fields) -> the record; create([fields or {fields}, ...]) -> records (10 at most)
  async create(x) {
    if (Array.isArray(x)) return (await rest("POST", this.path, { records: x.map((r) => (isFields(r) && isFields(r.fields) ? { fields: r.fields } : { fields: r })) })).records;
    if (!isFields(x)) throw new TypeError("db: create takes a record's fields, or a list of them");
    return rest("POST", this.path, { fields: x });
  }
  async find(id) { return rest("GET", `${this.path}/${encodeURIComponent(id)}`); }
  // update(id, fields) -> the record; update([{id, fields}, ...]) -> records
  async update(a, b) { return this.change("PATCH", a, b); }
  async replace(a, b) { return this.change("PUT", a, b); }
  async change(m, a, b) {
    if (Array.isArray(a)) return (await rest(m, this.path, { records: a })).records;
    if (typeof a !== "string" || !isFields(b)) throw new TypeError("db: update takes (id, fields) or [{id, fields}, ...]");
    return rest(m, `${this.path}/${encodeURIComponent(a)}`, { fields: b });
  }
  // upsert([{fields}, ...], {fieldsToMergeOn}) -> {records, createdRecords, updatedRecords}
  async upsert(records, { fieldsToMergeOn, replace = false } = {}) {
    if (!Array.isArray(records) || !Array.isArray(fieldsToMergeOn)) throw new TypeError("db: upsert takes [{fields}, ...] and {fieldsToMergeOn: [...]}");
    return rest(replace ? "PUT" : "PATCH", this.path, { records, performUpsert: { fieldsToMergeOn } });
  }
  // destroy(id) -> {id, deleted}; destroy([ids]) -> [{id, deleted}, ...]
  async destroy(x) {
    if (Array.isArray(x)) return (await rest("DELETE", `${this.path}?${x.map((i) => `records[]=${encodeURIComponent(i)}`).join("&")}`)).records;
    return rest("DELETE", `${this.path}/${encodeURIComponent(x)}`);
  }
  select(opts = {}) { return new Query(this, opts); }
}
const tbls = new Map();
function table(db, name) {
  const k = `${db === undefined ? "" : db}/${name}`;
  if (!tbls.has(k)) tbls.set(k, new Table(db, name));
  return tbls.get(k);
}
// Several tables' calls in one transaction, all or nothing: each call is
// {table, create | update | upsert | delete | find | select, ...}
// (DOCSTORE.md); their answers, in order.
async function transaction(db, calls) {
  if (!Array.isArray(calls) || calls.length === 0) throw new TypeError("db: transaction takes a non-empty list of calls");
  return (await rest("POST", `${basePath(db)}/batch`, { calls })).results;
}
const TABLES = new Proxy(Object.freeze(Object.create(null)), {
  get(_, k) { return typeof k === "string" ? table(undefined, k) : undefined; },
});

// ---- Singletons (like Cloudflare's Durable Objects; DOCSTORE.md): one
// piece of state per kind and name, in the function's database, whose
// calls run one at a time, in order, wherever they come from. Answered
// once stored, or with { answer: "memory" } as soon as they have run (a
// crash can lose those). env.SINGLETONS, or env.DATABASES.shop.singletons.
//
//   await env.SINGLETONS.counter("hits").add();          // -> 1, 2, 3, ...
//   await env.SINGLETONS.sequence("orders").next();      // never the same number twice
//   await env.SINGLETONS.limiter(ip, { capacity: 10, perSecond: 1 }).take();  // -> { allowed, remaining }
//   const lock = env.SINGLETONS.lock("nightly");
//   if ((await lock.acquire({ holder: id, leaseMs: 60000 })).ok) { ...; await lock.release(id); }
//   await env.SINGLETONS.room("lobby").merge({ [user]: "here" });
//   await env.SINGLETONS.get("game", "g1").apply({ $inc: { score: 3 } }, { when: { over: { $ne: true } } });
class Singleton {
  constructor(db, kind, name, defaults = {}) {
    for (const [w, v] of [["kind", kind], ["name", name]]) {
      if (typeof v !== "string" || v.length === 0 || v.length > 255 || v.includes("\0")) throw new TypeError(`db: a singleton's ${w} is 1 to 255 bytes`);
    }
    this.kind = kind;
    this.name = name;
    this.path = `/singleton/${db === undefined ? "_" : encodeURIComponent(db)}/${encodeURIComponent(kind)}/${encodeURIComponent(name)}`;
    this.defaults = defaults;
  }
  call(op, args = {}, { answer } = {}) {
    return rest("POST", this.path, answer === undefined ? { op, ...args } : { op, ...args, answer });
  }
  // { state, alarm }, in turn with the other calls.
  async get() { return rest("GET", this.path); }
  add(n = 1, o) { return this.call("add", { n }, o); }
  next(o) { return this.call("next", {}, o); }
  take(cost = 1, o) { return this.call("take", { ...this.defaults, cost }, o); }
  acquire({ holder, leaseMs }, o) { return this.call("acquire", { holder, leaseMs }, o); }
  release(holder, o) { return this.call("release", { holder }, o); }
  merge(patch, o) { return this.call("merge", { patch }, o); }
  // Update operators ($set, $inc, $push, ...) on the state, if it matches when.
  apply(update, { when, answer } = {}) { return this.call("apply", { update, when }, { answer }); }
  setAlarm(at, o) { return this.call("setAlarm", { at: at instanceof Date ? at.getTime() : at }, o); }
}
function singletons(db) {
  return Object.freeze({
    get: (kind, name) => new Singleton(db, kind, name),
    counter: (name) => new Singleton(db, "counter", name),
    sequence: (name) => new Singleton(db, "sequence", name),
    limiter: (name, { capacity, perSecond }) => new Singleton(db, "limiter", name, { capacity, perSecond }),
    lock: (name) => new Singleton(db, "lock", name),
    room: (name) => new Singleton(db, "room", name),
  });
}
const SINGLETONS = singletons(undefined);
export function makeEnv() {
  return Object.freeze(Object.assign(Object.create(null), { DB, DATABASES, DOCS, TABLES, SINGLETONS }));
}

Object.assign(globalThis, { TextEncoder, TextDecoder, URL, URLSearchParams, Headers, Request, Response, setTimeout, clearTimeout, crypto, console, call, fetch, DB, DATABASES, DOCS, DbError });
export const env = makeEnv();
export { b64, unb64, dec };
