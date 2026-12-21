# Table explorer

HTML pages to look through a database's tables and change what's in
them: a list of tables with how many records each has, a page of records
at a time with a column for each field, sorting by any column, a JSON
filter, and each record as JSON in a form to save or delete. It's the
kind of tool you want beside any app that keeps tables: give it the app's
database and see what the app wrote.

| Request | Answer |
|---|---|
| `GET /` | the tables `EXPLORE` names, with their counts, and a box to open any table |
| `GET /t/TABLE` | 20 records: `?sort=FIELD&dir=asc\|desc`, `?filter=JSON`, `?offset=` for the next page |
| `POST /t/TABLE` | a new record, from a form's `fields` (JSON): 303 to it |
| `GET /t/TABLE/ID` | one record, its fields as JSON in a form |
| `POST /t/TABLE/ID` | `action=save` replaces its fields, `action=delete` deletes it: 303 back |
| `POST /seed` | Authors and Books to look at, if Books is empty |

Code: [`app.js`](app.js) and [`app.py`](app.py), the same app in each
language, on the plain API with no framework.

**Try it in the browser:** [the course page](https://crunchy000.github.io/Lab/functions/#javascript/ex-table-explorer).
Seed it, then click around: sort by a column, filter, open a record,
change it and save. Every page wants the admin password, so the address
carries it: `http://admin:lemmas@tables.lemmas.test/`.

## What it shows

- **Paging with offsets.** A select answers at most 100 records and an
  `offset` when there are more. The explorer asks for 20 and puts the
  offset in its "Next page" link.
- **Columns from the records.** Tables have no schema: a record has
  whatever fields it was given. The columns are every field on the page,
  in the order first seen.
- **Sorts and filters** as the db task takes them, from the address.
- **`replace` rather than `update`**, so that the JSON in the form is the
  whole record and a field taken out of it is emptied.
- **The db task's error codes**: a filter it can't read is `LEMMAS_INVALID`
  (400 here), a record that isn't there is `LEMMAS_NOT_FOUND` (404).
- **Basic credentials** checked against the function's environment, in
  time that doesn't depend on the guess.

## The code

### Which tables?

Lemmas has no call that lists a database's tables: a table comes to be on
its first record, and the API reads and writes records. So the function's
environment names the ones to list:

```text
EXPLORE=Books,Authors
```

and `GET /t?name=Anything` opens any other. Each table's count is one
page of ids (`fields: []` asks for no fields), so it's exact up to 100
and "100+" past that. Counting more would mean reading every page.

```js
const p = await env.TABLES[name].select({ fields: [], pageSize: 100 }).page();
const count = p.offset ? "100+" : String(p.records.length);
```

In Python it's the same call, and `select` answers the page:

```python
p = env.TABLES[name].select(fields=[], page_size=100)
count = "100+" if p.get("offset") else str(len(p["records"]))
```

### A page of records

```js
const opts = { pageSize: 20 };
if (filterText) opts.filter = JSON.parse(filterText);    // {"Year": {">": 1970}}
if (sort) opts.sort = [{ field: sort, direction: dir }];
const { records, offset } = await table.select(opts).page(q.get("offset") || undefined);
```

`select(opts)` is a query. `firstPage()`, `eachPage()` and `all()` (as in
Airtable's JS client) read it in the usual ways, and `page(offset)`
answers one page with the `offset` for the next. Python's
`table.select(...)` answers one page; `iterate` and `all` go through all
of them.

The offset is the db task's own and meant to be passed back as it is.
Unsorted, records come in the order they were made and the next page
starts after the last one shown, so a record made while you read is
neither shown twice nor missed. Sorted, the next page skips the ones
before it.

The page has a "Next page" link and a "First page" link, but no
"Previous". An offset only goes forward. To go back, keep the offsets
you've seen (in the link, say) or start again.

### The columns

```js
const cols = [...new Set(records.flatMap((r) => Object.keys(r.fields)))];
```

A field that's empty (null, or never set) isn't in `fields` at all, so a
record without it shows an empty cell. Values that aren't text are shown
as JSON (`["utopia","physics"]`), cut at 80 characters. Everything goes
through `esc()` before it reaches the HTML, because the explorer shows
whatever an app stored, including what its users typed.

### Changing a record

The record's page puts its fields in a textarea as JSON. Saving parses it
and replaces the fields:

```js
await table.replace(id, fields);
```

`update` would change only the fields given and leave the rest, so a
field you deleted from the JSON would still be there. `replace` keeps
exactly the fields given. A save that isn't a JSON object gets a 400 and
nothing is written.

Two people editing the same record will overwrite each other: the last
save wins. The exercises have a way to catch that.

### Errors

```js
} catch (err) {
  if (err instanceof DbError && err.code === "LEMMAS_INVALID") return html(page("Refused", ...), 400);
  if (err instanceof DbError && err.code === "LEMMAS_NOT_FOUND") return html(page("Not found", ...), 404);
  throw err;
}
```

A filter on an operator the db task doesn't know, such as `{"Year":
{"~": 1}}`, comes back as `LEMMAS_INVALID` with a hint saying what it takes.
The explorer shows the message rather than a 500, so a typo in a filter
is easy to fix. Codes are stable, so match on them, not on the words.

## Run it on Lemmas

1. **The tenant line** ([`registry.txt`](registry.txt)), with an `env=`
   file:

   ```text
   tables tenant=20 key=KEY code=/app db env=/secrets/20/tables.env jsrt tables
   ```

   ```text
   ADMIN_USER=admin
   ADMIN_PASSWORD=a long random one
   EXPLORE=Books,Authors
   ```

   To look at the blogs' database, put `db=blog` instead of `db` on the
   line and `EXPLORE=Posts,Comments` in the file. `env.TABLES` is the
   line's first database, so nothing in the code changes. The explorer
   can change and delete anything there, so give it its own strong
   password.

2. **Deploy** this folder (the line says which file runs: `jsrt tables`
   for `app.js`, or `python /app/app.py`):

   ```sh
   lemmas --deploy http://DEPLOY-SERVICE:8090 --key tables.key --as tables deploy .
   ```

3. **Open** `https://tables.lemmas.example.com/` in a browser. It asks for
   the user and password.

From a terminal, `lemmas db records DB TABLE` and `lemmas db list` show the
same records without a function. The explorer is for when you want to
click, or to let someone without the tenant's key look.

## Exercises

1. Catch an edit that would overwrite someone else's. Put the record's
   fields as they were in a hidden input, and save with
   `replace(id, fields, {when: ...})`, a filter that each old field still
   has its old value. A `LEMMAS_CONDITION` (409) means someone else saved
   first: show both versions.
2. Download a table as CSV at `/t/TABLE.csv`, going through every page
   with `eachPage` (or `iterate` in Python). Which columns does a CSV get
   when records have different fields?
3. Add a "Previous page" link by carrying the offsets seen so far in the
   address.
4. Let the explorer look at more than one database: name them in the
   line (`db=blog,shop`), and pick one with `?db=` through
   `env.DATABASES[name].table(...)`.
