// A ticket booth: events with a fixed number of seats, and tickets that
// must never be sold past them, however many people buy at once.
//
//   POST /events {"name", "seats"}            an event (Events: Name, Seats, Left)
//   GET  /events/NAME                         how many are left
//   POST /events/NAME/tickets {"buyer"}       buy one: 201, or 409 when sold out
//   POST /events/NAME/refund {"buyer"}        give one back
//   GET  /events/NAME/tickets                 who has one
//
// A sale is two writes, one less seat and one more ticket, in one
// transaction: both happen or neither does. The seat is taken with a
// condition, `Left > 0`, checked in the same transaction.

const json = (v, status = 200) => Response.json(v, { status });

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const [top, name, what] = url.pathname.split("/").filter(Boolean).map(decodeURIComponent);
    // What a request sends is checked before it is used: the body is an
    // object, and a name or a buyer is text (never an object or a list,
    // which a query would refuse and a record would keep as it came).
    const sent = request.method === "POST" ? await request.json().catch(() => null) : null;
    const body = sent && typeof sent === "object" && !Array.isArray(sent) ? sent : {};
    const text = (v) => (typeof v === "string" && v.length > 0 && v.length <= 200 ? v : null);
    if (top !== "events") return json({ try: ["POST /events", "POST /events/NAME/tickets"] }, 404);

    if (!name && request.method === "POST") {
      const seats = Number(body.seats);
      const called = text(body.name);
      if (!called || !Number.isInteger(seats) || seats < 1) return json({ error: "an event has a name and a whole number of seats" }, 400);
      if (await eventNamed(env, called)) return json({ error: `${called} exists` }, 409);
      const ev = await env.TABLES.Events.create({ Name: called, Seats: seats, Left: seats });
      return json(show(ev), 201);
    }

    const ev = name && (await eventNamed(env, name));
    if (!ev) return json({ error: `no event ${name}` }, 404);

    if (!what && request.method === "GET") return json(show(ev));

    if (what === "tickets" && request.method === "GET") {
      const tickets = await env.TABLES.Tickets.where("Event", "=", name).all();
      return json({ event: name, tickets: tickets.map((t) => ({ id: t.id, buyer: t.fields.Buyer })) });
    }

    if (what === "tickets" && request.method === "POST") {
      const buyer = text(body.buyer);
      if (!buyer) return json({ error: "who is buying? give a buyer" }, 400);
      try {
        const [seat, ticket] = await env.DB.transaction([
          // One less seat, only if one is left: checked and changed in one step.
          { table: "Events", update: [{ id: ev.id, increment: { Left: -1 }, when: { Left: { ">": 0 } } }] },
          { table: "Tickets", create: [{ fields: { Event: name, Buyer: buyer } }] },
        ]);
        return json({ ticket: ticket.records[0].id, buyer, left: seat.records[0].fields.Left }, 201);
      } catch (e) {
        // The condition failed, so nothing of the transaction was written.
        if (e.code === "LEMMAS_CONDITION") return json({ error: `${name} is sold out` }, 409);
        throw e;
      }
    }

    if (what === "refund" && request.method === "POST") {
      // The buyer is text, and is only ever compared with: an object sent
      // in its place ({"buyer": {"!=": ""}}) must not come to mean "any
      // buyer" and refund someone else's ticket.
      const buyer = text(body.buyer);
      if (!buyer) return json({ error: "whose ticket? give a buyer" }, 400);
      const ticket = await env.TABLES.Tickets.where("Event", "=", name).filter("Buyer", "=", buyer).first();
      if (!ticket) return json({ error: `${buyer} has no ticket for ${name}` }, 404);
      try {
        // Delete the ticket and give the seat back, together. Two refunds at
        // once both find the ticket, but only one can delete it: the other's
        // transaction fails whole, and its seat isn't given back twice.
        const [, seat] = await env.DB.transaction([
          { table: "Tickets", delete: [ticket.id] },
          { table: "Events", update: [{ id: ev.id, increment: { Left: 1 } }] },
        ]);
        return json({ refunded: ticket.id, left: seat.records[0].fields.Left });
      } catch (e) {
        if (e.code === "LEMMAS_NOT_FOUND") return json({ error: "that ticket was just refunded" }, 409);
        throw e;
      }
    }

    return json({ error: "not found" }, 404);
  },
};

async function eventNamed(env, name) {
  return env.TABLES.Events.where("Name", "=", name).first();
}

const show = (ev) => ({ name: ev.fields.Name, seats: ev.fields.Seats, left: ev.fields.Left, sold: ev.fields.Seats - ev.fields.Left });
