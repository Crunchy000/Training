// Running commands. A command is either one of the WASI programs
// (python, ruby, qjs: real interpreters compiled to WebAssembly, see
// wasi.js) or one of the JavaScript coreutils (coreutils.js). Both work on
// a disk image (vfs.js) that the caller passes in and gets back.
//
//   makeHost(bundles).run(argv, { stdin, disk, env }) -> { code, stdout, stderr, disk, trapped }
//   makeHost(bundles).put(disk, path, data, append)   -> { err, disk }
//
// `bundles(name)` returns (a promise of) the compiled WebAssembly.Module
// for "python", "ruby" or "qjs". Programs run in the caller's thread; the
// page runs them in Web Workers (kube/node.js) so a time limit can stop one.
import { runWasm } from "./wasi.js";
import { runApplet, APPLETS } from "./coreutils.js";
import { putFile } from "./vfs.js";
import { makeShell } from "./shell.js";

const enc = new TextEncoder();
export const PROGRAMS = { python: "python.wasm", ruby: "ruby.wasm", qjs: "qjs.wasm" };
export { APPLETS };

// The program a command name runs: "python", "ruby", "qjs", "coreutils" or null.
export function programOf(cmd) {
  const b = String(cmd).split("/").pop();
  if (/^python(3(\.\d+)?)?$/.test(b)) return "python";
  if (b === "ruby") return "ruby";
  if (b === "qjs" || b === "quickjs") return "qjs";
  if (APPLETS.includes(b)) return "coreutils";
  return null;
}

export function makeHost(bundles) {
  return {
    async run(argv, { stdin = new Uint8Array(), disk = null, env = null } = {}) {
      const prog = programOf(argv[0]);
      try {
        if (prog === "coreutils" || !prog) return await runApplet(argv, { stdin, disk, env: env ?? {} });
        const mod = await bundles(prog);
        return await runWasm(mod, argv, { stdin, disk, env: env ?? {} });
      } catch (e) {
        return { code: 134, stdout: new Uint8Array(), stderr: enc.encode(`${argv[0]}: ${e?.message ?? e}\n`), trapped: true, disk };
      }
    },
    async put(disk, path, data, append = false) { return putFile(disk, path, data, append); },
  };
}

// A command runner holding one disk across commands (the terminal, tests):
// over a node (kube/node.js) or a host.
export function makeTasks(node) {
  const self = {
    disk: null,
    // `opts`: { env } for the command (optional).
    async exec(argv, stdin = new Uint8Array(), limits = { timeMs: 10_000 }, { env = null } = {}) {
      const r = await node.run(programOf(argv[0]) ?? "coreutils", argv, { stdin, disk: self.disk, env, limits });
      if (!r.trapped) self.disk = r.disk;
      return r;
    },
    async put(path, data, append) {
      const r = await node.put(self.disk, path, data, append);
      self.disk = r.disk;
      return r.err;
    },
  };
  self.run = makeShell(self.exec, self.put).run;
  return self;
}
