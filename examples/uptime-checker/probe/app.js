// probe: checks each site in SITES (its env= file) with an outgoing
// request, and keeps each result in the table Checks.
//
//   POST /run   (Authorization: Bearer PROBE_KEY) check every site now
//
// fetch=10 on its line lets each request make 10 outgoing requests, and
// a redirect followed counts as one more. tail=alerts sends what it logs
// to the tail function alerts, which raises an alert for each DOWN line.

export default {
  async fetch(request, env) {
    if (request.headers.get("authorization") !== `Bearer ${env.PROBE_KEY}`) {
      return Response.json({ error: "probe takes calls from status only" }, { status: 401 });
    }
    const sites = (env.SITES ?? "").split(",").filter(Boolean);
    const at = new Date().toISOString();
    const results = [];
    for (const site of sites) {
      const t0 = Date.now();
      try {
        const res = await fetch(site, { headers: { "user-agent": "lemmas-uptime/1" } });
        results.push({ Site: site, Up: res.ok, Status: res.status, Ms: Date.now() - t0, At: at });
      } catch (e) {
        // No answer at all: e.code says why (destination-not-found,
        // connection-refused, HTTP-request-denied past fetch=, ...).
        results.push({ Site: site, Up: false, Error: e.code ?? String(e), Ms: Date.now() - t0, At: at });
      }
    }
    // One line each: the tail reads these.
    for (const r of results) {
      if (r.Up) console.log(`UP ${r.Site} ${r.Status} ${r.Ms}ms`);
      else console.error(`DOWN ${r.Site} ${r.Status ?? r.Error}`);
    }
    // Up to 10 records in one create.
    for (let i = 0; i < results.length; i += 10) await env.TABLES.Checks.create(results.slice(i, i + 10));
    return Response.json({ checked: results.length, down: results.filter((r) => !r.Up).length, results });
  },
};
