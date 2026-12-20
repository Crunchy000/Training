"""A link shortener. A short link is a record in the table Links:
{ Slug, Url, Clicks }.

  POST /api/links {"url", "slug"?}   make one (no slug: one is made up)
  GET  /api/links                    every link, the most clicked first
  GET  /api/links/SLUG               one link
  GET  /SLUG                         a 302 to its Url, counting the click

Tables have no unique indexes yet, so a slug is claimed with a singleton
first: calls on one singleton run one at a time, so only one claim of a
name can ever win.
"""

import re
from urllib.parse import urlsplit

from wasi_http import Response

SLUG = re.compile(r"[a-z0-9-]{1,40}")
DIGITS = "0123456789abcdefghijklmnopqrstuvwxyz"


def handle(request, env):
    links = env.TABLES.Links
    parts = [p for p in request.path.split("/") if p]

    if parts[:2] == ["api", "links"]:
        if len(parts) == 2 and request.method == "POST":
            try:
                body = request.json() or {}
            except ValueError:
                body = {}
            return make(env, body.get("url"), body.get("slug"))
        if len(parts) == 2 and request.method == "GET":
            found = links.all(sort=[{"field": "Clicks", "direction": "desc"}], fields=["Slug", "Url", "Clicks"])
            return {"count": len(found), "links": [show(r) for r in found]}
        if len(parts) == 3 and request.method == "GET":
            link = by_slug(links, parts[2])
            return show(link) if link else ({"error": f"no link {parts[2]}"}, 404)
        return {"error": "not found"}, 404

    if len(parts) == 1 and request.method == "GET":
        link = by_slug(links, parts[0])
        if not link:
            return {"error": f"no link {parts[0]}"}, 404
        # Atomic: two clicks at once are both counted (an empty field counts as 0).
        links.increment(link["id"], {"Clicks": 1})
        return Response(b"", 302, {"location": link["fields"]["Url"]})

    return {"try": ["POST /api/links", "GET /api/links", "GET /SLUG"]}, 404


def make(env, url, slug):
    if not is_web_address(url):
        return {"error": "url must be an http:// or https:// address"}, 400
    if slug is not None and not (isinstance(slug, str) and SLUG.fullmatch(slug)):
        return {"error": "a slug is 1 to 40 of a-z, 0-9 and -"}, 400

    if slug:
        if not claim(env, slug):
            return {"error": f"{slug} is taken"}, 409
    else:
        # A made-up slug: the next number of a sequence (never given twice), in base 36.
        while True:
            slug = base36(env.SINGLETONS.sequence("slugs").next())
            if claim(env, slug):   # someone may have picked it by hand
                break
    link = env.TABLES.Links.create({"Slug": slug, "Url": url, "Clicks": 0})
    return show(link), 201


def claim(env, slug):
    """Take a slug for good, or learn that it's taken: the first claim sets
    `taken`, and every later one finds it set and changes nothing."""
    r = env.SINGLETONS.get("slug", slug).apply({"$set": {"taken": True}}, when={"taken": {"$ne": True}})
    return r["applied"]


def by_slug(links, slug):
    found = links.all(filter={"Slug": slug}, max_records=1)
    return found[0] if found else None


def is_web_address(s):
    return isinstance(s, str) and urlsplit(s).scheme in ("http", "https") and bool(urlsplit(s).netloc)


def base36(n):
    out = ""
    while True:
        n, d = divmod(n, 36)
        out = DIGITS[d] + out
        if not n:
            return out


def show(r):
    f = r["fields"]
    return {"slug": f["Slug"], "url": f["Url"], "clicks": f.get("Clicks", 0), "created": r["createdTime"]}
