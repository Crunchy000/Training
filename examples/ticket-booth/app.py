"""A ticket booth: events with a fixed number of seats, and tickets that
must never be sold past them, however many people buy at once.

  POST /events {"name", "seats"}            an event (Events: Name, Seats, Left)
  GET  /events/NAME                         how many are left
  POST /events/NAME/tickets {"buyer"}       buy one: 201, or 409 when sold out
  POST /events/NAME/refund {"buyer"}        give one back
  GET  /events/NAME/tickets                 who has one

A sale is two writes, one less seat and one more ticket, in one
transaction: both happen or neither does. The seat is taken with a
condition, `Left > 0`, checked in the same transaction.
"""

from urllib.parse import unquote

from lemmas_db import DbError


def handle(request, env):
    top, name, what = ([unquote(p) for p in request.path.split("/") if p] + [None, None, None])[:3]
    body = {}
    if request.method == "POST":
        try:
            body = request.json() or {}
        except ValueError:
            pass
    if top != "events":
        return {"try": ["POST /events", "POST /events/NAME/tickets"]}, 404

    if not name and request.method == "POST":
        seats = body.get("seats")
        if not body.get("name") or not isinstance(seats, int) or seats < 1:
            return {"error": "an event has a name and a whole number of seats"}, 400
        if event_named(env, body["name"]):
            return {"error": f"{body['name']} exists"}, 409
        ev = env.TABLES.Events.create({"Name": body["name"], "Seats": seats, "Left": seats})
        return show(ev), 201

    ev = event_named(env, name) if name else None
    if not ev:
        return {"error": f"no event {name}"}, 404

    if not what and request.method == "GET":
        return show(ev)

    if what == "tickets" and request.method == "GET":
        tickets = env.TABLES.Tickets.all(filter={"Event": name})
        return {"event": name, "tickets": [{"id": t["id"], "buyer": t["fields"]["Buyer"]} for t in tickets]}

    if what == "tickets" and request.method == "POST":
        buyer = body.get("buyer")
        if not buyer:
            return {"error": "who is buying? give a buyer"}, 400
        try:
            seat, ticket = env.DB.transaction([
                # One less seat, only if one is left: checked and changed in one step.
                {"table": "Events", "update": [{"id": ev["id"], "increment": {"Left": -1}, "when": {"Left": {">": 0}}}]},
                {"table": "Tickets", "create": [{"fields": {"Event": name, "Buyer": buyer}}]},
            ])
        except DbError as e:
            # The condition failed, so nothing of the transaction was written.
            if e.code == "LEMMAS_CONDITION":
                return {"error": f"{name} is sold out"}, 409
            raise
        return {"ticket": ticket["records"][0]["id"], "buyer": buyer, "left": seat["records"][0]["fields"]["Left"]}, 201

    if what == "refund" and request.method == "POST":
        found = env.TABLES.Tickets.all(filter={"Event": name, "Buyer": body.get("buyer", "")}, max_records=1)
        if not found:
            return {"error": f"{body.get('buyer')} has no ticket for {name}"}, 404
        ticket = found[0]
        try:
            # Delete the ticket and give the seat back, together. Two refunds at
            # once both find the ticket, but only one can delete it: the other's
            # transaction fails whole, and its seat isn't given back twice.
            _, seat = env.DB.transaction([
                {"table": "Tickets", "delete": [ticket["id"]]},
                {"table": "Events", "update": [{"id": ev["id"], "increment": {"Left": 1}}]},
            ])
        except DbError as e:
            if e.code == "LEMMAS_NOT_FOUND":
                return {"error": "that ticket was just refunded"}, 409
            raise
        return {"refunded": ticket["id"], "left": seat["records"][0]["fields"]["Left"]}

    return {"error": "not found"}, 404


def event_named(env, name):
    found = env.TABLES.Events.all(filter={"Name": name}, max_records=1)
    return found[0] if found else None


def show(ev):
    f = ev["fields"]
    return {"name": f["Name"], "seats": f["Seats"], "left": f["Left"], "sold": f["Seats"] - f["Left"]}
