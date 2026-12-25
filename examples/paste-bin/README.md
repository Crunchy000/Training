# Paste bin

A function that stores pasted text and gives it a short address. The text
goes to **object storage**, and a **table** keeps an index of the pastes.
It's the usual split for files, images and uploads: bytes in objects, and
what you list, filter and sort in records.

| Request | Answer |
|---|---|
| `GET /` | a form, and the latest pastes |
| `POST /` | a paste from the form: 303 to it |
| `POST /api/pastes` | a paste: the text as the body, or JSON `{"text", "title"}`. 201 with its id and a token to delete it with |
| `GET /api/pastes` | the latest pastes |
| `GET /ID` | the text itself, `text/plain` |
| `GET /ID/info` | its record, and its object's size and ETag |
| `DELETE /ID?token=TOKEN` | 204: the object and the record are gone |

Code: [`app.js`](app.js) and [`app.py`](app.py), which do the same thing.

**Try it in the browser:** [JavaScript](https://crunchy000.github.io/Training/functions/#javascript/ex-paste-bin)
or [Python](https://crunchy000.github.io/Training/functions/#python/ex-paste-bin).
The Databases tab shows the records and the objects, and the Log shows
each object call.

## What it shows

- `env.OBJECTS`, the tenant's object storage, in the shape of a Cloudflare
  R2 binding: `put`, `get`, `head`, `delete` and `list`. In Python it's
  the module `lemmas_objects`, also reachable as `env.OBJECTS`.
- A **conditional put**: `onlyIf: {etagDoesNotMatch: "*"}` (Python:
  `if_none_match="*"`) writes only if there's no object at that key yet.
- `obj=N` on the tenant line: how many object calls each request may make.
- A table as the index: `Pastes`, sorted by time, looked up by id.
- Reading a form (`request.formData()`, or `parse_qs` in Python), and
  answering plain text and HTML.

## The code

### Text in an object, facts in a record

```js
await env.OBJECTS.put(`pastes/${id}`, bytes, {
  httpMetadata: { contentType: "text/plain; charset=utf-8" },
  onlyIf: { etagDoesNotMatch: "*" },
});
await env.TABLES.Pastes.create({ Paste: id, Title: title, Size: bytes.length, Lines: n, DeleteToken: token, Created: now });
```

A record is the wrong place for a 500 KB paste: records are read whole by
every select that matches them, and a call has size limits. An object is
just bytes under a key, up to the objects task's `max_mib` (8 MiB unless
the operator raises it), read only when it's asked for. The record holds
what the front page lists and sorts, so listing the latest 20 is one
select and no object reads.

Every function of a tenant shares its object storage, and no other
tenant can reach it. On Lab, the node's objects task holds the store's
keys and puts every key beneath the tenant's own prefix
(`s3://BUCKET/PREFIX/TENANT/pastes/...`). The function never sees the
store's credentials.

### Never overwrite

The id is 8 random characters. Two pastes drawing the same id is
unlikely, but it would silently replace someone's paste. The put says
"only if there's nothing there": with an object already at that key it
answers `null` (Python: `None`), and the loop draws another id. That's
S3's `If-None-Match: *`, done by the store, so it holds even with two
puts at the same moment on two nodes.

`onlyIf: {etagMatches: etag}` is the other condition: replace the object
only if it's still the version you read. That's how you'd add editing
without losing a change someone else made in the meantime.

### Reading

```js
const object = await env.OBJECTS.get(`pastes/${id}`);   // null if there's none
return new Response(object.body, { headers: { "content-type": "text/plain; charset=utf-8", etag: object.httpEtag } });
```

`head` gives the same fields (`size`, `etag`, `uploaded`, `httpMetadata`)
without the bytes, which is what `/ID/info` shows.

### Deleting

Making a paste answers a `deleteToken`, kept in its record. `DELETE
/ID?token=...` checks it, then deletes the object and the record. They're
two calls on two services, so a crash between them can leave a record
without its text. `GET /ID` answers 404 for that, and exercise 3 cleans
them up.

## Run it on Lab

1. **The tenant line** ([`registry.txt`](registry.txt)). Your node needs
   an objects task (`role=objects`), which an operator sets up with the
   bucket and its keys:

   ```text
   paste tenant=20 key=KEY code=/app db obj=20 jsrt paste
   ```

2. **Deploy** this folder: `lemmas --deploy http://DEPLOY-SERVICE:8090 --key
   paste.key --as paste deploy .`

3. **Try it:**

   ```sh
   P=https://paste.lab.example.com
   curl -s --data-binary @README.md -H 'content-type: text/plain' $P/api/pastes
   #   {"id": "q3ZpT0aX", "url": "/q3ZpT0aX", "size": 5631, "deleteToken": "..."}
   curl -s $P/q3ZpT0aX | head
   curl -s $P/q3ZpT0aX/info
   curl -s -X DELETE "$P/q3ZpT0aX?token=..."
   ```

4. **Look at the index** from outside: `lemmas db records fn:paste Pastes
   --sort -Created --fields Paste,Title,Size`.

## Exercises

1. Store the token's SHA-256 instead of the token
   (`crypto.subtle.digest("SHA-256", ...)`, or `hashlib.sha256` in
   Python), so the table never holds a working secret.
2. Expiring pastes: `?expires=1h` sets an `Expires` field, and `GET /ID`
   answers 410 Gone once it has passed.
3. A clean-up: `POST /admin/sweep` lists the objects (`list({prefix:
   "pastes/", cursor})`, page by page) and deletes any without a record,
   and the other way round. Take a lock so two sweeps never run at once.
4. Raw uploads of any type: keep the request's `content-type` on the
   object (`httpMetadata.contentType`) and answer it back on `GET /ID`.
   What does a browser do with `text/html` from your domain? Answer
   `content-disposition: attachment` for anything but plain text.
