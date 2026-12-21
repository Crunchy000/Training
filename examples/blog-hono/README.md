# Blog on Hono

A blog as one Lemmas function: [Hono](https://hono.dev) for the routes,
middleware and HTML, with posts and comments kept in **tables**. It has
published posts and drafts, tags, view counts, comments with a rate limit,
a JSON API, and an admin area behind a password.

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

Code: [`app.js`](app.js). Hono itself is [`hono.js`](hono.js), bundled
from npm by esbuild (see "Hono on Lemmas" below).

**Try it in the browser:** [the course page](https://crunchy000.github.io/Lab/functions/#javascript/ex-blog-hono).
The page's browser shows the HTML, follows the redirects and submits the
forms. For the admin pages, put the user and password in the address,
`http://admin:lemmas@blog.lemmas.test/admin`, and it sends them as Basic
credentials.

The same blog in Python is [the Flask blog](../blog-flask/). It uses the
same tables and fields, so the two can share one database.

## What it shows

- **Hono on Lemmas.** A Hono app is a Workers-style handler, so `export
  default app` is the whole integration. `c.env` is the function's `env`.
- **Middleware**: a request log of its own, and Hono's `basicAuth` on
  `/admin/*`, with the user and password from the function's environment
  (`c.env.ADMIN_USER`, from its `env=` file).
- **HTML** with `html```: every value is escaped, so a comment can't inject
  markup, and `raw()` is for the CSS you trust.
- **Forms**: `c.req.parseBody()` and a 303 redirect after a POST.
- **Tables**: `Posts` and `Comments`, a filter on an array field
  (`{Tags: {contains: tag}}`), a sort, `increment` for views.
- **A limiter** for comments, per name.
- **A transaction** that deletes a post with all of its comments.

## The code

### Hono on Lemmas

Lemmas's JavaScript runtime, jsrt, runs a module whose default export has a
`fetch(request, env, ctx)` method, and a Hono app is exactly that:

```js
import { Hono, html, raw, basicAuth } from "./hono.js";
const app = new Hono();
// ... routes ...
export default app;
```

jsrt can't import packages by name from `node_modules`. It can import
files by path from the function's own folder, so Hono is bundled into
one file, `hono.js`, with only the parts the blog uses
([`vendor.js`](vendor.js)):

```sh
npm install          # hono and esbuild, pinned in package.json
npm run vendor       # esbuild vendor.js --bundle --format=esm --minify --outfile=hono.js
```

That keeps `app.js` readable and deployable as it is. The other way, which
Lemmas's jsrt README describes, is to bundle the whole app: write `import {
Hono } from "hono"`, run `esbuild app.js --bundle --format=esm
--outfile=dist/app.js`, and deploy `dist/`. Either works. The bundle is
about 23 KB, and Hono's middleware needs the streams, `Blob` and
`FormData` that jsrt has had since Lemmas PR 405.

### Middleware

```js
app.use(async (c, next) => {
  const t0 = Date.now();
  await next();
  console.log(`${c.req.method} ${c.req.path} ${c.res.status} ${Date.now() - t0}ms`);
});
```

Everything a function prints goes to its log. With a **tail function** on
its line (`tail=`), Lemmas posts those lines in batches to another function
that can send them on to a log service (the uptime checker example will
show one).

The admin pages use Hono's `basicAuth`, built on each request because its
password comes from `c.env`:

```js
app.use("/admin/*", async (c, next) => {
  const auth = basicAuth({ username: c.env.ADMIN_USER, password: c.env.ADMIN_PASSWORD, realm: "blog admin" });
  return auth(c, next);
});
```

Put the password in the function's `env=` file, not in the code. A wrong
or missing password throws Hono's `HTTPException` with a 401 response,
and `app.onError` passes those through with `err.getResponse()`.

### A post is a record

```js
await c.env.TABLES.Posts.create({
  Slug: "hello-lemmas", Title: "Hello, Lemmas", Body: "...",
  Tags: ["lemmas", "functions"], Published: true, PublishedAt: "2026-12-20T...", Views: 0,
});
```

Fields are any JSON, so `Tags` is just an array. The front page asks for
the published ones, newest first, and a tag page adds a filter on the
array:

```js
const filter = { Published: true, ...(tag ? { Tags: { contains: tag } } : {}) };
env.TABLES.Posts.select({ filter, sort: [{ field: "PublishedAt", direction: "desc" }] }).all();
```

`contains` matches a string field holding the text, or an array holding
such a string, ignoring case. ISO times sort correctly as strings.

### Views and comments

Each read of a post adds one view with `increment`, which answers the
record with the new count, so the page shows it without another read. A
comment is a record in `Comments` with the post's slug:

```js
const { allowed } = await c.env.SINGLETONS
  .limiter(`comments:${author.toLowerCase()}`, { capacity: 60, perSecond: 1 })
  .take(20);
if (!allowed) return c.text("slow down: one comment every 20 seconds", 429);
await c.env.TABLES.Comments.create({ Post: slug, Author: author, Text: text });
return c.redirect(`/posts/${slug}#comments`, 303);
```

The limiter lets a name post 3 comments at once, then one every 20
seconds. It's keyed by name, which anyone can change, so it slows down a
careless script rather than an attacker. Lemmas's gateway doesn't pass on the
client's address yet.

### Deleting a post with its comments

```js
const calls = [{ table: "Posts", delete: [post.id] }];
for (let i = 0; i < comments.length; i += 10)
  calls.push({ table: "Comments", delete: comments.slice(i, i + 10).map((m) => m.id) });
await c.env.DB.transaction(calls);
```

A delete takes up to 10 records, and a transaction up to 100 calls, so
this handles a post with up to 990 comments in one all-or-nothing step.

## Run it on Lemmas

1. **The tenant line** ([`registry.txt`](registry.txt)). `env=` names a
   file with `ADMIN_USER` and `ADMIN_PASSWORD`:

   ```text
   blog tenant=20 key=KEY code=/app db env=/secrets/20/blog.env jsrt blog
   ```

   To share the database with the Flask blog, give both lines `db=blog`
   instead of `db`. `env.TABLES` is the line's first database either way,
   so the code doesn't change.

2. **Deploy** this folder. The deploy takes every file beside `app.js`, so
   `hono.js` goes too:

   ```sh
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

4. **Snapshots before risky changes.** Before a bulk import or a
   migration of the posts' fields, take a snapshot, and if it goes wrong,
   look at the old state beside the new one before deciding:

   ```sh
   lemmas db snapshot fn:blog before-import
   # ... the import ...
   lemmas db restore fn:blog --from before-import --to blog-before --yes   # a copy as it was
   lemmas db records blog-before Posts --fields Slug,Title
   lemmas db restore fn:blog --from before-import --yes                    # or put it all back
   ```

   `lemmas db snapshot fn:blog NAME --parquet` also writes the tables as
   Parquet files, for DuckDB: views by tag, comments per day.

## Exercises

1. Edit a post: a form on `/admin/posts/SLUG/edit` that updates its
   title, body and tags. Use `update(id, fields, {when: {Slug: slug}})`,
   so that an edit can't land on a post that was deleted and remade
   meanwhile.
2. Moderate comments: new comments get `Approved: false` and only show
   once an admin approves them on `/admin`.
3. Add an Atom feed at `/feed.xml` from the published posts (`c.body(xml,
   200, {"content-type": "application/atom+xml"})`). Escape the text.
4. Show 10 posts a page, with `?page=N`: `select({..., pageSize: 10})`
   and `eachPage(fn)`, which hands `fn` one page of records at a time and
   stops when it returns `false`.
