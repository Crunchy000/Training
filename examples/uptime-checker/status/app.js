// status: the public page of the uptime checker.
//
//   GET  /         each site: up or down now, its last response time, and
//                  how many of its last 20 checks were up
//   GET  /alerts   the latest alerts (the tail, alerts, writes them)
//   POST /check    check every site now: a call to probe
//
// It reads the shared database `uptime` (db=uptime on its line) and calls
// probe (call=probe). Lab tells a function nothing about who called it, so
// probe wants a key, which both have in their env= files.

export default {
  async fetch(request, env) {
    const url = new URL(request.url);

    if (url.pathname === "/check" && request.method === "POST") {
      const res = await call("probe", "/run", { method: "POST", headers: { authorization: `Bearer ${env.PROBE_KEY}` } });
      return Response.json(await res.json(), { status: res.status });
    }

    if (url.pathname === "/alerts") {
      const alerts = await env.TABLES.Alerts.select({ sort: [{ field: "At", direction: "desc" }], maxRecords: 10 }).all();
      return Response.json(alerts.map((a) => a.fields));
    }

    if (url.pathname === "/") {
      const sites = (env.SITES ?? "").split(",").filter(Boolean);
      const out = [];
      for (const site of sites) {
        const last = await env.TABLES.Checks.select({ filter: { Site: { "=": site } }, sort: [{ field: "At", direction: "desc" }], maxRecords: 20 }).all();
        if (!last.length) { out.push({ site, status: "not checked yet" }); continue; }
        const now = last[0].fields;
        out.push({
          site,
          status: now.Up ? "up" : "down",
          code: now.Status ?? null,
          error: now.Error ?? null,
          ms: now.Ms,
          checked: now.At,
          uptime: `${last.filter((c) => c.fields.Up).length} of the last ${last.length}`,
        });
      }
      return Response.json({ sites: out, try: ["POST /check", "GET /alerts"] });
    }

    return Response.json({ error: "not found" }, { status: 404 });
  },
};
