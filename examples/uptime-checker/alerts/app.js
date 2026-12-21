// alerts: probe's tail function. Lemmas's tail task posts probe's log here
// in batches (POST /tail), each line with its time and grouped by run:
//
//   {"function": "probe", "dropped_lines": 0, "lost_bytes": 0, "events": [
//     {"run": 17, "outcome": "ok", "cpu_us": ..., "wall_us": ..., "error": null,
//      "logs": [{"time": "...", "offset": 5120, "core": false, "line": "DOWN https://... 503"}]}]}
//
// For each DOWN line, or a run that didn't end well, it keeps an alert in
// the table Alerts and posts it to ALERT_URL (a Slack or Discord webhook,
// say) with its own outgoing request (fetch=1). A tail can't be reached
// from the internet, and has no tail of its own.

export default {
  async fetch(request, env) {
    const batch = await request.json();
    const alerts = [];
    for (const ev of batch.events) {
      for (const l of ev.logs) {
        const m = /^DOWN (\S+) (.*)$/.exec(l.line);
        if (m) alerts.push({ Site: m[1], Problem: m[2], At: l.time, Run: ev.run });
      }
      if (ev.outcome && ev.outcome !== "ok") alerts.push({ Site: "(probe itself)", Problem: `the run ended: ${ev.outcome} ${ev.error ?? ""}`.trim(), At: new Date().toISOString(), Run: ev.run });
    }
    if (batch.dropped_lines) alerts.push({ Site: "(probe's log)", Problem: `${batch.dropped_lines} lines dropped`, At: new Date().toISOString() });
    if (!alerts.length) return new Response(null, { status: 204 });

    for (let i = 0; i < alerts.length; i += 10) await env.TABLES.Alerts.create(alerts.slice(i, i + 10));
    if (env.ALERT_URL) {
      const text = alerts.map((a) => `${a.Site} is down: ${a.Problem}`).join("\n");
      const res = await fetch(env.ALERT_URL, { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ text }) });
      // Anything but a 2xx and Lemmas counts the batch as dropped, and backs off.
      if (!res.ok) return new Response(`the webhook answered ${res.status}`, { status: 502 });
    }
    return new Response(null, { status: 204 });
  },
};
