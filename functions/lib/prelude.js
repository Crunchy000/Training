// The Web APIs and Lab bindings a JavaScript function sees, for the
// functions course's QuickJS: in the shape of Lab's jsrt prelude
// (core/guest/linux/jsrt/src/prelude.js) and of a Cloudflare Worker's:
// Headers, Request, Response, URL, URLSearchParams, TextEncoder,
// TextDecoder, setTimeout, crypto.randomUUID and crypto.subtle.digest;
// `call` for the tenant's other functions, `fetch` for outgoing requests;
// env.TABLES, env.SINGLETONS, env.AUTOMATIONS, env.DB and env.DATABASES
// for its databases' tables of records, rollups, attachments, singletons
// and automations, env.OBJECTS for its object storage.
//
// What a binding asks of the platform is written to a device file
// (/dev/lab/db, /dev/lab/call, /dev/lab/fetch, /dev/lab/obj) and the
// answer read back, at once.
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
// SHA-256, for crypto.subtle.digest (Lab's jsrt has all of Web Crypto, on
// RustCrypto; the course has the digest, which Hono's basicAuth uses).
function sha256(m) {
  const K = new Uint32Array([0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2]);
  const H = new Uint32Array([0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19]);
  const n = ((m.length + 9 + 63) >> 6) << 6, b = new Uint8Array(n);
  b.set(m); b[m.length] = 0x80;
  const bits = m.length * 8;
  for (let i = 0; i < 8; i++) b[n - 1 - i] = Math.floor(bits / 2 ** (8 * i)) & 255;
  const w = new Uint32Array(64), r = (x, k) => (x >>> k) | (x << (32 - k));
  for (let o = 0; o < n; o += 64) {
    for (let i = 0; i < 16; i++) w[i] = (b[o + 4 * i] << 24) | (b[o + 4 * i + 1] << 16) | (b[o + 4 * i + 2] << 8) | b[o + 4 * i + 3];
    for (let i = 16; i < 64; i++) w[i] = (r(w[i - 15], 7) ^ r(w[i - 15], 18) ^ (w[i - 15] >>> 3)) + w[i - 16] + (r(w[i - 2], 17) ^ r(w[i - 2], 19) ^ (w[i - 2] >>> 10)) + w[i - 7];
    let [a, bb, c, d, e, f, g, h] = H;
    for (let i = 0; i < 64; i++) {
      const t1 = (h + (r(e, 6) ^ r(e, 11) ^ r(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i]) >>> 0;
      const t2 = ((r(a, 2) ^ r(a, 13) ^ r(a, 22)) + ((a & bb) ^ (a & c) ^ (bb & c))) >>> 0;
      h = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = bb; bb = a; a = (t1 + t2) >>> 0;
    }
    H[0] += a; H[1] += bb; H[2] += c; H[3] += d; H[4] += e; H[5] += f; H[6] += g; H[7] += h;
  }
  const out = new Uint8Array(32);
  for (let i = 0; i < 8; i++) { out[4 * i] = H[i] >>> 24; out[4 * i + 1] = (H[i] >>> 16) & 255; out[4 * i + 2] = (H[i] >>> 8) & 255; out[4 * i + 3] = H[i] & 255; }
  return out;
}
const crypto = {
  getRandomValues(a) { for (let i = 0; i < a.length; i++) a[i] = Math.floor(Math.random() * 256); return a; },
  randomUUID() { const b = crypto.getRandomValues(new Uint8Array(16)); b[6] = (b[6] & 15) | 64; b[8] = (b[8] & 63) | 128; const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join(""); return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`; },
  subtle: {
    async digest(alg, data) {
      const name = String(typeof alg === "string" ? alg : alg?.name).toUpperCase();
      if (name !== "SHA-256") throw new Error(`the course's crypto.subtle.digest has SHA-256 only, not ${name}`);
      return sha256(toBytes(data)).buffer;
    },
  },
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
// fetch(input, init): an outgoing request, from a function whose line says
// fetch=N (CAPABI.md, "Outgoing requests"), through the course's egress
// device. Redirects are followed as the Fetch spec says (each one counts
// against fetch=); redirect: "manual" and "error" work. A refusal is a
// TypeError with `code`, wasi:http's error name. The course's internet is
// the tenant's own functions, at http://NAME.lab.test/.
async function fetch(input, init = {}) {
  const req = new Request(input, init);
  const mode = init.redirect ?? "follow";
  let url = req.url, method = req.method, body = req._bytes, headers = new Headers(req.headers);
  for (let hop = 0; hop <= 20; hop++) {
    const u = new URL(url);
    if (u.protocol !== "http:" && u.protocol !== "https:") { const e = new TypeError(`fetch: ${url}: not an http or https URL`); e.code = "HTTP-request-URI-invalid"; throw e; }
    let r;
    try { r = down(exchange("/dev/lab/fetch", wire(method, u.href, headers, body))); } catch (e) { const x = new TypeError(`fetch: ${e.message}`); x.code = e.code; throw x; }
    const loc = r.headers.find(([k]) => k.toLowerCase() === "location")?.[1];
    if ([301, 302, 303, 307, 308].includes(r.status) && loc && mode !== "manual") {
      if (mode === "error") { const e = new TypeError("fetch: redirected, and redirect is 'error'"); e.code = "HTTP-request-denied"; throw e; }
      const next = new URL(loc, url);
      if (next.origin !== u.origin) headers.delete("authorization");
      if ((r.status === 303 && method !== "HEAD") || ((r.status === 301 || r.status === 302) && method === "POST")) { method = "GET"; body = null; headers.delete("content-type"); }
      url = next.href;
      continue;
    }
    const res = new Response(r.body.length ? r.body : null, { status: r.status, headers: r.headers.filter(([k]) => k.toLowerCase() !== "content-length") });
    res.url = url;
    res.redirected = hop > 0;
    return res;
  }
  const e = new TypeError("fetch: more than 20 redirects");
  e.code = "loop-detected";
  throw e;
}

// ---- OBJECTS: the tenant's object storage (Lab's jsrt prelude, main
// e3de38f, its transport the page's), in the shape of an R2 binding: each
// method one object call to the objects task, which keeps every key
// beneath this tenant's own prefix. The line must say obj=N.
const keyPath = (key) => {
  if (typeof key !== "string" || key.length === 0) throw new TypeError("objects: a key is a non-empty string");
  return "/" + key.split("/").map(encodeURIComponent).join("/");
};
async function objCall(method, target, hs, bytes) {
  return down(exchange("/dev/lab/obj", wire(method, target, hs, bytes)));
}
const field = (r, k) => { const p = r.headers.find((x) => x[0].toLowerCase() === k); return p ? p[1] : undefined; };
function objFailed(what, r) {
  const e = new Error(`objects: ${what}: ${r.status} ${dec.decode(r.body)}`);
  e.status = r.status;
  return e;
}
function objectOf(key, r, body) {
  const httpEtag = field(r, "etag") || "";
  const lm = field(r, "last-modified");
  const o = {
    key,
    size: Number(field(r, "size") || 0),
    etag: httpEtag.replace(/^"|"$/g, ""),
    httpEtag,
    uploaded: lm ? new Date(lm) : new Date(),
    httpMetadata: field(r, "content-type") ? { contentType: field(r, "content-type") } : {},
  };
  if (body !== undefined) {
    const bytes = body;
    Object.assign(o, {
      bodyUsed: false,
      body: bytes,
      async bytes() { return bytes.slice(); },
      async arrayBuffer() { return bytes.slice().buffer; },
      async text() { return dec.decode(bytes); },
      async json() { return JSON.parse(dec.decode(bytes)); },
    });
  }
  return o;
}
const OBJECTS = Object.freeze({
  async get(key) {
    const r = await objCall("GET", keyPath(key), [], null);
    if (r.status === 404) return null;
    if (r.status !== 200) throw objFailed("get", r);
    return objectOf(key, r, r.body);
  },
  async head(key) {
    const r = await objCall("HEAD", keyPath(key), [], null);
    if (r.status === 404) return null;
    if (r.status !== 200) throw objFailed("head", r);
    return objectOf(key, r);
  },
  async put(key, value, opts = {}) {
    if (value !== null && value !== undefined && typeof value !== "string" && !(value instanceof ArrayBuffer) && !ArrayBuffer.isView(value)) throw new TypeError("objects: put takes a string, an ArrayBuffer or a typed array");
    const bytes = toBytes(value);
    const hs = [];
    const ct = (opts.httpMetadata && opts.httpMetadata.contentType) || opts.contentType || (typeof value === "string" ? "text/plain;charset=UTF-8" : undefined);
    if (ct) hs.push(["content-type", ct]);
    const only = opts.onlyIf || {};
    if (only.etagMatches !== undefined) hs.push(["if-match", `"${String(only.etagMatches).replace(/^"|"$/g, "")}"`]);
    else if (only.etagDoesNotMatch === "*") hs.push(["if-none-match", "*"]);
    const r = await objCall("PUT", keyPath(key), hs, bytes);
    if (r.status === 412) return null;
    if (r.status !== 200) throw objFailed("put", r);
    const o = objectOf(key, r);
    if (ct) o.httpMetadata = { contentType: ct };
    o.size = bytes.length;
    return o;
  },
  async delete(keys) {
    for (const k of Array.isArray(keys) ? keys : [keys]) {
      const r = await objCall("DELETE", keyPath(k), [], null);
      if (r.status !== 204) throw objFailed("delete", r);
    }
  },
  async list(opts = {}) {
    const q = [];
    if (opts.prefix) q.push(`prefix=${encodeURIComponent(opts.prefix)}`);
    if (opts.cursor) q.push(`after=${encodeURIComponent(opts.cursor)}`);
    if (opts.limit !== undefined) q.push(`limit=${Math.trunc(opts.limit)}`);
    if (opts.delimiter !== undefined) q.push(`delimiter=${encodeURIComponent(opts.delimiter)}`);
    const r = await objCall("GET", "/?" + q.join("&"), [], null);
    if (r.status !== 200) throw objFailed("list", r);
    const l = JSON.parse(dec.decode(r.body));
    const out = {
      objects: l.objects.map((o) => ({ key: o.key, size: o.size, etag: o.etag.replace(/^"|"$/g, ""), httpEtag: o.etag, uploaded: new Date(o.uploaded), httpMetadata: {} })),
      delimitedPrefixes: l.prefixes,
      truncated: l.truncated,
    };
    if (l.truncated) out.cursor = l.cursor;
    return out;
  },
});

// ---- DB: the function's databases (Lab's jsrt prelude, main 403b764,
// its transport the page's: /dev/lab/db): tables of records in the shape
// of Airtable's API, rollups, attachments, singletons and automations,
// each call one REST request on the db link, which the page's db task
// runs on Lab's native store. env.DB is the function's first database; a
// line with db=NAME,... has its tenant's databases by name too, as
// env.DATABASES.NAME (or DB.database("NAME")). Each has table(name),
// transaction(calls), rollup(name), attachment(a), singletons and
// automations.
// A call that failed: kind ("refused": its own error, nothing kept;
// "retry": certainly not applied; "unknown": maybe applied), and from
// the db task its code (LEMMAS_NOT_FOUND, LEMMAS_INVALID, ...: stable, to
// match on), the batch's call it failed on (from 1) and a hint, which
// the message ends with too.
class DbError extends Error {
  constructor(message, kind, j = {}) {
    super(j.hint ? `${message}. Hint: ${j.hint}` : message);
    this.name = "DbError";
    this.kind = kind;
    this.retryable = kind === "retry";
    this.code = j.code;
    this.statement = j.statement;
    this.hint = j.hint;
  }
}
const dbs = new Map();
// One database's binding: `name` undefined for the function's first.
function database(name) {
  if (name !== undefined && (typeof name !== "string" || !/^[a-z0-9-]{1,64}$/.test(name))) throw new TypeError("db: a database's name is 1 to 64 of a-z, 0-9 and -");
  if (dbs.has(name)) return dbs.get(name);
  const d = Object.freeze({
    database,
    // A table of records in this database, and calls on several at once.
    table(t) { return table(name, t); },
    transaction(calls) { return transaction(name, calls); },
    // A rollup of one of its tables (below), and the rollups it has.
    rollup(r) { return new Rollup(name, r); },
    async rollups() { return (await rest("GET", `${basePath(name)}/_rollups`)).rollups; },
    // An attachment's file, as a Response (above).
    attachment(a) { return attachment(name, a); },
    // Its singletons (below).
    get singletons() { return singletons(name); },
    // Its automations (below).
    get automations() { return automations(name); },
  });
  dbs.set(name, d);
  return d;
}
const DB = database(undefined);
const DATABASES = new Proxy(Object.freeze(Object.create(null)), {
  get(_, k) { return typeof k === "string" ? database(k) : undefined; },
});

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
//   await tasks.increment(r.id, { Views: 1 });                               // atomic: none lost
//   await tasks.update(r.id, { Status: "taken" }, { when: { Status: { "=": "open" } } }); // else DbError LEMMAS_CONDITION
//   await tasks.find(r.id);
//   await tasks.where("Status", "=", "open").filter("Points", ">", 2).order("desc").limit(20).all();  // below
//   await tasks.select({ filter: { Points: { ">": 2 } }, sort: [{ field: "Points", direction: "desc" }] }).all();
//   await tasks.upsert([{ fields: { Name: "ship", Points: 8 } }], { fieldsToMergeOn: ["Name"] });
//   await tasks.destroy(r.id);
//   const doc = await tasks.upload(r.id, "Files", bytes, { filename: "plan.pdf", contentType: "application/pdf" });
//   return env.DB.attachment(doc.fields.Files[0]);                           // a Response of the file
//   await env.DB.transaction([{ table: "Tasks", create: [...] }, { table: "Log", create: [...] }]);  // all or nothing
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
// A request whose body is bytes, answered as it is (attachments).
async function restRaw(method, path, bytes) {
  const w = wire(method, path, [], bytes);
  for (let tries = 0; ; tries++) {
    const r = down(exchange("/dev/lab/db", w));
    if (r.status === 200) return r;
    let j = {};
    try { j = JSON.parse(dec.decode(r.body)); } catch (_) { /* not JSON */ }
    if (j.kind === "retry" && tries < 2) continue;
    throw new DbError(`db: ${j.error || `an answer of ${r.status}`}`, j.kind || "unknown", j);
  }
}
const basePath = (db) => `/v0/${db === undefined ? "_" : encodeURIComponent(db)}`;
const isFields = (f) => f !== null && typeof f === "object" && !Array.isArray(f);
// A select's pages: firstPage(), eachPage(fn) (fn(records) may return
// false to stop), all(); or for await (const r of query). page(offset)
// -> {records, offset, cost}: cost is what the page read ({records,
// indexEntries, index: the field whose index it read by, keys, bytes}).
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
// The query builder: one condition read through its field's index
// (where), any number checked on each record that index gives
// (filter), lowest or highest first along that index (order), and how
// many (limit). Each call gives a new query; it is read as a select's
// are (all(), first(), firstPage(), eachPage(fn), for await, page()).
//
//   await env.DB.table("Orders")
//     .where("Status", "=", "Paid")          // one only, read through Status's index
//     .filter("Amount", ">", 100)            // any number, checked on each record
//     .filter({ OR: [{ Notes: { contains: "urgent" } }, { Rush: { "=": true } }] })
//     .order("desc")                         // along where's field (an equality: the records' ids)
//     .limit(50)
//     .all();
//
// where takes =, in, or a range (>, >=, <, <=; both ends as
// where("Points", ">=", 3, "<", 9)); filter any condition of a
// select's filter, or a whole filter ({OR: [...]}, {NOT: {...}}). With
// no where the records are in the order they were made (a table with
// a primary field: its order). Sorting by another field, and totals,
// are the function's, or a rollup's.
//
// A value is only ever a value: where("Token", token) compares with =
// and takes text, a number, true or false, so a request that sends
// {"!=": ""} (or null, or a list) where a string was meant is an
// error, never a condition of its own. A whole filter given to
// .filter({...}), a select's filter and a when are the function's to
// build, and there a condition names what it compares by:
// {Token: {"=": token}} (the store reads no plain value as =, and
// takes no object, list or null to compare with).
const WHERE_OPS = ["=", "in", ">", ">=", "<", "<="];
const FILTER_OPS = ["=", "!=", ">", ">=", "<", "<=", "in", "notIn", "contains", "empty"];
// A field's name as the store takes one (tables.rs, check_field): not
// AND, OR or NOT, which a filter reads as combining filters.
const fieldName = (what, f) => {
  if (typeof f !== "string" || f.length === 0) throw new TypeError(`db: ${what} takes (field, op, value)`);
  if (f === "AND" || f === "OR" || f === "NOT" || f[0] === "$" || f.includes(".") || f.includes("\0") || new TextEncoder().encode(f).length > 255)
    throw new TypeError(`db: ${JSON.stringify(f)} is not a field's name (1 to 255 bytes, no '.', not '$' first, not AND, OR or NOT)`);
  return f;
};
// What a condition compares with: text, a number, true or false (a
// Date as its ISO text). Never an object (in that place the store
// would have read conditions), nor a list, nor null: a request that
// sends one where a string was meant is an error here, before
// anything is sent, and at the store, which takes no other.
function comparable(what, field, op, v) {
  if (v instanceof Date && !Number.isNaN(v.getTime())) return v.toISOString();
  if (typeof v === "string" || typeof v === "boolean" || (typeof v === "number" && Number.isFinite(v))) return v;
  const at = `db: ${what}(${JSON.stringify(field)}, ${JSON.stringify(op)}, value)`;
  if (v === undefined) throw new TypeError(`${at}: the value is undefined`);
  if (v === null) throw new TypeError(`${at}: null is no value to compare with (.filter(${JSON.stringify(field)}, "empty", true) finds the records without the field)`);
  if (Array.isArray(v)) throw new TypeError(`${at}: ${op} compares with text, a number, true or false, and takes no list as the value ("in" and "notIn" take a list of them)`);
  if (typeof v === "object") throw new TypeError(`${at}: ${op} compares with text, a number, true or false, and takes no object as the value`);
  throw new TypeError(`${at}: ${op} compares with text, a number, true or false`);
}
function operand(what, field, op, v) {
  if (op === "in" || op === "notIn") {
    if (!Array.isArray(v)) throw new TypeError(`db: ${what}(${JSON.stringify(field)}, ${JSON.stringify(op)}, list): ${op} takes a list of values`);
    return v.map((x) => comparable(what, field, op, x));
  }
  if (op === "contains") {
    if (typeof v !== "string") throw new TypeError(`db: ${what}(${JSON.stringify(field)}, "contains", text): contains takes text`);
    return v;
  }
  if (op === "empty") {
    if (typeof v !== "boolean") throw new TypeError(`db: ${what}(${JSON.stringify(field)}, "empty", true or false)`);
    return v;
  }
  return comparable(what, field, op, v);
}
// (field, op, value), (field, op, value, op, value) for a range, or
// (field, value) for =: {field: conditions}.
function condition(what, ops, args) {
  const field = fieldName(what, args[0]);
  const c = {};
  if (args.length === 2) {
    c["="] = comparable(what, field, "=", args[1]);
  } else if (args.length === 3 || args.length === 5) {
    for (let i = 1; i < args.length; i += 2) {
      const op = args[i];
      if (typeof op !== "string") throw new TypeError(`db: ${what} takes (field, op, value): op is one of ${ops.join(" ")}`);
      if (!ops.includes(op)) {
        throw new TypeError(what === "where" && FILTER_OPS.includes(op)
          ? `db: where reads through an index, which ${op} cannot: give it with .filter(${JSON.stringify(field)}, ${JSON.stringify(op)}, ...)`
          : `db: ${op} is not one of ${what}'s conditions (${ops.join(" ")})`);
      }
      if (Object.prototype.hasOwnProperty.call(c, op)) throw new TypeError(`db: ${what} gives ${field} two conditions the same way (${op})`);
      c[op] = operand(what, field, op, args[i + 1]);
    }
  } else {
    throw new TypeError(`db: ${what} takes (field, op, value), (field, op, value, op, value) for a range, or (field, value) for =`);
  }
  return { [field]: c };
}
class TableQuery {
  constructor(t, q = {}) { this.t = t; this.q = { filters: [], ...q }; Object.freeze(this); }
  with(change) { return new TableQuery(this.t, { ...this.q, ...change }); }
  where(...args) {
    if (this.q.where !== undefined) throw new TypeError("db: a query has one where, read through its field's index: give the rest with .filter");
    return this.with({ where: condition("where", WHERE_OPS, args) });
  }
  filter(...args) {
    const f = args.length === 1 && isFields(args[0]) ? args[0] : condition("filter", FILTER_OPS, args);
    return this.with({ filters: [...this.q.filters, f] });
  }
  order(dir = "asc") {
    if (dir !== "asc" && dir !== "desc") throw new TypeError(`db: order is "asc" or "desc", not ${JSON.stringify(dir)}`);
    return this.with({ order: dir });
  }
  limit(n) {
    if (!Number.isInteger(n) || n < 1) throw new TypeError("db: limit is a whole number, 1 or more");
    return this.with({ limit: n });
  }
  // Only these fields of each record; and link fields whose linked
  // records come with each (record.linked.Customer).
  fields(...names) { return this.with({ fields: names.flat() }); }
  expand(...names) { return this.with({ expand: names.flat() }); }
  // The select it is, as the db task takes it (a transaction's
  // {table, select}).
  toSelect() {
    const q = this.q;
    const s = { order: q.order || "asc" };
    if (q.where !== undefined) s.where = q.where;
    if (q.filters.length) s.filter = q.filters.length === 1 ? q.filters[0] : { AND: q.filters };
    if (q.limit !== undefined) {
      s.maxRecords = q.limit;
      s.pageSize = Math.min(q.limit, 100);
    }
    if (q.fields) s.fields = q.fields;
    if (q.expand) s.expand = q.expand;
    return s;
  }
  toJSON() { return this.toSelect(); }
  select() { return new Query(this.t, this.toSelect()); }
  page(offset) { return this.select().page(offset); }
  firstPage() { return this.select().firstPage(); }
  eachPage(fn) { return this.select().eachPage(fn); }
  all() { return this.select().all(); }
  // The first record, or null.
  async first() { return (await this.limit(1).firstPage())[0] ?? null; }
  [Symbol.asyncIterator]() { return this.select()[Symbol.asyncIterator](); }
}
// A record's id, where a call takes one: a string (what a request
// sent in its place is not turned into one), and not one beginning
// with _, which no record's does: _fields, _parquet and the like are
// the table's own routes, and are not reached by an id.
const recordId = (what, id) => {
  if (typeof id !== "string" || id.length === 0) throw new TypeError(`db: ${what} takes a record's id, a string`);
  if (id[0] === "_") throw new TypeError(`db: ${what} takes a record's id, and none begins with _`);
  return id;
};
class Table {
  constructor(db, name) {
    if (typeof name !== "string" || name.length === 0 || name.length > 64 || name.includes("\0")) throw new TypeError("db: a table's name is 1 to 64 bytes");
    this.db = db;
    this.name = name;
    this.path = `${basePath(db)}/${encodeURIComponent(name)}`;
  }
  // create(fields) -> the record; create([fields, ...]) -> records (10 at most)
  async create(x) {
    if (Array.isArray(x)) {
      if (!x.every(isFields)) throw new TypeError("db: create takes a record's fields, or a list of them");
      return (await rest("POST", this.path, { records: x.map((r) => ({ fields: r })) })).records;
    }
    if (!isFields(x)) throw new TypeError("db: create takes a record's fields, or a list of them");
    return rest("POST", this.path, { fields: x });
  }
  // find(id, {expand: ["Customer"]}) -> the record; with expand, the
  // records its link fields name alongside (record.linked.Customer)
  async find(id, { expand } = {}) {
    const q = Array.isArray(expand) && expand.length ? `?${expand.map((f) => `expand[]=${encodeURIComponent(f)}`).join("&")}` : "";
    return rest("GET", `${this.path}/${encodeURIComponent(recordId("find", id))}${q}`);
  }
  // update(id, fields, {when}) -> the record; update([{id, fields, increment, when}, ...]) -> records
  async update(a, b, o) { return this.change("PATCH", a, b, o); }
  async replace(a, b, o) { return this.change("PUT", a, b, o); }
  async change(m, a, b, o) {
    const { when } = o || {};
    // (A list is the many-records form only when it is given alone: a
    // list where (id, fields) has its id is refused, not taken for
    // records of the sender's own choosing.)
    if (Array.isArray(a)) {
      if (b !== undefined || o !== undefined) throw new TypeError("db: update takes (id, fields), where id is a record's id (a string), or a list of {id, fields} alone");
      return (await rest(m, this.path, { records: a })).records;
    }
    if (typeof a !== "string" || a.length === 0 || !isFields(b)) throw new TypeError("db: update takes (id, fields) or [{id, fields}, ...]");
    return rest(m, `${this.path}/${encodeURIComponent(recordId("update", a))}`, when === undefined ? { fields: b } : { fields: b, when });
  }
  // increment(id, {Field: n, ...}, {when}) -> the record, with the new
  // values: added in one transaction, so none is lost to another's
  async increment(id, by, { when } = {}) {
    if (typeof id !== "string" || id.length === 0 || !isFields(by) || !Object.values(by).every((n) => typeof n === "number")) throw new TypeError("db: increment takes (id, {Field: number, ...})");
    return rest("PATCH", `${this.path}/${encodeURIComponent(recordId("increment", id))}`, when === undefined ? { increment: by } : { increment: by, when });
  }
  // upsert([{fields}, ...], {fieldsToMergeOn}) -> {records, createdRecords, updatedRecords}
  async upsert(records, { fieldsToMergeOn, replace = false } = {}) {
    if (!Array.isArray(records) || !Array.isArray(fieldsToMergeOn)) throw new TypeError("db: upsert takes [{fields}, ...] and {fieldsToMergeOn: [...]}");
    return rest(replace ? "PUT" : "PATCH", this.path, { records, performUpsert: { fieldsToMergeOn } });
  }
  // destroy(id) -> {id, deleted}; destroy([ids]) -> [{id, deleted}, ...]
  // A record that others link to (setField's link): refused
  // (LEMMAS_RULE), or with unlinked: [{table, id, field}] (links
  // cleared) and alsoDeleted: [{table, id}] (records deleted with it),
  // as each link's onDelete says.
  async destroy(x) {
    if (Array.isArray(x)) return (await rest("DELETE", `${this.path}?${x.map((i) => `records[]=${encodeURIComponent(recordId("destroy", i))}`).join("&")}`)).records;
    return rest("DELETE", `${this.path}/${encodeURIComponent(recordId("destroy", x))}`);
  }
  select(opts = {}) { return new Query(this, opts); }
  // A query (TableQuery, above): where, filter, order, limit.
  where(...a) { return new TableQuery(this).where(...a); }
  filter(...a) { return new TableQuery(this).filter(...a); }
  order(d) { return new TableQuery(this).order(d); }
  limit(n) { return new TableQuery(this).limit(n); }
  // fields() -> [{name, schema, required, unique, index}, ...]: the
  // fields the table's records have had, and the rule of each that has
  // one (index: false on one whose index is off; building: true while
  // a field's index is built; indexRefused, uniqueRefused: why one was
  // taken off)
  async fields() { return (await rest("GET", `${this.path}/_fields`)).fields; }
  // setField(name, {schema, required, unique, index, primary, link, lookup, formula, auto}) -> the field.
  // schema is a small part of JSON Schema ({type: "string", format:
  // "date-time"}: kept in UTC); a write that does not meet a rule is
  // refused (LEMMAS_RULE), and a second record with a unique field's
  // value (LEMMAS_DUPLICATE). Every field has an index, for a big
  // table's filters on the field and its pages sorted by it, and a text
  // of an indexed field is 1024 bytes at most (LEMMAS_RULE): index:
  // false takes a field's index off, for longer text. It can be put
  // back at any time (leave index out), is built beside the calls (a
  // table's answers are the same before, during and after), and a table
  // has at most 32 (fields after its first 32 start with index: false).
  // primary: true, set before the table's first record, makes the
  // field the table's primary field: each record is made with a text
  // of 1 to 255 bytes for it that no other has (LEMMAS_DUPLICATE), that
  // value is the record's id (find, update and destroy take it), and
  // the table is in its order. It stays, and a record keeps its value.
  // link: {table: "Customers", onDelete: "refuse" | "clear" | "cascade"}
  // makes the field a link: it holds the id of a record of that table,
  // or a list of ids, and a write of an id with no record is refused
  // (LEMMAS_RULE). A delete of a linked record is refused (the
  // default), clears the links to it, or deletes the linking records
  // too. select({filter: {Customer: {"=": id}}}) finds the records that link
  // to one, and select({expand: ["Customer"]}) gives each record's
  // linked records with it (record.linked.Customer).
  // lookup: {link: "Customer", field: "Name"} makes the field a lookup:
  // each record keeps the Name of the record its Customer link names
  // (a list of them where the link holds a list), a stored field to
  // filter, sort and total by like any other. The store writes it: as
  // the record's link is written, and, beside the calls, when the
  // linked record's Name changes (until then the records hold the
  // name as it was; fields() says refreshing: true of the field
  // meanwhile). A write that gives it another value is refused
  // (LEMMAS_RULE).
  // formula: "Price * Qty" makes the field a formula, in CEL
  // (core/DOCSTORE.md, "Formula fields": operators, ? :, text and
  // list functions, timestamp() and duration(), math.round; numbers
  // are JSON's, so 7 / 2 is 3.5). The store works it out of the
  // record's other fields each time the record is written and stores
  // it, a field to filter, sort and total by like any other. Fields
  // are named bare (Qty) or fields["Unit price"]; one with no value is
  // null (has(Qty)). A text that is no formula, or names a field the
  // table has not, is refused here (LEMMAS_INVALID); a record it
  // cannot be worked out of has no value for it. The answer's sample
  // says how the table's first records fared ({records, errors,
  // error}), and refreshing: true while the records there are filled.
  // auto: "createdTime", "modifiedTime", "createdBy", "modifiedBy" or
  // "number" makes the field one of the record's details, which the
  // store keeps of every record and writes (core/DOCSTORE.md, "Record
  // details"): when it was made and last changed (a call that leaves
  // it as it was changes nothing), by whom ("fn:NAME" for a function,
  // "key:NAME" for a signed request, "account:..." for a person in
  // the console), or its number in the table (1, 2, 3...: never given
  // twice; name a new field for it). A write that gives it another
  // value is refused (LEMMAS_RULE).
  // What is left out is taken off; unsetField(name) takes all of it off.
  async setField(name, rule = {}) {
    if (typeof name !== "string" || !isFields(rule)) throw new TypeError("db: setField takes (name, {schema, required, unique, index, primary, link, lookup, formula, auto})");
    return rest("PUT", `${this.path}/_fields/${encodeURIComponent(name)}`, rule);
  }
  async unsetField(name) { return rest("DELETE", `${this.path}/_fields/${encodeURIComponent(name)}`); }
  // upload(recordId, field, data, {filename, contentType}) -> the record,
  // the file added to the field's attachments (3 MB at most; data a
  // Uint8Array, ArrayBuffer, Blob or string). Read it back with
  // env.DB.attachment(record.fields.Field[0]).
  async upload(id, field, data, { filename, contentType } = {}) {
    if (typeof id !== "string" || typeof field !== "string" || typeof filename !== "string") throw new TypeError("db: upload takes (recordId, field, data, {filename, contentType})");
    const b = typeof data === "string" ? enc.encode(data)
      : data instanceof Uint8Array ? data
      : data instanceof ArrayBuffer ? new Uint8Array(data)
      : data && typeof data.arrayBuffer === "function" ? new Uint8Array(await data.arrayBuffer())
      : null;
    if (b === null) throw new TypeError("db: upload's data is a Uint8Array, an ArrayBuffer, a Blob or a string");
    const type = contentType || (data && typeof data.type === "string" && data.type) || "";
    const q = `filename=${encodeURIComponent(filename)}${type ? `&contentType=${encodeURIComponent(type)}` : ""}`;
    const r = await restRaw("POST", `${this.path}/${encodeURIComponent(id)}/${encodeURIComponent(field)}/uploadAttachment?${q}`, b);
    return JSON.parse(new TextDecoder().decode(r.body));
  }
}
// An attachment's file (an attachment of a record's field, or its id),
// as a Response of its type: return it from fetch() to serve it.
async function attachment(db, a) {
  const id = typeof a === "string" ? a : a && a.id;
  if (typeof id !== "string" || !/^att[A-Za-z0-9]{14}$/.test(id)) throw new TypeError("db: attachment takes an attachment ({id: \"att...\"}) or its id");
  const r = await restRaw("GET", `/attachments/${db === undefined ? "_" : encodeURIComponent(db)}/${id}`, new Uint8Array(0));
  const type = (r.headers.find((p) => p[0].toLowerCase() === "content-type") || [])[1] || "application/octet-stream";
  return new Response(r.body, { status: 200, headers: { "content-type": type } });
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
// ---- Rollups (DOCSTORE.md, "Rollups"): a table's totals, kept as its
// records are written, so that reading them reads no record. For each
// group (the records with the same values of `by`; a date by day, week,
// month or year) a count, sums, averages, how many have a field filled
// in, a field's lowest and highest value and how many different values
// it has. env.DB.rollup(name), or env.DATABASES.shop.rollup(name).
//
//   const sales = env.DB.rollup("Sales");
//   await sales.define({ from: "Orders", by: ["Customer", { month: "Date" }], sum: ["Amount"] });  // once; the same again changes nothing
//   await sales.totals({ filter: { Customer: { "=": "ada" } } });
//     // -> [{ by: { Customer: "ada", Date: "2026-12" }, count: 3, sum: { Amount: 120 } }, ...]
//   await sales.totals({ sort: [{ field: "sum.Amount", direction: "desc" }], maxRecords: 10 });    // the top ten
//   await env.DB.rollup("Seen").define({ from: "Orders", by: ["Customer"], min: ["Date"], max: ["Date"], distinct: ["Product"] });
//     // totals: [{ by: { Customer: "ada" }, count: 3, min: { Date: "2026-11-03" }, max: { Date: "2026-12-24" }, distinct: { Product: 2 } }, ...]
class Rollup {
  constructor(db, name) {
    if (typeof name !== "string" || name.length === 0 || name.length > 64 || name.includes("\0")) throw new TypeError("db: a rollup's name is 1 to 64 bytes");
    this.db = db;
    this.name = name;
    this.path = `${basePath(db)}/_rollups/${encodeURIComponent(name)}`;
  }
  // define({from, by, sum, average, filled, min, max, distinct, filter}) -> the rollup; a
  // long table is counted in the background ({building: true} until done)
  async define(def) {
    if (!isFields(def)) throw new TypeError("db: define takes {from, by, sum, average, filled, min, max, distinct, filter}");
    return rest("PUT", this.path, def);
  }
  // totals({filter, sort, maxRecords, offset}) -> the totals (100 at
  // most, or maxRecords, up to 1000); page() -> {totals, offset, building}
  async totals(opts = {}) { return (await this.page(opts)).totals; }
  async page(opts = {}) { return rest("POST", `${this.path}/totals`, opts); }
  async remove() { return rest("DELETE", this.path); }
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

// ---- Automations (DOCSTORE.md, "Automations"): a function run when a
// table's records are created, updated, deleted or come to match a
// filter, at a schedule, or at a singleton's alarm. The function gets
// each event in its automation(event, env, ctx) handler (below), and
// must have the database on its line. env.AUTOMATIONS, or
// env.DATABASES.shop.automations.
//
//   await env.AUTOMATIONS.set("welcome", { table: "Users", on: "created", function: "mailer" });
//   await env.AUTOMATIONS.set("done", { table: "Tasks", on: "matches", filter: { Status: { "=": "Done" } }, function: "notify" });
//   await env.AUTOMATIONS.set("nightly", { cron: "0 2 * * *", function: "report" });   // UTC
//   await env.AUTOMATIONS.set("tick", { every: "15m", function: "poll" });
//   await env.AUTOMATIONS.update("done", { enabled: false });
//   await env.AUTOMATIONS.get("done");     // with its latest runs
//   await env.AUTOMATIONS.test("done");    // { event }: sent now
function automations(db) {
  const base = `/automations/${db === undefined ? "_" : encodeURIComponent(db)}`;
  const at = (n) => {
    if (typeof n !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(n)) throw new TypeError("db: an automation's name is 1 to 64 of letters, digits, - and _");
    return `${base}/${n}`;
  };
  return Object.freeze({
    async list() { return (await rest("GET", base)).automations; },
    get(n) { return rest("GET", at(n)); },
    set(n, def) { return rest("PUT", at(n), def); },
    update(n, patch) { return rest("PATCH", at(n), patch); },
    delete(n) { return rest("DELETE", at(n)); },
    test(n, recordId) { return rest("POST", `${at(n)}/test`, recordId === undefined ? {} : { recordId }); },
  });
}
const AUTOMATIONS = automations(undefined);
// An event sent to this function, checked: read back from the database
// it came from (only that database's functions reach it), so a visitor
// cannot pass one off. null: not an event, or not a real one.
async function eventOf(req) {
  const id = req.headers.get("lemmas-event");
  const db = req.headers.get("lemmas-database");
  if (!id || !db || !/^evt[A-Za-z0-9]{14}$/.test(id)) return null;
  try {
    return await rest("GET", `/events/${encodeURIComponent(db)}/${id}`);
  } catch (e) {
    if (e instanceof DbError && e.code === "LEMMAS_NOT_FOUND") return null;
    throw e;
  }
}

// console.log of objects as a Worker's console shows them.
const show = (v) => (typeof v === "string" ? v : v instanceof Error ? `${v.name}: ${v.message}` : (() => { try { return JSON.stringify(v, (k, x) => (typeof x === "bigint" ? `${x}n` : x instanceof Uint8Array ? `Uint8Array(${x.length})` : x)) ?? String(v); } catch { return String(v); } })());
const line = (args) => args.map(show).join(" ") + "\n";
const console = {
  log: (...a) => std.out.puts(line(a)), info: (...a) => std.out.puts(line(a)), debug: (...a) => std.out.puts(line(a)),
  warn: (...a) => std.err.puts(line(a)), error: (...a) => std.err.puts(line(a)),
};

// The function's environment (its line's env= file): the names in
// LEMMAS_VARS, then its bindings, which win over a variable of the same name.
export function makeEnv() {
  const vars = {};
  for (const k of (std.getenv("LEMMAS_VARS") ?? "").split(",")) if (k) vars[k] = std.getenv(k) ?? "";
  return Object.freeze(Object.assign(Object.create(null), vars, { OBJECTS, DB, DATABASES, TABLES, SINGLETONS, AUTOMATIONS }));
}

Object.assign(globalThis, { TextEncoder, TextDecoder, URL, URLSearchParams, Headers, Request, Response, setTimeout, clearTimeout, crypto, console, call, fetch, OBJECTS, DB, DATABASES, TABLES, SINGLETONS, AUTOMATIONS, DbError });
export const env = makeEnv();
export { b64, unb64, dec, eventOf };
