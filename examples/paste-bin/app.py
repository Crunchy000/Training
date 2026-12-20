"""A paste bin: text goes to object storage, and a table keeps the index.

  GET  /                     a form, and the latest pastes
  POST /                     a paste from the form: 303 to it
  POST /api/pastes           a paste: the text as the body (any type), or
                             JSON {"text", "title"}; 201 with its id and a
                             token to delete it with
  GET  /api/pastes           the latest pastes (the index)
  GET  /ID                   the text itself
  GET  /ID/info              its record, and its object's size and ETag
  DELETE /ID?token=TOKEN     gone, object and record

Why both: a record suits what you list, filter and sort (titles, sizes,
times), and an object suits bytes, which can be megabytes. The object is
pastes/ID in the tenant's object storage; the record is in Pastes.
"""

import html
import re
import secrets
from datetime import datetime, timezone
from urllib.parse import parse_qs

from wasi_http import Response

MAX = 512 * 1024   # the gateway takes requests up to 1 MiB
ID = re.compile(r"[A-Za-z0-9]{8}")
ABC = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789"


def handle(request, env):
    parts = [p for p in request.path.split("/") if p]

    if not parts and request.method == "GET":
        return home(latest(env)), 200, {"content-type": "text/html; charset=utf-8"}
    if not parts and request.method == "POST":
        form = {k: v[0] for k, v in parse_qs(request.text()).items()}
        made = make(env, form.get("text", ""), form.get("title", ""))
        if "error" in made:
            return made, made.pop("status")
        return Response(b"", 303, {"location": f"/{made['id']}"})

    if parts == ["api", "pastes"]:
        if request.method == "GET":
            return {"pastes": [show(r) for r in latest(env)]}
        if request.method == "POST":
            if "json" in request.headers.get("content-type", ""):
                try:
                    body = request.json() or {}
                except ValueError:
                    body = {}
            else:
                body = {"text": request.text()}
            made = make(env, body.get("text", ""), body.get("title", ""))
            return (made, made.pop("status")) if "error" in made else (made, 201)

    pid, what = (parts + [None, None])[:2]
    if not ID.fullmatch(pid or ""):
        return {"error": "not found"}, 404
    record = record_of(env, pid)
    if not record:
        return {"error": f"no paste {pid}"}, 404

    if what is None and request.method == "GET":
        obj = env.OBJECTS.get(f"pastes/{pid}")
        if obj is None:
            return {"error": f"paste {pid} has no text"}, 404
        return obj.body, 200, {"content-type": "text/plain; charset=utf-8", "etag": f'"{obj.etag}"'}
    if what == "info" and request.method == "GET":
        head = env.OBJECTS.head(f"pastes/{pid}")   # its fields, not its bytes
        return {**show(record), "object": head and {"key": head.key, "size": head.size, "etag": head.etag, "uploaded": head.last_modified}}
    if what is None and request.method == "DELETE":
        if request.query.get("token") != record["fields"]["DeleteToken"]:
            return {"error": "that isn't this paste's token"}, 403
        env.OBJECTS.delete(f"pastes/{pid}")
        env.TABLES.Pastes.delete(record["id"])
        return Response(b"", 204)
    return {"error": "not found"}, 404


def make(env, text, title):
    text = str(text)
    if not text.strip():
        return {"error": "a paste needs some text", "status": 400}
    data = text.encode("utf-8")
    if len(data) > MAX:
        return {"error": f"a paste is at most {MAX // 1024} KiB", "status": 413}
    # A random id, and "only if there's no object there yet": if two pastes
    # ever drew the same id, the second put answers None and draws again.
    while True:
        pid = random_id(8)
        if env.OBJECTS.put(f"pastes/{pid}", data, content_type="text/plain; charset=utf-8", if_none_match="*"):
            break
    token = random_id(24)
    env.TABLES.Pastes.create({
        "Paste": pid, "Title": str(title)[:120] or first_line(text), "Size": len(data),
        "Lines": len(text.split("\n")), "DeleteToken": token,
        "Created": datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
    })
    return {"id": pid, "url": f"/{pid}", "size": len(data), "deleteToken": token}


def latest(env):
    return env.TABLES.Pastes.all(sort=[{"field": "Created", "direction": "desc"}], max_records=20,
                                 fields=["Paste", "Title", "Size", "Lines", "Created"])


def record_of(env, pid):
    found = env.TABLES.Pastes.all(filter={"Paste": pid}, max_records=1)
    return found[0] if found else None


def show(r):
    f = r["fields"]
    return {"id": f["Paste"], "title": f["Title"], "size": f["Size"], "lines": f["Lines"], "created": f["Created"]}


def first_line(text):
    return text.strip().split("\n")[0][:60]


def random_id(n):
    return "".join(secrets.choice(ABC) for _ in range(n))


def home(pastes):
    items = "".join(f'<li><a href="/{html.escape(p["fields"]["Paste"])}">{html.escape(p["fields"]["Title"])}</a> · {p["fields"]["Lines"]} lines</li>' for p in pastes)
    return f"""<!doctype html><html lang="en"><head><meta charset="utf-8"><title>Paste bin</title>
<style>body{{font:16px/1.5 system-ui,sans-serif;max-width:40rem;margin:0 auto;padding:1rem}}textarea{{width:100%;min-height:10rem;font:14px ui-monospace,monospace}}input{{width:100%}}form{{display:grid;gap:.5rem}}</style></head>
<body><h1>Paste bin</h1>
<form method="post" action="/"><input name="title" placeholder="Title (optional)"><textarea name="text" placeholder="Paste something" required></textarea><button>Paste</button></form>
<h2>Latest</h2><ul>{items or "<li>Nothing yet.</li>"}</ul></body></html>"""
