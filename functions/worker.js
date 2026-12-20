// The functions course's platform (platform.js) in a worker: the page
// sends the interpreters, the databases kept from before, each lesson's
// functions and the browser's requests. The page terminates the worker if
// a request runs too long (an endless loop), and starts a new one with
// the databases as they were last saved.
import { makePlatform } from "./platform.js";
import initSqlJs from "../kubernetes/sqlite.js";

const V = new URL(import.meta.url).search;
const LIB = ["run.py", "wasi_http.py", "lab_db.py", "run.js", "prelude.js"];
let platform = null;

async function init({ programs, saved }) {
  const sqlWasm = new URL("../kubernetes/" + "sqlite.wasm", import.meta.url).href;
  // Lab's native document store (docstore/), for tables, singletons and documents.
  const storeWasm = new URL("./" + "docstore.wasm", import.meta.url).href;
  const [SQL, docstore, ...texts] = await Promise.all([
    initSqlJs({ locateFile: () => sqlWasm }),
    WebAssembly.compileStreaming(fetch(storeWasm)),
    ...LIB.map(async (f) => { const r = await fetch(new URL(`./lib/${f}${V}`, import.meta.url)); if (!r.ok) throw new Error(`lib/${f}: ${r.status}`); return r.text(); }),
  ]);
  platform = makePlatform({ programs: { ...programs, docstore }, SQL, lib: Object.fromEntries(LIB.map((f, i) => [f, texts[i]])), saved });
}

onmessage = async ({ data: m }) => {
  try {
    let r;
    if (m.op === "init") r = await init(m);
    else if (m.op === "deploy") r = platform.deploy(m.tenant, m.fns);
    else if (m.op === "request") r = platform.request(m.req);
    else if (m.op === "inspect") r = platform.inspect();
    else if (m.op === "reset") r = platform.reset();
    postMessage({ id: m.id, r });
  } catch (e) {
    postMessage({ id: m.id, err: String(e?.message ?? e) });
  }
};
