# Blog on Flask

The [Hono blog](../blog-hono/) in Python: [Flask](https://flask.palletsprojects.com)
for the routes, [Jinja](https://jinja.palletsprojects.com) for the HTML,
and the same **tables**, pages and admin area. It has published posts and
drafts, tags, view counts, comments with a rate limit, a JSON API, and an
admin area behind a password. Because the tables and fields are the same,
the two blogs can share one database: write a post through one, read it
through the other.

| Request | Answer |
|---|---|
| `GET /` | the published posts, newest first (`?tag=` for one tag) |
| `GET /posts/SLUG` | a post, its comments and a form for one more |
| `POST /posts/SLUG/comments` | a comment, from a form: 303 back to the post, 429 if too many |
| `GET /api/posts`, `GET /api/posts/SLUG` | the same as JSON |
| `GET /admin` | every post, drafts too, and a form for a new one (Basic auth) |
| `POST /admin/posts` | a new post (a form) |
| `POST /admin/posts/SLUG/publish`, `/unpublish`, `/delete` | change one |
| `POST /admin/seed` | two posts to start with, if there are none |

Code: [`app.py`](app.py) and its [`templates/`](templates/). Flask and
its packages go beside `app.py`, put there by [`vendor.sh`](vendor.sh)
from the pinned [`requirements.txt`](requirements.txt) (see "Flask on
Lemmas" below). They aren't committed: run `./vendor.sh` once after a clone.

**Try it in the browser:** [the course page](https://crunchy000.github.io/Lab/functions/#python/ex-blog-flask).
The page's browser shows the HTML, follows the redirects and submits the
forms. For the admin pages, put the user and password in the address,
`http://admin:lemmas@blog.lemmas.test/admin`, and it sends them as Basic
credentials. The first request takes a second or two: Python reads
Flask's 2 MB of source on every request, as a fresh Lemmas function does
before it has a layer (see "What it costs" below).

> **On Lemmas itself, Flask needs Lemmas PR 407** (`wasi_http.wsgi`), which is
> still open. The course page already has the adapter, copied from that
> PR. Until it merges, the app runs here but not on a Lemmas cluster.

## What it shows

- **Flask on Lemmas.** `handle = wsgi(app)` is the whole integration: Lemmas
  calls `handle(request)` for each request, and `wsgi` turns that into
  one WSGI call of the app. `env` (the function's bindings) is
  `wasi_http.env`, importable anywhere.
- **Hooks** instead of middleware: `before_request` and `after_request`
  for a request log, and a `before_request` that guards `/admin` with
  Basic credentials, the user and password from the function's
  environment (`env.get("ADMIN_USER")`, from its `env=` file).
- **Jinja templates** that extend one `base.html`. Jinja escapes every
  value it prints (Flask turns that on for `.html` templates), so a
  comment can't inject markup.
- **Forms**: `request.form` and `redirect(..., 303)` after a POST.
- **Tables**: `Posts` and `Comments`, a filter on an array field
  (`{"Tags": {"contains": tag}}`), a sort, `increment` for views.
- **A limiter** for comments, per name.
- **A transaction** that deletes a post with all of its comments.

## The code

### Flask on Lemmas

Lemmas runs a Python function as a script, `python /app/app.py` on its line,
that defines `handle(request)` or `handle(request, env)`. A Flask app is
a WSGI app, so the adapter from `wasi_http` makes one into the other:

```python
from flask import Flask, request
from wasi_http import env, wsgi

app = Flask(__name__)

@app.get("/")
def home():
    ...

handle = wsgi(app)
```

`wsgi(app)` builds the WSGI `environ` from Lemmas's request (the method,
path, query, headers and body, with `environ["lemmas.env"]` for the env),
calls the app once, and joins what it answers into one response. There is
no server and no thread: each request is one call, in a fresh copy of the
function, so nothing is kept in memory between requests. Flask's `g` and
`session` work within a request. A session cookie needs a `SECRET_KEY`,
which would go in the `env=` file too.

Lemmas doesn't install packages, so Flask ships with the function, as plain
source beside `app.py`:

```sh
./vendor.sh          # pip install --target . -r requirements.txt, minus metadata and C extensions
```

`requirements.txt` pins Flask 3.1.3 and the six packages it needs
(Werkzeug, Jinja2, MarkupSafe, ItsDangerous, Click, Blinker). All are
pure Python. MarkupSafe has an optional C speedup, which `vendor.sh`
removes, and it falls back to Python.

### Hooks: a log and the admin guard

```python
@app.before_request
def started():
    g.t0 = time.monotonic()

@app.after_request
def log(response):
    print(f"{request.method} {request.path} {response.status_code} {round((time.monotonic() - g.t0) * 1000)}ms")
    return response
```

Everything a function prints goes to its log, and to its tail function
if its line has `tail=` (the [uptime checker](../uptime-checker/) has
one). The admin guard is a `before_request` too: when it returns a
response, Flask sends that and skips the route.

```python
@app.before_request
def admin_only():
    if not request.path.startswith("/admin"):
        return None
    user, password = env.get("ADMIN_USER"), env.get("ADMIN_PASSWORD")
    if not user or not password:
        return "the admin pages are off: set ADMIN_USER and ADMIN_PASSWORD ...", 503
    auth = request.authorization
    if not (auth and auth.type == "basic"
            and hmac.compare_digest((auth.username or "").encode(), user.encode())
            and hmac.compare_digest((auth.password or "").encode(), password.encode())):
        return "Unauthorized", 401, {"WWW-Authenticate": 'Basic realm="blog admin"'}
```

`hmac.compare_digest` takes as long whatever the guess, so the time of
an answer says nothing about how much of a guess was right. Hono's
`basicAuth` does the same. Put the password in the function's `env=`
file, not in the code. With no password set, the admin pages are off
rather than open.

### Templates

`templates/base.html` has the page and the CSS, and each page extends it:

```jinja
{% extends "base.html" %}
{% set title = post.fields.Title %}
{% block body %}
{% for c in comments %}
<div class="comment"><b>{{ c.fields.Author }}</b> <p>{{ c.fields.Text }}</p></div>
{% endfor %}
{% endblock %}
```

A record is `{id, createdTime, fields}`, and Jinja reads a dict's keys
with dots, so `post.fields.Title` works on the record as the table
answers it. Two filters of the app's own, `day` and `paragraphs`, turn an
ISO time into a date and a body into paragraphs. Every `{{ }}` is
escaped: a comment `<b>hi</b>` shows as text. Mark a value `| safe` only
when you made it yourself.

### A post is a record

```python
env.TABLES.Posts.create({
    "Slug": "hello-lemmas", "Title": "Hello, Lemmas", "Body": "...",
    "Tags": ["lemmas", "functions"], "Published": True, "PublishedAt": "2026-12-20T...", "Views": 0,
})
```

`create` also takes a list of up to 10 records, which `/admin/seed` uses.
The front page asks for the published posts, newest first, and a tag
page adds a filter on the array:

```python
filter = {"Published": True}
if tag:
    filter["Tags"] = {"contains": tag}
env.TABLES.Posts.all(filter=filter, sort=[{"field": "PublishedAt", "direction": "desc"}])
```

`contains` matches a string field holding the text, or an array holding
such a string, ignoring case. ISO times sort correctly as strings.

### Views and comments

Each read of a post adds one view with `increment`, which answers the
record with the new count. A comment is a record in `Comments` with the
post's slug, behind a limiter per name:

```python
if not env.SINGLETONS.limiter(f"comments:{author.lower()}", capacity=60, per_second=1).take(20)["allowed"]:
    return "slow down: one comment every 20 seconds", 429
env.TABLES.Comments.create({"Post": slug, "Author": author, "Text": text})
return redirect(f"/posts/{slug}#comments", 303)
```

The limiter lets a name post 3 comments at once, then one every 20
seconds. It's keyed by name, which anyone can change, so it slows down a
careless script rather than an attacker.

### Deleting a post with its comments

```python
ids = [c["id"] for c in env.TABLES.Comments.all(filter={"Post": slug}, fields=[])]
calls = [{"table": "Posts", "delete": [p["id"]]}]
calls += [{"table": "Comments", "delete": ids[i:i + 10]} for i in range(0, len(ids), 10)]
env.DB.transaction(calls)
```

`fields=[]` asks for the ids alone. A delete takes up to 10 records, and
a transaction up to 100 calls, so this handles a post with up to 990
comments in one all-or-nothing step.

## What it costs

Flask is about 2 MB of Python. A function with it uses more memory than a
plain handler, and importing it is most of a request's time until there
are compiled files to load. Lemmas PR 407 makes `lemmas deploy` compile the
`.py` files to `.pyc` (with Python 3.14, as Lemmas runs) before it signs the
zip. In its checks, building a Flask function's layer (its first start)
took about 2 seconds from the compiled files and 7 to 8 from source, under
emulation, and later requests took 90 to 130 ms. The course page has no compiled files and no layers, so each
request here imports Flask from source, which takes a second or two.

For an app this size, the [Hono blog](../blog-hono/) is lighter: Hono is
23 KB. Flask is worth it when you know it already, or want its
ecosystem.

## Run it on Lemmas

1. **The tenant line** ([`registry.txt`](registry.txt)). `env=` names a
   file with `ADMIN_USER` and `ADMIN_PASSWORD`:

   ```text
   blog tenant=20 key=KEY code=/app db env=/secrets/20/blog.env python /app/app.py
   ```

   To share the database with the Hono blog, give both lines `db=blog`
   instead of `db` (and two names, such as `blog` and `blog-py`).
   `env.TABLES` is the line's first database either way, so neither
   app's code changes. The course's checks run the two together.

2. **Vendor Flask and deploy** this folder. The deploy takes every file
   beside `app.py`, so the packages and templates go too:

   ```sh
   ./vendor.sh
   lemmas --deploy http://DEPLOY-SERVICE:8090 --key blog.key --as blog deploy .
   ```

3. **Try it:**

   ```sh
   B=https://blog.lemmas.example.com
   curl -s -u admin:PASSWORD -X POST $B/admin/seed
   curl -s $B/api/posts
   curl -s -X POST $B/posts/hello-lemmas/comments -d 'author=ada&text=Hello'
   ```

   Then open `$B/` in a browser.

4. **Snapshots before risky changes**, as for the Hono blog:

   ```sh
   lemmas db snapshot fn:blog before-import
   lemmas db restore fn:blog --from before-import --to blog-before --yes   # a copy as it was
   ```

## Exercises

1. Edit a post: a form on `/admin/posts/<slug>/edit` that updates its
   title, body and tags, with `update(id, fields, when={"Slug": slug})`
   so that an edit can't land on a post that was deleted and remade
   meanwhile.
2. Flash messages: set `SECRET_KEY` from the `env=` file, then `flash()`
   "Saved" after a new post and show it in `base.html`. Where does the
   message live between the redirect and the next page?
3. Add an Atom feed at `/feed.xml`, rendered from a Jinja template with
   `mimetype="application/atom+xml"`.
4. Move the admin routes into a Flask `Blueprint` with its own
   `before_request`, and drop the path check from `admin_only`.
