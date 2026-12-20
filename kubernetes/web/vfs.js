// The lab's files. A disk is a byte string holding every file and
// directory of one container (or of the terminal), passed from command to
// command; `Fs` is the same in memory, for the commands that read and
// write it.
//
// Disk image: [kind u8 (0 file, 1 directory)][name length u16][name, no
// leading /][length u32][data]..., directories before their contents.
//
// Limits, so a runaway program fails with "disk full" instead of eating
// the tab's memory: LIMITS.diskBytes in all, LIMITS.fileBytes a file,
// LIMITS.entries files and directories.

const enc = new TextEncoder(), dec = new TextDecoder();

export const LIMITS = { diskBytes: 64 << 20, fileBytes: 16 << 20, entries: 4096 };
// Error numbers (WASI's), as `put` returns them.
export const E = { NOENT: 44, NOTDIR: 54, ISDIR: 31, EXIST: 20, NOSPC: 51, FBIG: 22, NOTEMPTY: 55, INVAL: 28 };

export function readDisk(bytes) {
  const out = [];
  if (!bytes) return out;
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let i = 0;
  while (i + 3 <= bytes.length) {
    const dir = bytes[i] === 1, nl = v.getUint16(i + 1, true);
    const name = dec.decode(bytes.subarray(i + 3, i + 3 + nl));
    const len = v.getUint32(i + 3 + nl, true);
    const at = i + 7 + nl;
    out.push({ name, dir, data: dir ? null : bytes.subarray(at, at + len) });
    i = at + len;
  }
  return out;
}

export function writeDisk(entries) {
  // Directories first, parents before children.
  entries = [...entries].sort((a, b) => (b.dir - a.dir) || (a.dir ? a.name.split("/").length - b.name.split("/").length : 0));
  const parts = entries.map((e) => {
    const n = enc.encode(e.name), d = e.dir ? new Uint8Array() : e.data;
    const b = new Uint8Array(7 + n.length + d.length), v = new DataView(b.buffer);
    b[0] = e.dir ? 1 : 0; v.setUint16(1, n.length, true); b.set(n, 3); v.setUint32(3 + n.length, d.length, true); b.set(d, 7 + n.length);
    return b;
  });
  const out = new Uint8Array(parts.reduce((a, b) => a + b.length, 0));
  let o = 0;
  for (const b of parts) { out.set(b, o); o += b.length; }
  return out;
}

// "/a/./b/../c/" against cwd -> "a/c" (the root is "").
export function norm(path, cwd = "/") {
  const p = String(path).startsWith("/") ? String(path) : `${cwd}/${path}`;
  const out = [];
  for (const s of p.split("/")) {
    if (!s || s === ".") continue;
    if (s === "..") out.pop(); else out.push(s);
  }
  return out.join("/");
}
const parentOf = (n) => (n.includes("/") ? n.slice(0, n.lastIndexOf("/")) : "");
export const baseOf = (n) => n.slice(n.lastIndexOf("/") + 1);

// A disk in memory: name -> { dir: true } | { data }.
export class Fs {
  constructor(disk = null) {
    this.m = new Map([["", { dir: true }]]);
    for (const e of readDisk(disk)) this.m.set(e.name, e.dir ? { dir: true } : { data: e.data });
  }
  static fromEntries(entries) { const f = new Fs(); for (const [k, v] of entries) f.m.set(k, v); return f; }
  get(n) { return this.m.get(n); }
  isDir(n) { return !!this.m.get(n)?.dir; }
  isFile(n) { const e = this.m.get(n); return !!e && !e.dir; }
  read(n) { const e = this.m.get(n); return e && !e.dir ? e.data : null; }
  // Names directly in directory n, sorted.
  list(n) {
    const pre = n ? n + "/" : "", out = [];
    for (const k of this.m.keys()) if (k && k.startsWith(pre) && !k.slice(pre.length).includes("/")) out.push(k.slice(pre.length));
    return out.sort();
  }
  // Everything under n (not n itself), names relative to it.
  walk(n) {
    const pre = n ? n + "/" : "";
    return [...this.m.keys()].filter((k) => k && k.startsWith(pre)).map((k) => k.slice(pre.length)).sort();
  }
  size() { let b = 0; for (const [k, e] of this.m) b += k.length + 7 + (e.data ? e.data.length : 0); return b; }
  // 0, or an error number.
  check(n, data) {
    if (data && data.length > LIMITS.fileBytes) return E.FBIG;
    if (!this.m.has(n) && this.m.size >= LIMITS.entries) return E.NOSPC;
    const old = this.m.get(n)?.data?.length ?? 0;
    if (data && this.size() - old + data.length > LIMITS.diskBytes) return E.NOSPC;
    return 0;
  }
  write(n, data, append = false) {
    if (!n) return E.ISDIR;
    const p = parentOf(n);
    if (!this.m.has(p)) return E.NOENT;
    if (!this.isDir(p)) return E.NOTDIR;
    const e = this.m.get(n);
    if (e?.dir) return E.ISDIR;
    if (append && e) { const b = new Uint8Array(e.data.length + data.length); b.set(e.data); b.set(data, e.data.length); data = b; }
    const err = this.check(n, data);
    if (err) return err;
    this.m.set(n, { data: data.slice ? data.slice() : new Uint8Array(data) });
    return 0;
  }
  mkdir(n, parents = false) {
    if (this.m.has(n)) return this.isDir(n) && parents ? 0 : E.EXIST;
    const p = parentOf(n);
    if (!this.m.has(p)) { if (!parents) return E.NOENT; const e = this.mkdir(p, true); if (e) return e; }
    if (!this.isDir(p)) return E.NOTDIR;
    const err = this.check(n, null);
    if (err) return err;
    this.m.set(n, { dir: true });
    return 0;
  }
  // Remove n (a directory only with `recursive`, or when empty with `dir`).
  remove(n, { recursive = false, dir = false } = {}) {
    if (!n) return E.INVAL;
    const e = this.m.get(n);
    if (!e) return E.NOENT;
    if (e.dir) {
      const kids = this.walk(n);
      if (!recursive && !dir) return E.ISDIR;
      if (kids.length && !recursive) return E.NOTEMPTY;
      for (const k of kids) this.m.delete(`${n}/${k}`);
    }
    this.m.delete(n);
    return 0;
  }
  toDisk() {
    const es = [];
    for (const [name, e] of this.m) if (name) es.push({ name, dir: !!e.dir, data: e.dir ? null : e.data });
    return writeDisk(es);
  }
}

// Write a file to a disk image: { err, disk }.
export function putFile(disk, path, data, append = false) {
  const fs = new Fs(disk);
  const err = fs.write(norm(path), data, append);
  return err ? { err, disk } : { err: 0, disk: fs.toDisk() };
}
