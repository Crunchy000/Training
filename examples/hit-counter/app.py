"""A hit counter badge. Put it on any page:

    <img src="https://badge.example.com/home.svg" alt="views">

GET /PAGE.svg counts a view of PAGE and answers an SVG badge with the
count. GET /PAGE.json reads the count without adding to it.

Each page's count is a singleton counter, so two views at once are both
counted. A limiter per visitor and page counts one view a minute, so
refreshing the page doesn't run the number up.
"""

import re
import uuid

PAGE = re.compile(r"/([a-z0-9-]{1,40})\.(svg|json)")


def handle(request, env):
    m = PAGE.fullmatch(request.path)
    if not m:
        return {"try": ["/home.svg", "/home.json"]}, 404
    page, kind = m.groups()
    counter = env.SINGLETONS.counter(page)

    if kind == "json":
        return {"page": page, "views": counter.add(0)}   # add(0) reads it

    # Who is looking: a cookie the badge sets, or ?visitor= when trying it with curl.
    visitor, is_new = visitor_of(request)
    # A token bucket of 60 that fills at 1 a second, and a view costs 60:
    # one view counted a minute. (Rates are whole tokens a second.)
    limit = env.SINGLETONS.limiter(f"{page}:{visitor}", capacity=60, per_second=1)
    allowed = limit.take(60)["allowed"]
    # "memory": answered as soon as it has run, not once it is stored. A
    # crash can lose a view or two, which is fine for a hit counter.
    views = counter.add(1, answer="memory") if allowed else counter.add(0)
    print(f"{page}: {'counted' if allowed else 'not counted'} {visitor}, {views} views")

    headers = {"content-type": "image/svg+xml", "cache-control": "no-store"}
    if is_new:
        headers["set-cookie"] = f"visitor={visitor}; Max-Age=31536000; Path=/; SameSite=None; Secure"
    return badge("views", str(views)), 200, headers


def visitor_of(request):
    asked = request.query.get("visitor")
    if asked:
        return asked[:40], False
    cookie = re.search(r"(?:^|;\s*)visitor=([\w-]{1,40})", request.headers.get("cookie", ""))
    if cookie:
        return cookie.group(1), False
    return str(uuid.uuid4()), True


def badge(label, value):
    """A badge in the shields.io style: a grey label, then a blue value."""
    a, b = 10 + len(label) * 7, 10 + len(value) * 7
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{a + b}" height="20" role="img" aria-label="{label}: {value}">
  <rect width="{a}" height="20" fill="#555"/><rect x="{a}" width="{b}" height="20" fill="#0a7bbb"/>
  <g fill="#fff" font-family="Verdana,sans-serif" font-size="11" text-anchor="middle">
    <text x="{a / 2}" y="14">{label}</text><text x="{a + b / 2}" y="14">{value}</text>
  </g>
</svg>"""
