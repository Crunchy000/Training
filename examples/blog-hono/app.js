// A blog on Hono, with its posts and comments in tables.
//
//   GET  /                       the published posts, newest first (?tag= for one tag)
//   GET  /posts/SLUG             a post, its comments and a form for one more
//   POST /posts/SLUG/comments    a comment (a form): 303 back to the post
//   GET  /api/posts[/SLUG]       the same as JSON
//   GET  /admin                  every post, drafts too, and a form for a new one
//   POST /admin/posts            a new post (a form)
//   POST /admin/posts/SLUG/publish, /unpublish, /delete
//   POST /admin/seed             two posts to start with, if there are none
//
// Tables (the function's first database: its own with `db` on its line,
// or a shared one with `db=blog`):
//   Posts     Slug, Title, Body, Tags [..], Published, PublishedAt, Views
//   Comments  Post (its slug), Author, Text
//
// Hono is bundled into hono.js (npm run vendor), beside this file.
import { Hono, html, raw, basicAuth } from "./hono.js";

const app = new Hono();
const SLUG = /^[a-z0-9-]{1,60}$/;

// Middleware: every request's method, path, status and time, in the log.
app.use(async (c, next) => {
  const t0 = Date.now();
  await next();
  console.log(`${c.req.method} ${c.req.path} ${c.res.status} ${Date.now() - t0}ms`);
});

// The admin pages want a user and password, from the function's
// environment (its env= file): ADMIN_USER and ADMIN_PASSWORD.
app.use("/admin/*", async (c, next) => {
  if (!c.env.ADMIN_USER || !c.env.ADMIN_PASSWORD) return c.text("the admin pages are off: set ADMIN_USER and ADMIN_PASSWORD in the function's env= file", 503);
  const auth = basicAuth({ username: c.env.ADMIN_USER, password: c.env.ADMIN_PASSWORD, realm: "blog admin" });
  return auth(c, next);
});

// ---- reading ----------------------------------------------------------------

app.get("/", async (c) => {
  const tag = c.req.query("tag");
  const posts = await published(c.env, tag);
  return c.html(page(tag ? `Posts tagged ${tag}` : "The Lemmas blog", html`
    ${tag ? html`<p><a href="/">All posts</a></p>` : ""}
    ${posts.length ? posts.map((p) => html`
      <article>
        <h2><a href="/posts/${p.fields.Slug}">${p.fields.Title}</a></h2>
        <p class="meta">${day(p.fields.PublishedAt)} · ${p.fields.Views ?? 0} views ${tags(p)}</p>
        <p>${excerpt(p.fields.Body)}</p>
      </article>`) : html`<p>Nothing here yet.</p>`}`));
});

app.get("/posts/:slug", async (c) => {
  const post = await bySlug(c.env, c.req.param("slug"));
  if (!post || !post.fields.Published) return c.html(page("Not found", html`<p>No post here. <a href="/">All posts</a></p>`), 404);
  // Atomic: two readers at once are both counted.
  const seen = await c.env.TABLES.Posts.increment(post.id, { Views: 1 });
  const comments = await c.env.TABLES.Comments.select({ filter: { Post: post.fields.Slug } }).all();
  return c.html(page(post.fields.Title, html`
    <p class="meta">${day(post.fields.PublishedAt)} · ${seen.fields.Views} views ${tags(post)}</p>
    ${paragraphs(post.fields.Body)}
    <h2>Comments (${comments.length})</h2>
    ${comments.map((m) => html`<div class="comment"><b>${m.fields.Author}</b> <span class="meta">${day(m.createdTime)}</span><p>${m.fields.Text}</p></div>`)}
    <form method="post" action="/posts/${post.fields.Slug}/comments">
      <input name="author" placeholder="Your name" required maxlength="40">
      <textarea name="text" placeholder="Say something" required maxlength="2000"></textarea>
      <button>Comment</button>
    </form>`));
});

app.post("/posts/:slug/comments", async (c) => {
  const slug = c.req.param("slug");
  const post = await bySlug(c.env, slug);
  if (!post || !post.fields.Published) return c.text("no such post", 404);
  const form = await c.req.parseBody();
  const author = String(form.author ?? "").trim().slice(0, 40), text = String(form.text ?? "").trim().slice(0, 2000);
  if (!author || !text) return c.text("a comment needs a name and some text", 400);
  // At most 3 comments at once from one name, then one every 20 seconds.
  const { allowed } = await c.env.SINGLETONS.limiter(`comments:${author.toLowerCase()}`, { capacity: 60, perSecond: 1 }).take(20);
  if (!allowed) return c.text("slow down: one comment every 20 seconds", 429);
  await c.env.TABLES.Comments.create({ Post: slug, Author: author, Text: text });
  return c.redirect(`/posts/${slug}#comments`, 303);
});

app.get("/api/posts", async (c) => c.json((await published(c.env, c.req.query("tag"))).map(asJson)));
app.get("/api/posts/:slug", async (c) => {
  const post = await bySlug(c.env, c.req.param("slug"));
  return post?.fields.Published ? c.json(asJson(post)) : c.json({ error: "no such post" }, 404);
});

// ---- writing (admin) --------------------------------------------------------

app.get("/admin", async (c) => {
  const posts = await c.env.TABLES.Posts.select({ sort: [{ field: "Slug", direction: "asc" }] }).all();
  return c.html(page("Admin", html`
    <table>
      ${posts.map((p) => html`<tr>
        <td><a href="/posts/${p.fields.Slug}">${p.fields.Title}</a></td>
        <td>${p.fields.Published ? "published" : "draft"}</td>
        <td>${p.fields.Views ?? 0} views</td>
        <td><form method="post" action="/admin/posts/${p.fields.Slug}/${p.fields.Published ? "unpublish" : "publish"}"><button>${p.fields.Published ? "Unpublish" : "Publish"}</button></form></td>
        <td><form method="post" action="/admin/posts/${p.fields.Slug}/delete"><button>Delete</button></form></td>
      </tr>`)}
    </table>
    <h2>New post</h2>
    <form method="post" action="/admin/posts">
      <input name="title" placeholder="Title" required>
      <input name="slug" placeholder="slug-like-this" required pattern="[a-z0-9-]{1,60}">
      <input name="tags" placeholder="tags, comma separated">
      <textarea name="body" placeholder="Paragraphs, separated by a blank line" required></textarea>
      <label><input type="checkbox" name="publish" value="1" checked> Publish now</label>
      <button>Save</button>
    </form>`));
});

app.post("/admin/posts", async (c) => {
  const f = await c.req.parseBody();
  const slug = String(f.slug ?? "");
  if (!SLUG.test(slug) || !f.title || !f.body) return c.text("a post needs a title, a slug (a-z, 0-9, -) and a body", 400);
  if (await bySlug(c.env, slug)) return c.text(`there is a post ${slug} already`, 409);
  await c.env.TABLES.Posts.create(newPost({ slug, title: f.title, body: f.body, tags: f.tags, publish: f.publish === "1" }));
  return c.redirect("/admin", 303);
});

app.post("/admin/posts/:slug/:action{publish|unpublish|delete}", async (c) => {
  const post = await bySlug(c.env, c.req.param("slug"));
  if (!post) return c.text("no such post", 404);
  const action = c.req.param("action");
  if (action === "delete") {
    // The post and its comments, all or nothing: one transaction of
    // deletes, 10 records a call.
    const comments = await c.env.TABLES.Comments.select({ filter: { Post: post.fields.Slug }, fields: [] }).all();
    const calls = [{ table: "Posts", delete: [post.id] }];
    for (let i = 0; i < comments.length; i += 10) calls.push({ table: "Comments", delete: comments.slice(i, i + 10).map((m) => m.id) });
    await c.env.DB.transaction(calls);
  } else {
    const on = action === "publish";
    // PublishedAt only the first time: a post unpublished and published again keeps its date.
    await c.env.TABLES.Posts.update(post.id, { Published: on, ...(on && !post.fields.PublishedAt ? { PublishedAt: new Date().toISOString() } : {}) });
  }
  return c.redirect("/admin", 303);
});

app.post("/admin/seed", async (c) => {
  const [any] = await c.env.TABLES.Posts.select({ maxRecords: 1 }).firstPage();
  if (any) return c.json({ seeded: 0, note: "there are posts already" });
  const made = await c.env.TABLES.Posts.create([
    newPost({ slug: "hello-lemmas", title: "Hello, Lemmas", tags: "lemmas, functions", publish: true, body: "This blog is a Lemmas function: Hono for the routes and the HTML, and tables for the posts and comments.\n\nEvery request runs in a fresh copy of the function, so nothing is kept in memory. The views below this post are counted with an atomic increment." }),
    newPost({ slug: "tables", title: "Tables of records", tags: "lemmas, tables", publish: true, body: "A record is {id, createdTime, fields}, in the shape of Airtable's API.\n\nThere is no schema to declare: a table comes to be on its first record." }),
  ]);
  return c.json({ seeded: made.length }, 201);
});

app.notFound((c) => c.html(page("Not found", html`<p>Nothing at ${c.req.path}. <a href="/">All posts</a></p>`), 404));
app.onError((err, c) => {
  // Hono's own errors carry their response: basicAuth's 401, for one.
  if (typeof err.getResponse === "function") return err.getResponse();
  console.error(`${c.req.method} ${c.req.path}: ${err}\n${err.stack ?? ""}`);
  return c.html(page("Something went wrong", html`<p>Sorry, that didn't work. It's in the log.</p>`), 500);
});

export default app;

// ---- helpers ------------------------------------------------------------------

async function published(env, tag) {
  const filter = { Published: true, ...(tag ? { Tags: { contains: tag } } : {}) };
  return env.TABLES.Posts.select({ filter, sort: [{ field: "PublishedAt", direction: "desc" }] }).all();
}

async function bySlug(env, slug) {
  if (!SLUG.test(slug)) return undefined;
  const [post] = await env.TABLES.Posts.select({ filter: { Slug: slug }, maxRecords: 1 }).firstPage();
  return post;
}

function newPost({ slug, title, body, tags, publish }) {
  return {
    Slug: slug, Title: String(title).slice(0, 200), Body: String(body),
    Tags: String(tags ?? "").split(",").map((t) => t.trim().toLowerCase()).filter(Boolean),
    Published: !!publish, PublishedAt: publish ? new Date().toISOString() : null, Views: 0,
  };
}

const asJson = (p) => ({ slug: p.fields.Slug, title: p.fields.Title, body: p.fields.Body, tags: p.fields.Tags ?? [], publishedAt: p.fields.PublishedAt, views: p.fields.Views ?? 0 });
const day = (iso) => (iso ? iso.slice(0, 10) : "");
const excerpt = (body) => { const first = String(body).split(/\n\s*\n/)[0]; return first.length > 200 ? first.slice(0, 197) + "..." : first; };
// html`` escapes every value it's given, so a post's text can't inject markup.
const paragraphs = (body) => String(body).split(/\n\s*\n/).map((p) => html`<p>${p}</p>`);
const tags = (p) => (p.fields.Tags ?? []).map((t) => html` <a class="tag" href="/?tag=${encodeURIComponent(t)}">#${t}</a>`);

function page(title, body) {
  return html`<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${title}</title>
<style>${raw(CSS)}</style></head>
<body><header><a href="/">The Lemmas blog</a> <a href="/admin">Admin</a></header>
<main><h1>${title}</h1>${body}</main></body></html>`;
}

const CSS = `body{font:16px/1.6 system-ui,sans-serif;max-width:42rem;margin:0 auto;padding:1rem;color:#222}
header{display:flex;gap:1rem;border-bottom:1px solid #ddd;padding-bottom:.5rem}header a:first-child{font-weight:700;flex:1}
a{color:#0a58ca}.meta{color:#666;font-size:.9em}.tag{font-size:.9em;margin-left:.3em}
.comment{border-left:3px solid #ddd;padding-left:.8rem;margin:.8rem 0}.comment p{margin:.2rem 0}
form{display:grid;gap:.5rem;margin:1rem 0}table form{display:inline;margin:0}textarea{min-height:6rem}
input,textarea,button{font:inherit;padding:.4rem}td{padding:.2rem .6rem .2rem 0}`;
