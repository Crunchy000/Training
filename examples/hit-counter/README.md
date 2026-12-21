# Hit counter badge

A function that answers an SVG badge counting the views of a page, for an
`<img>` on any site:

```html
<img src="https://badge.example.com/home.svg" alt="views">
```

It's the smallest useful function there is, and it shows **singletons**,
Lemmas's state that changes one call at a time:

| Request | Answer |
|---|---|
| `GET /PAGE.svg` | counts a view of PAGE, answers the badge (`image/svg+xml`) |
| `GET /PAGE.json` | `{"page", "views"}`, without counting |

Code: [`app.js`](app.js) (JavaScript) and [`app.py`](app.py) (Python). They
do the same thing, line for line.

**Try it in the browser:** [the course page, JavaScript](https://crunchy000.github.io/Lab/functions/#javascript/ex-hit-counter)
or [Python](https://crunchy000.github.io/Lab/functions/#python/ex-hit-counter).

## What it shows

- A plain handler with no framework: `fetch(request, env, ctx)` in JS,
  `handle(request, env)` in Python, on one path pattern.
- `env.SINGLETONS.counter(page)`: a **counter** singleton for each page.
  `add(1)` gives the new count, and `add(0)` reads it.
- `env.SINGLETONS.limiter(name, {capacity, perSecond})`: a **token bucket**
  for each visitor and page.
- `{ answer: "memory" }`: a call that's answered once it has run, without
  waiting for its write to be stored.
- A response that isn't JSON: SVG with its own `content-type`, and a
  `set-cookie`.

## The code

### One counter for each page

```js
const counter = env.SINGLETONS.counter(page);
const views = await counter.add(1, { answer: "memory" });
```

A singleton is a small piece of state with a kind and a name (`counter`,
`home`). It lives in the function's own database, which is what `db` on
its tenant line gives it. Calls on one singleton run **one at a time, in
order**. If two people load the page at the same moment, one call makes
it 41 and the other makes it 42. Nothing reads 40 twice, and nothing needs
a lock. Cloudflare calls these Durable Objects.

A counter has no record or table behind it, and nothing to create first.
The first `add` makes it.

`answer: "memory"` answers as soon as the call has run. By default a call
waits until its write is in the store's log on object storage. A crash
between the two can lose a few views, which is a fair trade for a hit
counter. Keep the default for anything you can't lose, like an order
number.

### One view a minute for each visitor

```js
const limit = env.SINGLETONS.limiter(`${page}:${visitor}`, { capacity: 60, perSecond: 1 });
const { allowed } = await limit.take(60);
```

A limiter is a token bucket. It holds up to `capacity` tokens and gains
`perSecond` of them every second, and `take(cost)` answers
`{allowed, remaining}`. Rates are whole tokens a second, so to get "one a
minute" the bucket holds 60, fills at 1 a second, and a view costs 60. A
visitor who refreshes ten times in a minute is counted once.

There's one limiter for each visitor and page, named `home:ada`. That's a
lot of singletons, and that's fine: each one is a few bytes in the
database, and a name is just a key.

### Who's looking

The badge sets a `visitor` cookie the first time it's loaded, and reads it
after that. For trying it with curl or in the course page,
`?visitor=NAME` stands in for the cookie. The cookie is
`SameSite=None; Secure` because the badge is an image on another site's
page.

### The badge

`badge(label, value)` is a template string of SVG in the shields.io style.
The answer sets `content-type: image/svg+xml` and `cache-control: no-store`,
so browsers and CDNs ask again on every view instead of showing a cached
count.

In Python, a handler can return `(body, status, headers)` instead of
building a `Response`:

```python
return badge("views", str(views)), 200, {"content-type": "image/svg+xml"}
```

## Run it on Lemmas

1. **The tenant line.** Your node's registry needs a line for the
   function. [`registry.txt`](registry.txt) has one for each language. `db`
   gives it a database of its own, and `key=` is the public half of the key
   you sign deploys with:

   ```text
   badge tenant=20 key=KEY code=/app db jsrt badge
   ```

2. **Deploy.** Make a key once (`lemmas keygen badge.key`, and put the hex it
   prints on the line as `key=`), then deploy this folder. Lemmas takes a zip
   with `app.js` or `app.py` at its top:

   ```sh
   lemmas --deploy http://DEPLOY-SERVICE:8090 --key badge.key --as badge deploy .
   ```

3. **Try it.** The gateway finds a function by the first label of the
   request's Host, so with your nodes behind `*.lemmas.example.com`:

   ```sh
   curl -s "https://badge.lemmas.example.com/home.svg?visitor=ada"     # views: 1
   curl -s "https://badge.lemmas.example.com/home.svg?visitor=ada"     # still 1: ada was counted this minute
   curl -s "https://badge.lemmas.example.com/home.svg?visitor=grace"   # views: 2
   curl -s  https://badge.lemmas.example.com/home.json                 # {"page":"home","views":2}
   ```

4. **Look at the state.** Outside the function, the `lemmas` tool reads and
   changes the same singletons. The function's own database is `fn:badge`:

   ```sh
   lemmas db singleton fn:badge counter home get           # {"state": {...}, "alarm": null}
   lemmas db singleton fn:badge counter home add '{"n": 100}'   # add 100 views by hand
   ```

## Exercises

1. Add `POST /PAGE/reset` that sets the count back to 0. A counter takes a
   negative `add`, so you could read it and add minus that. What goes wrong
   if two resets run at once? Fix it by keeping the count in a singleton of
   your own kind instead (`env.SINGLETONS.get("views", page)`), with
   `apply({$inc: {n: 1}})` for a view and `apply({$set: {n: 0}})` for a
   reset: each call runs alone, so a reset can't land in the middle of
   anything.
2. Count unique visitors instead of views: one count per visitor, ever.
   Use `env.SINGLETONS.get("seen", `${page}:${visitor}`).apply(...)` with a
   `when` that only matches the first time.
3. Make the badge's label a query parameter (`?label=downloads`). Escape
   it, because it goes into SVG.
