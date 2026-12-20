// A node of the lab cluster: where its containers' commands run. In the
// page each node is a Web Worker (node-worker.js), so a command that runs
// past its time limit is stopped by terminating the worker; `inlineNode`
// runs the same in this thread (Node tests).
//
//   node.run(program, argv, { stdin, disk, env, limits }) -> { code, stdout, stderr, disk, trapped }
//   node.put(disk, path, data, append) -> { err, disk }
//
// `bundles(name)` returns a program ("python", "ruby", "qjs") as
// ../host.js's loadProgram makes it, fetched and compiled once per page. The
// coreutils need none: they are JavaScript (../coreutils.js).
import { makeHost } from "../host.js";
import { putFile } from "../vfs.js";

const enc = new TextEncoder();
const LAMBDA = { timeMs: 10_000 };

export function inlineNode(name, bundles) {
  const host = makeHost(bundles);
  return {
    name,
    run(program, argv, { stdin = new Uint8Array(), disk = null, env = null } = {}) {
      return host.run(argv, { stdin, disk, env });
    },
    async put(disk, path, data, append = false) { return putFile(disk, path, data, append); },
    terminate() {},
  };
}

// The same in a Web Worker (`node-worker.js`). A command still running
// `graceMs` past its time limit is stopped by terminating the worker; the
// node's other in-flight commands fail with it and the next one starts a
// fresh worker. A service (`limits.service`) has no time limit.
export function workerNode(name, bundles, { graceMs = 1000, onRestart = () => {} } = {}) {
  let worker = null, seq = 0, loaded = new Map();
  const pending = new Map();
  function start() {
    worker = new Worker(new URL("./node-worker.js", import.meta.url), { type: "module" });
    loaded = new Map();
    worker.onmessage = ({ data: m }) => {
      const p = pending.get(m.id);
      if (!p) return;
      pending.delete(m.id);
      if (m.err) p.rej(new Error(m.err)); else p.res(m.r);
    };
    worker.onerror = (e) => { for (const p of pending.values()) p.rej(new Error(e.message || "node worker failed")); pending.clear(); };
  }
  function call(msg) {
    const id = ++seq;
    return new Promise((res, rej) => { pending.set(id, { res, rej }); worker.postMessage({ ...msg, id }); });
  }
  function kill() {
    worker.terminate();
    for (const p of pending.values()) p.rej(new Error("killed"));
    pending.clear();
    worker = null;
    onRestart(name);
  }
  // Post the program's compiled module to the worker, once per worker.
  async function ensure(program) {
    if (!worker) start();
    if (program === "coreutils" || !program) return;
    if (!loaded.has(program)) loaded.set(program, bundles(program).then((bundle) => call({ op: "program", name: program, bundle })));
    await loaded.get(program);
  }
  async function send(program, msg, timeMs) {
    try { await ensure(program); } catch (e) {
      return { code: 127, stdout: new Uint8Array(), stderr: enc.encode(`${msg.argv?.[0] ?? program}: could not load (${e.message})\n`), trapped: true, disk: msg.disk };
    }
    let timer;
    const timeout = Number.isFinite(timeMs) ? new Promise((res) => { timer = setTimeout(() => res(null), timeMs + graceMs); }) : new Promise(() => {});
    let r;
    try { r = await Promise.race([call(msg), timeout]); } catch (e) {
      return { code: 137, stdout: new Uint8Array(), stderr: enc.encode(`the node's worker stopped (${e.message})\n`), trapped: true, disk: msg.disk };
    } finally { clearTimeout(timer); }
    if (r === null) {
      kill();
      return { code: 137, stdout: new Uint8Array(), stderr: enc.encode(`the command ran past its time limit (${timeMs} ms) and its node's worker was restarted\n`), trapped: true, disk: msg.disk, killed: true };
    }
    return r;
  }
  start();
  return {
    name,
    run(program, argv, { stdin = new Uint8Array(), disk = null, env = null, limits = LAMBDA } = {}) {
      return send(program, { op: "run", argv, stdin, disk, env }, limits.service ? Infinity : limits.timeMs ?? LAMBDA.timeMs);
    },
    async put(disk, path, data, append = false) { return putFile(disk, path, data, append); },
    terminate() { if (worker) { worker.terminate(); worker = null; for (const p of pending.values()) p.rej(new Error("node stopped")); pending.clear(); } },
  };
}
