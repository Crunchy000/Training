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
    const body = request.method === "POST" ? await request.json().catch(() => ({})) : {};
    if (top !== "events") return json({ try: ["POST /events", "POST /events/NAME/tickets"] }, 404);

    if (!name && request.method === "POST") {
      const seats = Number(body.seats);
      if (!body.name || !Number.isInteger(seats) || seats < 1) return json({ error: "an event has a name and a whole number of seats" }, 400);
      if (await eventNamed(env, body.name)) return json({ error: `${body.name} exists` }, 409);
      const ev = await env.TABLES.Events.create({ Name: body.name, Seats: seats, Left: seats });
      return json(show(ev), 201);
    }

    const ev = name && (await eventNamed(env, name));
    if (!ev) return json({ error: `no event ${name}` }, 404);

    if (!what && request.method === "GET") return json(show(ev));

    if (what === "tickets" && request.method === "GET") {
      const tickets = await env.TABLES.Tickets.select({ filter: { Event: name } }).all();
      return json({ event: name, tickets: tickets.map((t) => ({ id: t.id, buyer: t.fields.Buyer })) });
    }

    if (what === "tickets" && request.method === "POST") {
      if (!body.buyer) return json({ error: "who is buying? give a buyer" }, 400);
      try {
        const [seat, ticket] = await env.DB.transaction([
          // One less seat, only if one is left: checked and changed in one step.
          { table: "Events", update: [{ id: ev.id, increment: { Left: -1 }, when: { Left: { ">": 0 } } }] },
          { table: "Tickets", create: [{ fields: { Event: name, Buyer: body.buyer } }] },
        ]);
        return json({ ticket: ticket.records[0].id, buyer: body.buyer, left: seat.records[0].fields.Left }, 201);
      } catch (e) {
        // The condition failed, so nothing of the transaction was written.
        if (e.code === "LEMMAS_CONDITION") return json({ error: `${name} is sold out` }, 409);
        throw e;
      }
    }

    if (what === "refund" && request.method === "POST") {
      const [ticket] = await env.TABLES.Tickets.select({ filter: { Event: name, Buyer: body.buyer ?? "" }, maxRecords: 1 }).firstPage();
      if (!ticket) return json({ error: `${body.buyer} has no ticket for ${name}` }, 404);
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
  const [ev] = await env.TABLES.Events.select({ filter: { Name: name }, maxRecords: 1 }).firstPage();
  return ev;
}

const show = (ev) => ({ name: ev.fields.Name, seats: ev.fields.Seats, left: ev.fields.Left, sold: ev.fields.Seats - ev.fields.Left });
