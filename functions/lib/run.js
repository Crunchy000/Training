// Run a JavaScript function for one request, as Lab's jsrt does: the
// default export of /app/app.js is a Workers-style handler,
// fetch(request, env, ctx), and its Response is the answer. An
// automation's event (a POST with Lemmas-Event) goes to its
// automation(event, env, ctx) if it has one, checked first (eventOf), as
// jsrt does.
//
// The course's simulation gives the request on stdin (JSON) and takes the
// response from the device /dev/lab/respond. A handler that throws is a
// 500, with the error in the log.
/* global std */
import { makeEnv, b64, unb64, eventOf } from "/lab/prelude.js";

const r = JSON.parse(std.in.readAsString());
const env = makeEnv();
function respond(res) {
  const f = std.open("/dev/lab/respond", "w");
  f.puts(JSON.stringify({ status: res.status, headers: [...res.headers], body: b64(res.body ?? new Uint8Array()) }));
  f.close();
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
  if (handler && typeof handler.automation === "function" && request.method === "POST" && request.headers.has("lemmas-event")) {
    const ev = await eventOf(request);
    if (ev === null) res = new Response("not an event of this function's databases\n", { status: 403 });
    else {
      const r = await handler.automation(ev, env, ctx);
      res = r instanceof Response ? r : new Response(null, { status: 204 });
    }
  } else if (handler && typeof handler.automation === "function" && typeof handler.fetch !== "function") {
    res = new Response("this function takes only its automations' events\n", { status: 404 });
  } else {
    if (!handler || typeof handler.fetch !== "function") throw new TypeError("app.js has no default export with a fetch(request, env, ctx) method");
    res = await handler.fetch(request, env, ctx);
  }
  if (!(res instanceof Response)) throw new TypeError(`fetch() gave ${res === undefined ? "nothing" : typeof res}, not a Response`);
} catch (e) {
  console.error(`Uncaught ${e?.name ?? "Error"}: ${e?.message ?? e}`);
  if (e?.stack) std.err.puts(String(e.stack).split("\n").filter((l) => !l.includes("/lab/")).join("\n") + "\n");
  res = new Response("Internal Server Error\n", { status: 500, headers: { "content-type": "text/plain; charset=utf-8" } });
}
respond(res);
await Promise.allSettled(waits);
