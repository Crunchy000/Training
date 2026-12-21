"""A blog on Flask, with its posts and comments in tables: the Hono blog
(../blog-hono/) in Python, with the same pages and the same tables.

  GET  /                       the published posts, newest first (?tag= for one tag)
  GET  /posts/SLUG             a post, its comments and a form for one more
  POST /posts/SLUG/comments    a comment (a form): 303 back to the post
  GET  /api/posts[/SLUG]       the same as JSON
  GET  /admin                  every post, drafts too, and a form for a new one
  POST /admin/posts            a new post (a form)
  POST /admin/posts/SLUG/publish, /unpublish, /delete
  POST /admin/seed             two posts to start with, if there are none

Tables (the function's first database: its own with `db` on its line, or
a shared one with `db=blog`):
  Posts     Slug, Title, Body, Tags [..], Published, PublishedAt, Views
  Comments  Post (its slug), Author, Text

Flask and its packages are beside this file (./vendor.sh), and Lemmas runs
the app through its WSGI adapter: `handle = wsgi(app)`.
"""

import hmac
import re
import time
from datetime import datetime, timezone

from flask import Flask, abort, g, jsonify, redirect, render_template, request

from wasi_http import env, wsgi

app = Flask(__name__)
SLUG = re.compile(r"[a-z0-9-]{1,60}")


# A request log, as the Hono blog's middleware: method, path, status, time.
@app.before_request
def started():
    g.t0 = time.monotonic()


@app.after_request
def log(response):
    print(f"{request.method} {request.path} {response.status_code} {round((time.monotonic() - g.t0) * 1000)}ms")
    return response


# The admin pages want a user and password, from the function's
# environment (its env= file): ADMIN_USER and ADMIN_PASSWORD.
@app.before_request
def admin_only():
    if not request.path.startswith("/admin"):
        return None
    user, password = env.get("ADMIN_USER"), env.get("ADMIN_PASSWORD")
    if not user or not password:
        return "the admin pages are off: set ADMIN_USER and ADMIN_PASSWORD in the function's env= file", 503
    auth = request.authorization
    # compare_digest takes as long whatever the guess, so the time an answer
    # takes says nothing about how much of a guess was right.
    if not (auth and auth.type == "basic"
            and hmac.compare_digest((auth.username or "").encode(), user.encode())
            and hmac.compare_digest((auth.password or "").encode(), password.encode())):
        return "Unauthorized", 401, {"WWW-Authenticate": 'Basic realm="blog admin"'}
    return None


# ---- reading ----------------------------------------------------------------


@app.get("/")
def home():
    tag = request.args.get("tag")
    return render_template("index.html", posts=published(tag), tag=tag)


@app.get("/posts/<slug>")
def post(slug):
    p = by_slug(slug)
    if not p or not p["fields"].get("Published"):
        abort(404)
    # Atomic: two readers at once are both counted.
    seen = env.TABLES.Posts.increment(p["id"], {"Views": 1})
    comments = env.TABLES.Comments.all(filter={"Post": slug})
    return render_template("post.html", post=p, views=seen["fields"]["Views"], comments=comments)


@app.post("/posts/<slug>/comments")
def comment(slug):
    p = by_slug(slug)
    if not p or not p["fields"].get("Published"):
        return "no such post", 404
    author = request.form.get("author", "").strip()[:40]
    text = request.form.get("text", "").strip()[:2000]
    if not author or not text:
        return "a comment needs a name and some text", 400
    # At most 3 comments at once from one name, then one every 20 seconds.
    if not env.SINGLETONS.limiter(f"comments:{author.lower()}", capacity=60, per_second=1).take(20)["allowed"]:
        return "slow down: one comment every 20 seconds", 429
    env.TABLES.Comments.create({"Post": slug, "Author": author, "Text": text})
    return redirect(f"/posts/{slug}#comments", 303)


@app.get("/api/posts")
def api_posts():
    return jsonify([as_json(p) for p in published(request.args.get("tag"))])


@app.get("/api/posts/<slug>")
def api_post(slug):
    p = by_slug(slug)
    if not p or not p["fields"].get("Published"):
        return {"error": "no such post"}, 404
    return as_json(p)


# ---- writing (admin) --------------------------------------------------------


@app.get("/admin")
def admin():
    posts = env.TABLES.Posts.all(sort=[{"field": "Slug", "direction": "asc"}])
    return render_template("admin.html", posts=posts)


@app.post("/admin/posts")
def new_post():
    f = request.form
    slug = f.get("slug", "")
    if not SLUG.fullmatch(slug) or not f.get("title") or not f.get("body"):
        return "a post needs a title, a slug (a-z, 0-9, -) and a body", 400
    if by_slug(slug):
        return f"there is a post {slug} already", 409
    env.TABLES.Posts.create(make_post(slug, f["title"], f["body"], f.get("tags", ""), f.get("publish") == "1"))
    return redirect("/admin", 303)


@app.post("/admin/posts/<slug>/<any(publish, unpublish, delete):action>")
def change(slug, action):
    p = by_slug(slug)
    if not p:
        return "no such post", 404
    if action == "delete":
        # The post and its comments, all or nothing: one transaction of
        # deletes, 10 records a call.
        ids = [c["id"] for c in env.TABLES.Comments.all(filter={"Post": slug}, fields=[])]
        calls = [{"table": "Posts", "delete": [p["id"]]}]
        calls += [{"table": "Comments", "delete": ids[i:i + 10]} for i in range(0, len(ids), 10)]
        env.DB.transaction(calls)
    else:
        on = action == "publish"
        fields = {"Published": on}
        # PublishedAt only the first time: a post unpublished and published again keeps its date.
        if on and not p["fields"].get("PublishedAt"):
            fields["PublishedAt"] = now()
        env.TABLES.Posts.update(p["id"], fields)
    return redirect("/admin", 303)


@app.post("/admin/seed")
def seed():
    if env.TABLES.Posts.all(max_records=1):
        return {"seeded": 0, "note": "there are posts already"}
    made = env.TABLES.Posts.create([
        make_post("hello-lemmas", "Hello, Lemmas", "This blog is a Lemmas function: Flask for the routes and Jinja for the HTML, and tables for the posts and comments.\n\nEvery request runs in a fresh copy of the function, so nothing is kept in memory. The views below this post are counted with an atomic increment.", "lemmas, functions", True),
        make_post("tables", "Tables of records", "A record is {id, createdTime, fields}, in the shape of Airtable's API.\n\nThere is no schema to declare: a table comes to be on its first record.", "lemmas, tables", True),
    ])
    return {"seeded": len(made)}, 201


@app.errorhandler(404)
def not_found(e):
    return render_template("base.html", title="Not found", message=f"Nothing at {request.path}."), 404


# ---- helpers ------------------------------------------------------------------


def published(tag=None):
    filter = {"Published": True}
    if tag:
        filter["Tags"] = {"contains": tag}
    return env.TABLES.Posts.all(filter=filter, sort=[{"field": "PublishedAt", "direction": "desc"}])


def by_slug(slug):
    if not SLUG.fullmatch(slug):
        return None
    found = env.TABLES.Posts.all(filter={"Slug": slug}, max_records=1)
    return found[0] if found else None


def make_post(slug, title, body, tags, publish):
    return {
        "Slug": slug, "Title": str(title)[:200], "Body": str(body),
        "Tags": [t.strip().lower() for t in str(tags).split(",") if t.strip()],
        "Published": bool(publish), "PublishedAt": now() if publish else None, "Views": 0,
    }


def as_json(p):
    f = p["fields"]
    return {"slug": f["Slug"], "title": f["Title"], "body": f["Body"], "tags": f.get("Tags", []), "publishedAt": f.get("PublishedAt"), "views": f.get("Views", 0)}


def now():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


# For the templates: a day from an ISO time, and a body's paragraphs.
app.jinja_env.filters["day"] = lambda iso: (iso or "")[:10]
app.jinja_env.filters["paragraphs"] = lambda body: [p for p in re.split(r"\n\s*\n", str(body)) if p.strip()]

# What Lemmas calls: the WSGI app as a handler.
handle = wsgi(app)
