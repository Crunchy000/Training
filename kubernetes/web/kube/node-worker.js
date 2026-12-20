// The worker side of `workerNode` (node.js): one lab cluster node. Holds
// the compiled programs posted to it and runs commands; many run at once
// (each WASI program runs to its end in one go, so in practice one after
// another), each replying when it ends.
import { makeHost } from "../host.js";

const modules = {};
const host = makeHost((name) => {
  if (!modules[name]) throw new Error(`${name} was not loaded on this node`);
  return modules[name];
});
onmessage = async ({ data: m }) => {
  try {
    if (m.op === "program") {
      modules[m.name] = m.module instanceof WebAssembly.Module ? m.module : await WebAssembly.compile(m.module);
      postMessage({ id: m.id, r: true });
    } else if (m.op === "run") {
      host.run(m.argv, { stdin: m.stdin, disk: m.disk, env: m.env })
        .then((r) => postMessage({ id: m.id, r }), (e) => postMessage({ id: m.id, err: String(e && e.message || e) }));
    }
  } catch (e) {
    postMessage({ id: m.id, err: String(e && e.message || e) });
  }
};
