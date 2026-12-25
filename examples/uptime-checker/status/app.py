"""status: the public page of the uptime checker.

  GET  /         each site: up or down now, its last response time, and
                 how many of its last 20 checks were up
  GET  /alerts   the latest alerts (the tail, alerts, writes them)
  POST /check    check every site now: a call to probe

It reads the shared database `uptime` (db=uptime on its line) and calls
probe (call=probe). Lab tells a function nothing about who called it, so
probe wants a key, which both have in their env= files.
"""

from wasi_http import call


def handle(request, env):
    if request.path == "/check" and request.method == "POST":
        res = call("probe", "/run", method="POST", headers={"authorization": f"Bearer {env.PROBE_KEY}"})
        return res.json(), res.status_code

    if request.path == "/alerts":
        alerts = env.TABLES.Alerts.all(sort=[{"field": "At", "direction": "desc"}], max_records=10)
        return [a["fields"] for a in alerts]

    if request.path == "/":
        sites = [s for s in env.get("SITES", "").split(",") if s]
        out = []
        for site in sites:
            last = env.TABLES.Checks.all(filter={"Site": {"=": site}}, sort=[{"field": "At", "direction": "desc"}], max_records=20)
            if not last:
                out.append({"site": site, "status": "not checked yet"})
                continue
            now = last[0]["fields"]
            out.append({
                "site": site,
                "status": "up" if now.get("Up") else "down",
                "code": now.get("Status"),
                "error": now.get("Error"),
                "ms": now.get("Ms"),
                "checked": now.get("At"),
                "uptime": f"{sum(1 for c in last if c['fields'].get('Up'))} of the last {len(last)}",
            })
        return {"sites": out, "try": ["POST /check", "GET /alerts"]}

    return {"error": "not found"}, 404
