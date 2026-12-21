"""probe: checks each site in SITES (its env= file) with an outgoing
request, and keeps each result in the table Checks.

  POST /run   (Authorization: Bearer PROBE_KEY) check every site now

fetch=10 on its line lets each request make 10 outgoing requests, and a
redirect followed counts as one more. tail=alerts sends what it prints
to the tail function alerts, which raises an alert for each DOWN line.
"""

import sys
import time
from datetime import datetime, timezone

from wasi_http import HTTPError, fetch


def handle(request, env):
    if request.headers.get("authorization") != f"Bearer {env.PROBE_KEY}":
        return {"error": "probe takes calls from status only"}, 401
    sites = [s for s in env.get("SITES", "").split(",") if s]
    at = datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")
    results = []
    for site in sites:
        t0 = time.monotonic()
        try:
            res = fetch(site, headers={"user-agent": "lemmas-uptime/1"})
            results.append({"Site": site, "Up": res.ok, "Status": res.status_code, "Ms": ms_since(t0), "At": at})
        except HTTPError as e:
            # No answer at all: e.code says why (destination-not-found,
            # connection-refused, HTTP-request-denied past fetch=, ...).
            results.append({"Site": site, "Up": False, "Error": e.code, "Ms": ms_since(t0), "At": at})
    # One line each: the tail reads these.
    for r in results:
        if r["Up"]:
            print(f"UP {r['Site']} {r['Status']} {r['Ms']}ms")
        else:
            print(f"DOWN {r['Site']} {r.get('Status') or r.get('Error')}", file=sys.stderr)
    # Up to 10 records in one create.
    for i in range(0, len(results), 10):
        env.TABLES.Checks.create(results[i:i + 10])
    return {"checked": len(results), "down": sum(1 for r in results if not r["Up"]), "results": results}


def ms_since(t0):
    return round((time.monotonic() - t0) * 1000)
