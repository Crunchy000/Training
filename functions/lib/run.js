// Run a JavaScript function for one request, as Lab's jsrt does: the
// default export of /app/app.js is a Workers-style handler,
// fetch(request, env, ctx), and its Response is the answer.
//
// The course's simulation gives the request on stdin (JSON) and takes the
// response from the device /dev/lab/respond. A handler that throws is a
// 500, with the error in the log.
/* global std */
import { makeEnv, b64, unb64, DurableObjectState } from "/lab/prelude.js";

const r = JSON.parse(std.in.readAsString());
const env = makeEnv(r.objects ?? []);
function respond(res) {
  const f = std.open("/dev/lab/respond", "w");
  f.puts(JSON.stringify({ status: res.status, headers: [...res.headers], body: b64(res.body ?? new Uint8Array()) }));
  f.close();
}

// A durable object's method (a PROTOTYPE): the class named on the line,
// made with the object's state, and the method called; its result goes
// back to the caller as JSON.
if (r.rpc) {
  const { cls, name, method, args, db } = r.rpc;
  let out;
  try {
    const mod = await import("/app/app.js");
    const C = mod[cls];
    if (typeof C !== "function") throw new TypeError(`app.js exports no class ${cls} (do=...:${cls} on the line)`);
    const obj = new C(new DurableObjectState(name, db), env);
    if (method === "constructor" || method.startsWith("_") || typeof obj[method] !== "function") throw new TypeError(`${cls} has no method ${method}`);
    const v = await obj[method](...args);
    out = { result: v === undefined ? null : JSON.parse(JSON.stringify(v)) };
  } catch (e) {
    console.error(`Uncaught ${e?.name ?? "Error"}: ${e?.message ?? e}`);
    out = { error: `${e?.name ?? "Error"}: ${e?.message ?? e}`, code: e?.code ?? "LAB_DO_FAILED" };
  }
  respond(new Response(JSON.stringify(out), { status: out.error ? 500 : 200 }));
  std.exit(0);
}

const request = new Request(`http://${r.headers.find(([k]) => k === "host")?.[1] ?? "localhost"}${r.path}`, {
  method: r.method,
  headers: r.headers,
  body: r.method === "GET" || r.method === "HEAD" ? null : unb64(r.body),
});
const waits = [];
const ctx = { waitUntil(p) { waits.push(p); }, passThroughOnException() {} };

let res;
try {
  const mod = await import("/app/app.js");
  const handler = mod.default;
  if (!handler || typeof handler.fetch !== "function") throw new TypeError("app.js has no default export with a fetch(request, env, ctx) method");
  res = await handler.fetch(request, env, ctx);
  if (!(res instanceof Response)) throw new TypeError(`fetch() gave ${res === undefined ? "nothing" : typeof res}, not a Response`);
} catch (e) {
  console.error(`Uncaught ${e?.name ?? "Error"}: ${e?.message ?? e}`);
  if (e?.stack) std.err.puts(String(e.stack).split("\n").filter((l) => !l.includes("/lab/")).join("\n") + "\n");
  res = new Response("Internal Server Error\n", { status: 500, headers: { "content-type": "text/plain; charset=utf-8" } });
}
respond(res);
await Promise.allSettled(waits);
