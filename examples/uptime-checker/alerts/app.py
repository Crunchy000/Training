"""alerts: probe's tail function. Lemmas's tail task posts probe's log here
in batches (POST /tail), each line with its time and grouped by run:

  {"function": "probe", "dropped_lines": 0, "lost_bytes": 0, "events": [
    {"run": 17, "outcome": "ok", "cpu_us": ..., "wall_us": ..., "error": null,
     "logs": [{"time": "...", "offset": 5120, "core": false, "line": "DOWN https://... 503"}]}]}

For each DOWN line, or a run that didn't end well, it keeps an alert in
the table Alerts and posts it to ALERT_URL (a Slack or Discord webhook,
say) with its own outgoing request (fetch=1). A tail can't be reached
from the internet, and has no tail of its own.
"""

import re
from datetime import datetime, timezone

from wasi_http import Response, fetch

DOWN = re.compile(r"DOWN (\S+) (.*)")


def handle(request, env):
    batch = request.json()
    now = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    alerts = []
    for ev in batch["events"]:
        for line in ev["logs"]:
            m = DOWN.fullmatch(line["line"])
            if m:
                alerts.append({"Site": m[1], "Problem": m[2], "At": line["time"], "Run": ev["run"]})
        if ev.get("outcome") not in (None, "ok"):
            alerts.append({"Site": "(probe itself)", "Problem": f"the run ended: {ev['outcome']} {ev.get('error') or ''}".strip(), "At": now, "Run": ev["run"]})
    if batch.get("dropped_lines"):
        alerts.append({"Site": "(probe's log)", "Problem": f"{batch['dropped_lines']} lines dropped", "At": now})
    if not alerts:
        return Response(b"", 204)

    for i in range(0, len(alerts), 10):
        env.TABLES.Alerts.create(alerts[i:i + 10])
    if env.get("ALERT_URL"):
        text = "\n".join(f"{a['Site']} is down: {a['Problem']}" for a in alerts)
        res = fetch(env.ALERT_URL, method="POST", body={"text": text})
        # Anything but a 2xx and Lemmas counts the batch as dropped, and backs off.
        if not res.ok:
            return f"the webhook answered {res.status_code}", 502
    return Response(b"", 204)
