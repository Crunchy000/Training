// Runs one program for the playground: the script is written to an empty
// disk as /main.<ext> and run by the interpreter (../kubernetes/wasi.js).
// The page terminates this worker if a run goes past its time limit.
import { runWasm } from "../kubernetes/wasi.js";
import { putFile } from "../kubernetes/vfs.js";

const modules = {};
onmessage = async ({ data: m }) => {
  try {
    if (m.op === "program") { modules[m.name] = m.bundle; postMessage({ id: m.id, r: true }); return; }
    const { disk } = putFile(null, m.file, new TextEncoder().encode(m.code));
    const { module, mounts } = modules[m.name];
    const r = await runWasm(module, m.argv, { stdin: new TextEncoder().encode(m.stdin ?? ""), disk, mounts, env: { HOME: "/", PYTHONUNBUFFERED: "1" } });
    postMessage({ id: m.id, r: { code: r.code, stdout: r.stdout, stderr: r.stderr } });
  } catch (e) {
    postMessage({ id: m.id, err: String(e?.message ?? e) });
  }
};
