# Link shortener

A function that makes short links, redirects to them, and counts the
clicks. The links are records in a **table**, the clicks are counted with an
atomic **increment**, and each slug is claimed with a **singleton** so two
people can't get the same one.

| Request | Answer |
|---|---|
| `POST /api/links` `{"url", "slug"?}` | 201 and the new link. No slug: one is made up. 409 if the slug is taken, 400 for a bad url |
| `GET /api/links` | every link, the most clicked first |
| `GET /api/links/SLUG` | one link, or 404 |
| `GET /SLUG` | 302 to the link's url, and one more click |

Code: [`app.js`](app.js) and [`app.py`](app.py), which do the same thing.

**Try it in the browser:** [JavaScript](https://crunchy000.github.io/Training/functions/#javascript/ex-link-shortener)
or [Python](https://crunchy000.github.io/Training/functions/#python/ex-link-shortener).
The course page's browser follows the redirect, and since it can only
reach the lesson's functions, it shows where the link would have gone.

## What it shows

- `env.TABLES.Links`: a **table of records** in Airtable's shape, `{id,
  createdTime, fields}`. There's no schema to declare, and the table comes
  to be on its first record.
- `create`, `select({filter, sort, fields, maxRecords})` with a JSON
  filter, and `firstPage()` and `all()`.
- `increment(id, {Clicks: 1})`: adding to a number field in one step.
- A **claim** with `get(kind, name).apply(update, {when})`: the pattern for
  "only one of these may exist" while tables have no unique indexes.
- `sequence("slugs").next()`: numbers that are never handed out twice.
- `Response.redirect(url, 302)`, and in Python `Response(b"", 302,
  {"location": url})`.

## The code

### A link is a record

```js
const link = await env.TABLES.Links.create({ Slug: slug, Url: url, Clicks: 0 });
```

`create` answers the record with its `id` (`rec...`) and `createdTime`. The
fields are any JSON. Finding a link by its slug is a select with a filter:

```js
const [link] = await links.select({ filter: { Slug: slug }, maxRecords: 1 }).firstPage();
```

Filters are JSON, not Airtable's formula strings: `{"Slug": "training"}`
is equality, and `{"Clicks": {">": 10}}` or `{"OR": [...]}` work as you'd
expect. There are no indexes yet, so a filter reads the table. That's fine
for thousands of links. For millions, you'd keep slug → id in singletons
too (exercise 3).

### Counting clicks without losing any

```js
await links.increment(link.id, { Clicks: 1 });
```

The obvious version reads the record, adds one and writes it back. Two
clicks at the same moment both read 41, both write 42, and a click is
gone. `increment` does the add inside the write's transaction, so both
clicks count. If another node writes the record in the meantime, the
commit conflicts and runs again on the new value. An empty field counts
as 0.

### Claiming a slug

Two people asking for `training` at the same moment must not both get it.
Checking first ("is there a record with this slug?") and creating second
has the same race as the clicks: both check, both see nothing, and both
create. Tables have no unique index to stop that yet, so the shortener
claims the name with a singleton first:

```js
const r = await env.SINGLETONS.get("slug", slug).apply(
  { $set: { taken: true } },
  { when: { taken: { $ne: true } } },
);
return r.applied;
```

`get("slug", "training")` is a singleton of a kind the app made up,
holding any JSON. `apply` changes its state with MongoDB-style update
operators, but only if `when` matches. Calls on one singleton run one at
a time, so the first claim finds `taken` unset and sets it. Every later
claim finds it set, changes nothing, and answers `applied: false`.

`$ne: true` matches a state where `taken` isn't there at all, which is
what a brand new singleton looks like.

### Made-up slugs

With no slug given, the shortener takes the next number of a sequence and
writes it in base 36 (`1`, `2`, ..., `z`, `10`, ...). A sequence never
gives the same number twice, even to two requests at once. Someone may
already have picked that slug by hand, so it's claimed like any other,
and if the claim fails the loop takes the next number.

## Run it on Lab

1. **The tenant line** ([`registry.txt`](registry.txt)). `db` gives the
   function its own database, which holds the table and the singletons:

   ```text
   short tenant=20 key=KEY code=/app db jsrt short
   ```

2. **Deploy** this folder: `lemmas --deploy http://DEPLOY-SERVICE:8090 --key
   short.key --as short deploy .`

3. **Try it**, with your nodes behind `*.lab.example.com`:

   ```sh
   S=https://short.lab.example.com
   curl -s -X POST $S/api/links -d '{"url": "https://crunchy000.github.io/Training/", "slug": "training"}'
   curl -s -X POST $S/api/links -d '{"url": "https://example.com/", "slug": "training"}'   # 409: taken
   curl -si $S/training | head -3                                                        # 302, location: ...
   curl -s $S/api/links
   ```

4. **Look at the data.** `lemmas db` reads the function's database,
   `fn:short`, from outside:

   ```sh
   lemmas db records fn:short Links --sort -Clicks --fields Slug,Clicks
   lemmas db singleton fn:short slug training get              # {"state": {"taken": true}, ...}
   lemmas db increment fn:short Links recXXXXXXXXXXXXXX '{"Clicks": 100}'
   ```

5. **Undo a mistake.** If you delete a lot of links by accident, put the
   database back as it was ten minutes ago:

   ```sh
   lemmas db restore fn:short --ago 10m --yes
   ```

   That restores from the newest snapshot before then plus the log since,
   so it needs a snapshot older than that. Take one with `lemmas db snapshot
   fn:short` before anything risky.

## Exercises

1. Add `DELETE /api/links/SLUG`. Should deleting a link free its slug for
   someone else? If so, release the claim too (`apply({$unset: {taken:
   ""}})`), and think about what happens to clicks on the old link.
2. Add a form at `GET /`: an HTML page with a `<form method="post">` that
   posts `url` and `slug` as `application/x-www-form-urlencoded`
   (`await request.formData()` in JS, `urllib.parse.parse_qs(request.text())`
   in Python), then redirects back to `/` with 303. The course page's
   browser submits forms, so you can try it there.
3. Make `GET /SLUG` take two database calls instead of a scan: keep the
   record's id in the claim (`$set: {taken: true, id}`), and read it with
   `get("slug", slug).get()` before `links.find(id)`.
4. Expire links: a link may have an `Expires` time, and after that `GET
   /SLUG` answers 410 Gone.
