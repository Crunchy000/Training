// Run a WASI 0.1 program (python.wasm, ruby.wasm, qjs.wasm) on a disk.
//
// The WASI calls are answered by @bjorn3/browser_wasi_shim (bundled into
// wasi-shim.js by build.sh) over an in-memory copy of the disk: the
// program sees the disk as "/", its stdin is the bytes it is given, and
// what it writes to stdout and stderr is collected. When it ends, its
// files become the new disk, unless it trapped or went over the disk
// limits (vfs.js).
//
// A run is synchronous: a program that loops forever blocks its thread,
// so the page runs programs in Web Workers (kube/node.js) and terminates a
// worker whose program runs past its time limit.
import { WASI, File, Directory, OpenFile, PreopenDirectory, ConsoleStdout } from "./wasi-shim.js";
import { Fs, LIMITS } from "./vfs.js";

const enc = new TextEncoder();

// Disk -> the shim's tree, and back.
function toTree(fs) {
  const dirs = new Map([["", new Map()]]);
  const names = [...fs.m.keys()].filter(Boolean).sort((a, b) => a.split("/").length - b.split("/").length);
  for (const n of names) if (fs.isDir(n)) dirs.set(n, new Map());
  const build = (n) => {
    const m = dirs.get(n);
    for (const k of fs.list(n)) {
      const c = n ? `${n}/${k}` : k;
      m.set(k, fs.isDir(c) ? build(c) : new File(fs.read(c)));
    }
    return n ? new Directory(m) : m;
  };
  return build("");
}
function fromTree(root) {
  const fs = new Fs();
  const walk = (m, pre) => {
    for (const [k, v] of m) {
      const n = pre ? `${pre}/${k}` : k;
      if (v instanceof Directory) { fs.m.set(n, { dir: true }); walk(v.contents, n); } else fs.m.set(n, { data: v.data });
    }
  };
  walk(root, "");
  return fs;
}
function overLimits(fs) {
  if (fs.m.size > LIMITS.entries) return `more than ${LIMITS.entries} files and directories`;
  for (const [n, e] of fs.m) if (e.data && e.data.length > LIMITS.fileBytes) return `/${n} is over ${LIMITS.fileBytes >> 20} MiB`;
  if (fs.size() > LIMITS.diskBytes) return `over ${LIMITS.diskBytes >> 20} MiB in all`;
  return null;
}

// Sleep for poll_oneoff: Atomics.wait where SharedArrayBuffer exists
// (Node, workers in a cross-origin-isolated page), else a busy wait.
const sab = typeof SharedArrayBuffer === "function" ? new Int32Array(new SharedArrayBuffer(4)) : null;
function sleepMs(ms) {
  if (ms <= 0) return;
  if (sab) { try { Atomics.wait(sab, 0, 0, ms); return; } catch {} }
  for (const end = performance.now() + ms; performance.now() < end;);
}

// poll_oneoff with any number of subscriptions: fd ones are ready at once
// (stdin is a buffer, files are memory), clock ones wait for the earliest.
function pollOneoff(w) {
  return (inPtr, outPtr, n, neventsPtr) => {
    const mem = () => new DataView(w.inst.exports.memory.buffer);
    let v = mem();
    const subs = [];
    for (let i = 0; i < n; i++) {
      const o = inPtr + i * 48;
      const userdata = v.getBigUint64(o, true), tag = v.getUint8(o + 8);
      if (tag === 0) {
        const clock = v.getUint32(o + 16, true), timeout = v.getBigUint64(o + 24, true), flags = v.getUint16(o + 40, true);
        const now = clock === 0 ? BigInt(Date.now()) * 1000000n : BigInt(Math.round(performance.now() * 1e6));
        const wait = flags & 1 ? timeout - now : timeout;
        subs.push({ userdata, tag, ms: Number(wait > 0n ? wait : 0n) / 1e6 });
      } else subs.push({ userdata, tag, ms: 0 });
    }
    const fds = subs.filter((s) => s.tag !== 0);
    const ready = fds.length ? fds : subs.length ? [subs.reduce((a, b) => (b.ms < a.ms ? b : a))] : [];
    if (!fds.length && ready.length) sleepMs(ready[0].ms);
    v = mem();
    ready.forEach((s, i) => {
      const o = outPtr + i * 32;
      v.setBigUint64(o, s.userdata, true); v.setUint16(o + 8, 0, true); v.setUint8(o + 10, s.tag);
      if (s.tag !== 0) { v.setBigUint64(o + 16, 1n, true); v.setUint16(o + 24, 0, true); }
    });
    v.setUint32(neventsPtr, ready.length, true);
    return 0;
  };
}

// Run `module` with argv and env ({ K: V }) on `disk`, with `stdin`.
// Returns { code, stdout, stderr, disk, trapped }.
export async function runWasm(module, argv, { stdin = new Uint8Array(), disk = null, env = {} } = {}) {
  const out = [], err = [];
  const root = toTree(new Fs(disk));
  const fds = [
    new OpenFile(new File(stdin)),
    new ConsoleStdout((d) => out.push(d.slice())),
    new ConsoleStdout((d) => err.push(d.slice())),
    new PreopenDirectory("/", root),
  ];
  const w = new WASI(argv.map(String), Object.entries(env ?? {}).map(([k, v]) => `${k}=${v}`), fds, { debug: false });
  w.wasiImport.poll_oneoff = pollOneoff(w);
  const cat = (bs) => { const b = new Uint8Array(bs.reduce((a, x) => a + x.length, 0)); let o = 0; for (const x of bs) { b.set(x, o); o += x.length; } return b; };
  let code, trapped = false;
  try {
    const inst = await WebAssembly.instantiate(module, { wasi_snapshot_preview1: w.wasiImport });
    code = w.start(inst);
  } catch (e) {
    trapped = true; code = 134;
    err.push(enc.encode(`\n${argv[0]}: the program stopped (${e?.message ?? e})\n`));
  }
  if (trapped) return { code, stdout: cat(out), stderr: cat(err), disk, trapped };
  const fs = fromTree(root);
  const over = overLimits(fs);
  if (over) return { code: code || 1, stdout: cat(out), stderr: cat([...err, enc.encode(`${argv[0]}: disk full (${over}); its file changes were dropped\n`)]), disk };
  return { code, stdout: cat(out), stderr: cat(err), disk: fs.toDisk() };
}
