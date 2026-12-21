"""A table explorer: HTML pages to look through a database's tables, and
to make, change and delete records. Point it at another function's
database (db=blog on its line) to see what that app keeps.

  GET  /                        the tables (EXPLORE in its environment), and a box to open any
  GET  /t?name=TABLE            303 to /t/TABLE (the box)
  GET  /t/TABLE                 a page of records: ?filter=JSON, ?sort=FIELD&dir=desc, ?offset=
  POST /t/TABLE                 a new record, from a form's fields JSON: 303 to it
  GET  /t/TABLE/ID              one record, as JSON in a form to change it
  POST /t/TABLE/ID              save (replace its fields) or delete it: 303 back
  POST /seed                    Authors and Books to look at, if there are none

Every page wants Basic credentials: ADMIN_USER and ADMIN_PASSWORD from
the function's environment (its env= file). Lemmas has no call that lists a
database's tables, so EXPLORE names them ("Books,Authors"); any other
can be opened by name.
"""

import base64
import hmac
import json
from html import escape
from urllib.parse import parse_qs, quote, unquote, urlencode

from lemmas_db import DbError
from wasi_http import Response

PAGE = 20
HTML = {"content-type": "text/html; charset=utf-8"}


def handle(request, env):
    denied = admin(request, env)
    if denied:
        return denied
    parts = [unquote(p) for p in request.path.split("/") if p]
    q = request.query
    try:
        if not parts:
            return home(tables_of(env)), 200, HTML
        if parts == ["seed"] and request.method == "POST":
            return seed(env)
        if parts == ["t"] and q.get("name"):
            return back(table_url(q["name"]))
        if parts[0] == "t" and len(parts) in (2, 3):
            name = parts[1]
            table = env.TABLES[name]
            form = {k: v[0] for k, v in parse_qs(request.text()).items()} if request.method == "POST" else {}
            if len(parts) == 2 and request.method == "GET":
                return browse(table, name, q), 200, HTML
            if len(parts) == 2 and request.method == "POST":
                fields = fields_from(form.get("fields"))
                if isinstance(fields, str):
                    return page("Not saved", f'<p class="bad">{escape(fields)}</p><p><a href="{table_url(name)}">Back to {escape(name)}</a></p>'), 400, HTML
                made = table.create(fields)
                return back(f"{table_url(name)}/{quote(made['id'])}")
            if len(parts) == 3 and request.method == "GET":
                return one(name, table.find(parts[2])), 200, HTML
            if len(parts) == 3 and request.method == "POST":
                rid = parts[2]
                if form.get("action") == "delete":
                    table.delete(rid)
                    return back(table_url(name))
                fields = fields_from(form.get("fields"))
                if isinstance(fields, str):
                    return page("Not saved", f'<p class="bad">{escape(fields)}</p><p><a href="{table_url(name)}/{quote(rid)}">Back to the record</a></p>'), 400, HTML
                # replace: the fields in the form are all the record keeps, so
                # a field taken out of the JSON is emptied.
                table.replace(rid, fields)
                return back(f"{table_url(name)}/{quote(rid)}")
        return page("Not found", f'<p>Nothing at {escape(request.path)}. <a href="/">The tables</a></p>'), 404, HTML
    except DbError as err:
        # The db task's codes say what went wrong: a filter it can't read
        # is LEMMAS_INVALID, a record that isn't there LEMMAS_NOT_FOUND.
        to = f'<a href="{table_url(parts[1])}">Back to {escape(parts[1])}</a>' if len(parts) > 1 else '<a href="/">The tables</a>'
        if err.code in ("LEMMAS_INVALID", "LEMMAS_TYPE"):
            return page("Refused", f'<p class="bad">{escape(str(err))}</p><p>{to}</p>'), 400, HTML
        if err.code == "LEMMAS_NOT_FOUND":
            return page("Not found", f"<p>{escape(str(err))}</p><p>{to}</p>"), 404, HTML
        raise


# ---- the pages ----------------------------------------------------------------


def tables_of(env):
    """The tables EXPLORE names, each with how many records it has: up to
    100 are counted (one page of ids), past that it says "100+"."""
    names = [n.strip() for n in (env.get("EXPLORE") or "").split(",") if n.strip()]
    out = []
    for name in names:
        p = env.TABLES[name].select(fields=[], page_size=100)
        out.append((name, "100+" if p.get("offset") else str(len(p["records"]))))
    return out


def home(tables):
    rows = "".join(f'<tr><td><a href="{table_url(n)}">{escape(n)}</a></td><td>{c}</td></tr>' for n, c in tables)
    return page("Tables", f"""
<table><tr><th>Table</th><th>Records</th></tr>{rows or '<tr><td colspan="2">EXPLORE names none: set it in the function&#39;s environment, such as EXPLORE=Books,Authors</td></tr>'}</table>
<form method="get" action="/t">
  <label>Open a table by name <input name="name" required maxlength="64"></label> <button>Open</button>
</form>
<form method="post" action="/seed"><button>Seed Authors and Books</button> <span class="muted">(if Books is empty)</span></form>""")


def browse(table, name, q):
    """A page of records. Unsorted, records come in the order they were
    made; the next page starts after the last one shown (the offset the db
    task answers), so a record made meanwhile is neither shown twice nor
    missed."""
    filter_text, sort = q.get("filter", ""), q.get("sort", "")
    direction = "desc" if q.get("dir") == "desc" else "asc"
    kw = {"page_size": PAGE, "offset": q.get("offset") or None}
    if filter_text.strip():
        try:
            kw["filter"] = json.loads(filter_text)
        except ValueError:
            raise DbError(f"the filter isn't JSON: {filter_text}", "refused", code="LEMMAS_INVALID")
    if sort:
        kw["sort"] = [{"field": sort, "direction": direction}]
    p = table.select(**kw)
    records, offset = p["records"], p.get("offset")

    # The columns: every field these records have, in the order first seen.
    cols = list(dict.fromkeys(([sort] if sort else []) + [k for r in records for k in r["fields"]]))
    keep = {"filter": filter_text} if filter_text else {}

    def link(**more):
        return f"{table_url(name)}?{urlencode({**keep, **({'sort': sort, 'dir': direction} if sort else {}), **more})}"

    def header(c):
        nxt = "desc" if c == sort and direction == "asc" else "asc"
        mark = (" ▲" if direction == "asc" else " ▼") if c == sort else ""
        return f'<th><a href="{escape(table_url(name) + "?" + urlencode({**keep, "sort": c, "dir": nxt}))}">{escape(c)}{mark}</a></th>'

    rows = "".join(
        f'<tr><td><a href="{table_url(name)}/{quote(r["id"])}"><code>{escape(r["id"])}</code></a></td>'
        + "".join(f"<td>{cell(r['fields'].get(c))}</td>" for c in cols) + "</tr>"
        for r in records)
    n = int(q.get("n", "0") or 0)
    shown = f"{n + 1} to {n + len(records)}" if records else "none"
    first = f'<a href="{escape(link())}">First page</a>' if n else ""
    nxt = f'<a href="{escape(link(offset=offset, n=n + len(records)))}">Next page</a>' if offset else ""
    hidden = f'<input type="hidden" name="sort" value="{escape(sort)}"><input type="hidden" name="dir" value="{direction}">' if sort else ""
    return page(name, f"""
<p><a href="/">All tables</a></p>
<form method="get" action="{table_url(name)}" class="row">
  <input name="filter" value="{escape(filter_text)}" placeholder='a filter, as JSON: {{"Year": {{">": 1970}}}}' size="40">
  {hidden}
  <button>Filter</button> <a href="{table_url(name)}">clear</a>
</form>
<div class="wrap"><table><tr><th>id</th>{''.join(header(c) for c in cols)}</tr>{rows or f'<tr><td>No records{" match" if filter_text else ""}.</td></tr>'}</table></div>
<p class="muted">Records {shown}. {first} {nxt}</p>
<h2>New record</h2>
<form method="post" action="{table_url(name)}">
  <textarea name="fields" required placeholder='{{"Title": "Kindred", "Year": 1979}}'></textarea>
  <button>Create</button>
</form>""")


def one(name, r):
    at = f"{table_url(name)}/{quote(r['id'])}"
    return page(f"{name} / {r['id']}", f"""
<p><a href="{table_url(name)}">Back to {escape(name)}</a> · made {escape(r['createdTime'])}</p>
<form method="post" action="{at}">
  <textarea name="fields" required>{escape(json.dumps(r['fields'], indent=2, ensure_ascii=False))}</textarea>
  <button name="action" value="save">Save</button>
  <span class="muted">The fields here are all it keeps: take one out to empty it.</span>
</form>
<form method="post" action="{at}">
  <label><input type="checkbox" required> I mean it</label>
  <button name="action" value="delete">Delete this record</button>
</form>""")


def seed(env):
    if env.TABLES.Books.select(max_records=1)["records"]:
        return {"seeded": 0, "note": "Books has records already"}
    authors = env.TABLES.Authors.create([
        {"Name": "Ursula K. Le Guin", "Born": 1929, "Country": "US"},
        {"Name": "Octavia E. Butler", "Born": 1947, "Country": "US"},
        {"Name": "Stanisław Lem", "Born": 1921, "Country": "PL"},
    ])
    books = env.TABLES.Books.create([
        {"Title": "The Dispossessed", "Author": "Ursula K. Le Guin", "Year": 1974, "Tags": ["utopia", "physics"], "Rating": 5},
        {"Title": "The Left Hand of Darkness", "Author": "Ursula K. Le Guin", "Year": 1969, "Tags": ["gender"], "Rating": 5},
        {"Title": "A Wizard of Earthsea", "Author": "Ursula K. Le Guin", "Year": 1968, "Tags": ["magic"], "Rating": 4},
        {"Title": "Parable of the Sower", "Author": "Octavia E. Butler", "Year": 1993, "Tags": ["climate"], "Rating": 5},
        {"Title": "Solaris", "Author": "Stanisław Lem", "Year": 1961, "Tags": ["contact"], "Rating": 4},
        {"Title": "The Cyberiad", "Author": "Stanisław Lem", "Year": 1965, "Tags": ["robots", "humour"]},
    ])
    return {"seeded": len(authors) + len(books)}, 201


# ---- helpers --------------------------------------------------------------------


def table_url(name):
    return "/t/" + quote(name, safe="")


def back(to):
    return Response(b"", 303, {"location": to})


def cell(v):
    """A value as a cell: text as it is, anything else as JSON, cut at 80."""
    if v is None:
        return ""
    s = v if isinstance(v, str) else json.dumps(v, ensure_ascii=False)
    return escape(s[:79] + "…" if len(s) > 80 else s)


def fields_from(text):
    """A form's fields JSON: a dict, or what is wrong with it (a str)."""
    try:
        f = json.loads(text or "")
    except ValueError as e:
        return f"the fields aren't JSON: {e}"
    if not isinstance(f, dict):
        return 'the fields are a JSON object, such as {"Title": "Kindred"}'
    return f


def admin(request, env):
    """Basic credentials, against ADMIN_USER and ADMIN_PASSWORD.
    compare_digest takes as long whatever the guess, so the time an answer
    takes says nothing about how much of a guess was right."""
    user, password = env.get("ADMIN_USER"), env.get("ADMIN_PASSWORD")
    if not user or not password:
        return "the explorer is off: set ADMIN_USER and ADMIN_PASSWORD in the function's env= file", 503
    kind, _, token = (request.headers.get("authorization") or "").partition(" ")
    try:
        given = base64.b64decode(token.strip(), validate=True) if kind.lower() == "basic" else b""
    except ValueError:
        given = b""
    if given and hmac.compare_digest(given, f"{user}:{password}".encode()):
        return None
    return "Unauthorized", 401, {"WWW-Authenticate": 'Basic realm="table explorer"'}


def page(title, body):
    return f"""<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{escape(title)} · table explorer</title>
<style>{CSS}</style></head><body><header><a href="/">Table explorer</a></header><main><h1>{escape(title)}</h1>{body}</main></body></html>"""


CSS = """body{font:15px/1.5 system-ui,sans-serif;margin:0 auto;padding:1rem;max-width:72rem;color:#222}
header{border-bottom:1px solid #ddd;padding-bottom:.4rem;font-weight:700}header a{color:inherit;text-decoration:none}
table{border-collapse:collapse;margin:.8rem 0;width:100%}th,td{border:1px solid #ddd;padding:.25rem .5rem;text-align:left;vertical-align:top}
th{background:#f4f4f4}th a{color:inherit}a{color:#0a58ca}code{font-size:.85em}.muted{color:#666}.bad{color:#b00020}
.wrap{overflow-x:auto}td{max-width:24rem}form{margin:.6rem 0}.row{display:flex;gap:.5rem;align-items:center}textarea{display:block;width:100%;min-height:9rem;font:13px ui-monospace,monospace;margin-bottom:.4rem}
input,button,textarea{font-size:inherit;padding:.3rem}"""
