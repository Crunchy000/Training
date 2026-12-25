# Ticket booth

A function that sells a fixed number of seats, and never one more, however
many people buy at the same moment. It's the classic oversell bug. This
example shows two of Lab's tools for it, **conditional writes** and
**transactions**, both on tables.

| Request | Answer |
|---|---|
| `POST /events` `{"name", "seats"}` | 201 and the event |
| `GET /events/NAME` | `{name, seats, left, sold}` |
| `POST /events/NAME/tickets` `{"buyer"}` | 201 and the ticket, or 409 when sold out |
| `POST /events/NAME/refund` `{"buyer"}` | the seat back, or 404 if they have no ticket |
| `GET /events/NAME/tickets` | who has one |

Code: [`app.js`](app.js) and [`app.py`](app.py), which do the same thing.

## What it shows

- Two tables, `Events` (`Name`, `Seats`, `Left`) and `Tickets` (`Event`,
  `Buyer`).
- `env.DB.transaction([...])`: several calls, on several tables, all or
  nothing.
- An update with `increment` and `when` inside a transaction: take a seat
  only while one is left.
- The errors to expect and what they mean: `LEMMAS_CONDITION` (a `when` that
  didn't hold) and `LEMMAS_NOT_FOUND` (a record that isn't there), from
  `e.code` in both languages.

## The code

### The bug this avoids

The obvious sale reads the event, checks `Left > 0`, writes `Left - 1`,
then creates a ticket. With one seat left and two buyers at once, both read
`Left: 1`, both pass the check, and both get a ticket. A crash between the
two writes is the other way to get it wrong: a seat gone and no ticket for
it.

### A sale is one transaction

```js
const [seat, ticket] = await env.DB.transaction([
  { table: "Events", update: [{ id: ev.id, increment: { Left: -1 }, when: { Left: { ">": 0 } } }] },
  { table: "Tickets", create: [{ fields: { Event: name, Buyer: buyer } }] },
]);
```

A transaction is a list of calls in the REST API's JSON (`create`,
`update`, `upsert`, `delete`, `find`, `select`), and it answers their
results in order. The calls are committed together or not at all, so
there's never a seat gone without a ticket, or a ticket without a seat.
`env.DB` is the function's own database. In Python it's the same list,
passed to `env.DB.transaction(...)`.

The first call takes the seat:

- `increment: {Left: -1}` subtracts one inside the write, so two sales
  can't both read 1 and write 0.
- `when: {Left: {">": 0}}` is checked against the record as it is at that
  moment. If it doesn't hold, the call fails with `LEMMAS_CONDITION` (a 409),
  and since it's in a transaction, the ticket isn't created either.

If another node commits to the same event in the meantime, the commit
conflicts and the transaction runs again on the new value. That's what
makes the check and the change one step, even across nodes.

### A refund can't happen twice

```js
await env.DB.transaction([
  { table: "Tickets", delete: [ticket.id] },
  { table: "Events", update: [{ id: ev.id, increment: { Left: 1 } }] },
]);
```

Two refunds of the same ticket at once both find it, but only one can
delete it. The other's delete fails with `LEMMAS_NOT_FOUND`, so its whole
transaction fails, and the seat isn't given back twice.

### What a request sends is only a value

A refund finds the buyer's ticket, and the buyer comes from the request:

```js
const buyer = text(body.buyer);          // text of 1 to 200 characters, or null
if (!buyer) return json({ error: "whose ticket? give a buyer" }, 400);
const ticket = await env.TABLES.Tickets.where("Event", "=", name).filter("Buyer", "=", buyer).first();
```

JSON lets a request send an object where you expected text, such as
`{"buyer": {"!=": ""}}`. If that object reached a filter as it came, it
could be read as a condition, "any buyer at all", and refund someone
else's ticket. Two things stop it. The booth checks that the buyer is
text before using it, and answers 400 if it isn't. And `where` and
`filter` take the field, the operator and the value apart, and only
ever compare with the value: an object or a list there is refused before
the query is sent. The same check keeps an object out of the `Buyer`
field when a ticket is made.

### Errors

A failed call raises `DbError` in both languages, with `code` (`LAB_...`),
`kind` (`refused`, `retry` or `unknown`) and, for a transaction,
`statement`: which of its calls failed. `refused` means nothing was written. `retry` (a 503) means
certainly not applied, so it's safe to try again. `unknown` (a 504) means
the store didn't confirm the commit, so it may or may not have happened.
The booth catches the two codes it expects and lets anything else become a
500.

## Run it on Lab

1. **The tenant line** ([`registry.txt`](registry.txt)):

   ```text
   booth tenant=20 key=KEY code=/app db jsrt booth
   ```

2. **Deploy** this folder: `lemmas --deploy http://DEPLOY-SERVICE:8090 --key
   booth.key --as booth deploy .`

3. **Try to oversell it.** Make an event with 10 seats and send 50 buys
   at once:

   ```sh
   B=https://booth.lab.example.com
   curl -s -X POST $B/events -d '{"name": "launch", "seats": 10}'
   seq 50 | xargs -P 50 -I{} curl -s -o /dev/null -w '%{http_code}\n' \
     -X POST $B/events/launch/tickets -d '{"buyer": "buyer{}"}' | sort | uniq -c
   #   10 201
   #   40 409
   curl -s $B/events/launch          # {"left": 0, "sold": 10, ...}
   ```

4. **Check from outside.** `lemmas db` reads the function's database,
   `fn:booth`:

   ```sh
   lemmas db records fn:booth Tickets '{"Event": "launch"}' --fields Buyer | wc -l    # 10
   ```

5. **Snapshot before a sale opens.** If something goes wrong, you can put
   the database back exactly as it was:

   ```sh
   lemmas db snapshot fn:booth before-launch
   lemmas db restore fn:booth --from before-launch --yes
   ```

## Exercises

1. One ticket per buyer per event. Claim `launch:ada` with a singleton
   before the sale, as the [link shortener](../link-shortener/) claims
   slugs. What should happen to the claim if the sale then fails because
   the event is sold out?
2. Hold a seat for 5 minutes while someone pays: a sale makes a ticket
   with `Status: "held"` and `HeldUntil`, and a second call confirms it.
   What gives the seat back if they never pay? (Singletons can hold an
   alarm, but alarms don't fire yet, so for now, check on the next sale.)
3. Close sales for an event with a lock, so that only one admin job can
   run the close-out at a time: `env.SINGLETONS.lock(`close:${name}`).acquire({
   holder, leaseMs: 60000 })`.
