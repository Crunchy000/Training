# Lemmas's core/guest/linux/python/cap/lib/lemmas_db.py (main, e3de38f), with
# only its link to the db task changed: the course's /dev/lemmas/db.
"""The function's databases (DOCSTORE.md; CAPABI.md, "Databases"): tables
of records in the shape of Airtable's API, and singletons.

Each call is one REST request on a link to the machine's db task
(`db_open`, call 89), which runs it on the native store in object storage,
on any node, and answers once its commit is stored. A call is all or
nothing; `transaction` makes several one. The function's line must say
`db` (its own database) or `db=NAME,...` (its tenant's, by name); each
request it serves may make 32 calls.

    import lemmas_db as db

    def handle(request):
        tasks = db.table("Tasks")                     # or db.database("shop").table("Tasks")
        r = tasks.create({"Name": "ship", "Points": 3})
        tasks.update(r["id"], {"Points": 5})
        tasks.all(filter={"Points": {">": 2}}, sort=[{"field": "Points", "direction": "desc"}])
        db.counter("hits").add()                      # a singleton: 1, 2, 3, ...

A record is {"id", "createdTime", "fields"}. A call that fails raises
`DbError`: `.kind` is "refused" (its own error; nothing of it kept),
"retry" (certainly not applied; tried twice more here first, then raised,
with `.retryable` true) or "unknown" (the store did not confirm the commit:
it may or may not have been applied). From the db task, `.code` names the
error, stably, to match on ("LEMMAS_NOT_FOUND", "LEMMAS_INVALID", ...;
db/src/fail.rs), `.statement` is a transaction's call it failed on (from
1, or None) and `.hint` what to do about it, which the message ends with
too:

    try:
        tasks.find(record_id)
    except db.DbError as e:
        if e.code == "LEMMAS_NOT_FOUND":
            ...

On a development machine (plain CPython, no core), with `LEMMAS_DB_LOCAL`
set to a directory, every call runs on a store in files there instead,
through `lemmas --local` (its `lemmas db call`): the db task's calls, answers
and errors. The function's first database is `LEMMAS_DB_FIRST` (a name, or
`fn:NAME`; default `fn:app`); `LEMMAS_BIN` is the lemmas tool (default `lemmas` on
PATH):

    LEMMAS_DB_LOCAL=.lemmas/db python3 -m pytest     # the handler's tests, on local files
"""

import json as _json
import os as _os
import time as _time

import wasi_http as _http

__all__ = ["DbError", "Database", "Table", "database", "table", "transaction", "Singleton", "Singletons", "singleton", "counter", "sequence", "limiter", "lock", "room"]

_EAGAIN, _EBUSY, _EDQUOT, _ENOTCAPABLE = 6, 10, 19, 76


class DbError(Exception):
    """A call the db task refused, or could not confirm: `kind` says
    which ("refused", "retry", "unknown")."""

    def __init__(self, message, kind, code=None, statement=None, hint=None):
        super().__init__(f"{message}. Hint: {hint}" if hint else message)
        self.kind = kind
        self.retryable = kind == "retry"
        self.code = code
        self.statement = statement
        self.hint = hint


def _open():
    pass


_open.device = "/dev/lemmas/db"  # the course's device for the db link (Lemmas's: db_open)


class Database:
    """One of the function's databases (`database(name)`; `None`: its
    first): its tables, transactions and singletons."""

    def __init__(self, name=None):
        if name is not None and not (isinstance(name, str) and 0 < len(name) <= 64 and all(c in "abcdefghijklmnopqrstuvwxyz0123456789-" for c in name)):
            raise TypeError("db: a database's name is 1 to 64 of a-z, 0-9 and -")
        self.name = name

    def database(self, name):
        return database(name)

    def table(self, name):
        """A table of records in this database (`Table`)."""
        return Table(name, self.name)

    def transaction(self, calls):
        """Several tables' calls in one transaction, all or nothing (each
        {"table", "create" | "update" | "upsert" | "delete" | "find" |
        "select", ...}, DOCSTORE.md): their answers, in order."""
        return _transaction(calls, self.name)

    def singleton(self, kind, name):
        """A singleton of this database (`Singleton`)."""
        return Singleton(kind, name, self.name)

    @property
    def singletons(self):
        """This database's singletons by kind (`Singletons`), as JS's
        `env.DATABASES.shop.singletons`."""
        return Singletons(self.name)

    def __getitem__(self, name):
        return self.table(name)

    def __repr__(self):
        return f"Database({self.name!r})"


_dbs = {}


def database(name=None):
    """The function's database `name` (one its line's `db=` names, or its
    own name for its own database); `None`: its first."""
    if name not in _dbs:
        _dbs[name] = Database(name)
    return _dbs[name]


# ---- Tables of records (DOCSTORE.md, "The API"), in the shape of
# Airtable's API: each call one REST request on the db link
# (/v0/BASE/TABLE...), run on the native store and answered once stored.
# A record is {"id", "createdTime", "fields"}; a field set to None is
# emptied.
#
#     tasks = db.table("Tasks")                 # or db.database("shop").table("Tasks")
#     r = tasks.create({"Name": "ship", "Points": 3})
#     tasks.update(r["id"], {"Points": 5})
#     tasks.find(r["id"])
#     tasks.all(filter={"Points": {">": 2}}, sort=[{"field": "Points", "direction": "desc"}])
#     for page in tasks.iterate(page_size=50): ...
#     tasks.upsert([{"fields": {"Name": "ship", "Points": 8}}], fields_to_merge_on=["Name"])
#     tasks.delete(r["id"])
#     db.transaction([{"table": "Tasks", "create": [...]}, {"table": "Log", "create": [...]}])

def _base(db):
    return "/v0/" + ("_" if db is None else _quote(db))


def _quote(s):
    from urllib.parse import quote
    return quote(s, safe="")


def _local(method, path, body, timeout):
    """A call on the local store (LEMMAS_DB_LOCAL): lemmas --local's answer,
    (status, JSON)."""
    name = _os.environ.get("LEMMAS_DB_FIRST", "fn:app")
    import subprocess as _subprocess

    lemmas = _os.environ.get("LEMMAS_BIN", "lemmas")
    req = {"method": method, "path": path}
    if body is not None:
        req["body"] = body
    try:
        r = _subprocess.run([lemmas, "--local-dir", _os.environ["LEMMAS_DB_LOCAL"], "db", "call", name], input=_json.dumps(req).encode("utf-8"),
                            capture_output=True, timeout=timeout)
    except OSError as e:
        raise DbError(f"db: LEMMAS_DB_LOCAL is set, but the lemmas tool ({lemmas}) did not run: {e}", "refused", "LEMMAS_NO_TOOL", None,
                      "put lemmas on PATH, or name it in LEMMAS_BIN (cargo build --release in core/tools/lemmas)") from None
    if not r.stdout.strip():
        raise DbError(f"db: {lemmas} --local: {r.stderr.decode('utf-8', 'replace').strip()}", "refused")
    j = _json.loads(r.stdout)
    return j.get("status", 0), j.get("body")


def _rest(method, path, body=None, timeout=60):
    if _os.environ.get("LEMMAS_DB_LOCAL"):
        status, j = _local(method, path, body, timeout)
        if status == 200:
            return j
        raise DbError(f"db: {j.get('error')}", j.get("kind", "unknown"), j.get("code"), j.get("statement"), j.get("hint"))
    b = b"" if body is None else _json.dumps(body, separators=(",", ":")).encode("utf-8")
    wire = f"{method} {path} HTTP/1.1\r\ncontent-type: application/json\r\ncontent-length: {len(b)}\r\n\r\n".encode("utf-8") + b
    tries = 0
    while True:
        status, _, answer = _http._down(_http._exchange(wire, timeout, opener=_open))
        try:
            j = _json.loads(answer)
        except ValueError:
            raise DbError(f"db: an answer that is not JSON ({status})", "unknown") from None
        if status == 200:
            return j
        if j.get("kind") == "retry" and tries < 2:
            tries += 1
            continue
        raise DbError(f"db: {j.get('error')}", j.get("kind", "unknown"), j.get("code"), j.get("statement"), j.get("hint"))


def _transaction(calls, db=None):
    if not isinstance(calls, list) or not calls:
        raise TypeError("db: transaction takes a non-empty list of calls")
    return _rest("POST", _base(db) + "/batch", {"calls": calls})["results"]


class Table:
    """A table of records: create, find, update, replace, upsert, delete,
    select (a page), iterate (every page) and all."""

    def __init__(self, name, db=None):
        if not isinstance(name, str) or not 0 < len(name.encode("utf-8")) <= 64 or "\0" in name:
            raise TypeError("db: a table's name is 1 to 64 bytes")
        self.name = name
        self.db = db
        self.path = f"{_base(db)}/{_quote(name)}"

    def create(self, x):
        """create(fields) -> the record; create([fields, ...]) -> records (10 at most)."""
        if isinstance(x, list):
            recs = [{"fields": r["fields"]} if isinstance(r, dict) and isinstance(r.get("fields"), dict) and len(r) == 1 else {"fields": r} for r in x]
            return _rest("POST", self.path, {"records": recs})["records"]
        if not isinstance(x, dict):
            raise TypeError("db: create takes a record's fields, or a list of them")
        return _rest("POST", self.path, {"fields": x})

    def find(self, record_id):
        return _rest("GET", f"{self.path}/{_quote(record_id)}")

    def _change(self, method, a, b, when=None):
        if isinstance(a, list):
            return _rest(method, self.path, {"records": a})["records"]
        if not isinstance(a, str) or not isinstance(b, dict):
            raise TypeError("db: update takes (id, fields) or [{id, fields}, ...]")
        body = {"fields": b}
        if when is not None:
            body["when"] = when
        return _rest(method, f"{self.path}/{_quote(a)}", body)

    def update(self, a, b=None, when=None):
        """update(id, fields, when=filter) -> the record; update([{"id", "fields", "increment", "when"}, ...]) -> records.
        With when, written only while the filter holds of the record (else DbError, code LEMMAS_CONDITION)."""
        return self._change("PATCH", a, b, when)

    def replace(self, a, b=None, when=None):
        return self._change("PUT", a, b, when)

    def increment(self, id, by, when=None):
        """increment(id, {"Field": n, ...}, when=filter) -> the record, with the new values: added in one
        transaction, so none is lost to another's (an empty field counts as 0)."""
        if not isinstance(id, str) or not isinstance(by, dict) or not all(isinstance(n, (int, float)) and not isinstance(n, bool) for n in by.values()):
            raise TypeError("db: increment takes (id, {field: number, ...})")
        body = {"increment": by}
        if when is not None:
            body["when"] = when
        return _rest("PATCH", f"{self.path}/{_quote(id)}", body)

    def upsert(self, records, fields_to_merge_on, replace=False):
        """-> {"records", "createdRecords", "updatedRecords"}"""
        return _rest("PUT" if replace else "PATCH", self.path, {"records": records, "performUpsert": {"fieldsToMergeOn": list(fields_to_merge_on)}})

    def delete(self, x):
        """delete(id) -> {"id", "deleted"}; delete([ids]) -> a list of them."""
        if isinstance(x, list):
            return _rest("DELETE", self.path + "?" + "&".join("records[]=" + _quote(i) for i in x))["records"]
        return _rest("DELETE", f"{self.path}/{_quote(x)}")

    def select(self, filter=None, sort=None, fields=None, max_records=None, page_size=None, offset=None):
        """One page: {"records": [...], "offset"} (no offset: the last)."""
        q = {}
        for k, v in (("filter", filter), ("sort", sort), ("fields", fields), ("maxRecords", max_records), ("pageSize", page_size), ("offset", offset)):
            if v is not None:
                q[k] = v
        return _rest("POST", self.path + "/listRecords", q)

    def iterate(self, **kw):
        """Each page's records, in turn."""
        off = None
        while True:
            p = self.select(offset=off, **kw)
            yield p["records"]
            off = p.get("offset")
            if off is None:
                return

    def all(self, **kw):
        return [r for page in self.iterate(**kw) for r in page]

    def __repr__(self):
        return f"Table({self.name!r}{'' if self.db is None else ', db=' + repr(self.db)})"


def table(name):
    """A table of records in the function's first database."""
    return Table(name)


def transaction(calls):
    """Tables' calls in one transaction, on the function's first database."""
    return _transaction(calls)


# ---- Singletons (like Cloudflare's Durable Objects; DOCSTORE.md): one piece
# of state per kind and name, in the function's database, whose calls run one
# at a time, in order, wherever they come from. Answered once stored, or with
# answer="memory" as soon as they have run (a crash can lose those).
#
#     db.counter("hits").add()                                 # 1, 2, 3, ...
#     db.sequence("orders").next()                             # never the same number twice
#     db.limiter(ip, capacity=10, per_second=1).take()         # {"allowed", "remaining"}
#     lk = db.lock("nightly")
#     if lk.acquire(holder=me, lease_ms=60000)["ok"]: ...; lk.release(me)
#     db.room("lobby").merge({user: "here"})
#     db.singleton("game", "g1").apply({"$inc": {"score": 3}}, when={"over": {"$ne": True}})

class Singleton:
    """A singleton: add, next, take, acquire, release, merge, apply,
    set_alarm and get, each run after every call on it before."""

    def __init__(self, kind, name, db=None, capacity=None, per_second=None):
        for w, v in (("kind", kind), ("name", name)):
            if not isinstance(v, str) or not 0 < len(v.encode("utf-8")) <= 255 or "\0" in v:
                raise TypeError(f"db: a singleton's {w} is 1 to 255 bytes")
        self.kind, self.name, self.db = kind, name, db
        self.path = f"/singleton/{'_' if db is None else _quote(db)}/{_quote(kind)}/{_quote(name)}"
        self._limit = {"capacity": capacity, "perSecond": per_second}

    def call(self, op, answer=None, **args):
        body = {"op": op, **args}
        if answer is not None:
            body["answer"] = answer
        return _rest("POST", self.path, body)

    def get(self):
        """{"state", "alarm"}, in turn with the other calls."""
        return _rest("GET", self.path)

    def add(self, n=1, answer=None):
        return self.call("add", answer, n=n)

    def next(self, answer=None):
        return self.call("next", answer)

    def take(self, cost=1, answer=None):
        return self.call("take", answer, cost=cost, **self._limit)

    def acquire(self, holder, lease_ms, answer=None):
        return self.call("acquire", answer, holder=holder, leaseMs=lease_ms)

    def release(self, holder, answer=None):
        return self.call("release", answer, holder=holder)

    def merge(self, patch, answer=None):
        return self.call("merge", answer, patch=patch)

    def apply(self, update, when=None, answer=None):
        """Update operators ($set, $inc, $push, ...) on the state, if it
        matches `when`: {"applied", "state"}."""
        return self.call("apply", answer, update=update, when=when)

    def set_alarm(self, at, answer=None):
        """at: unix ms, or None to clear it."""
        return self.call("setAlarm", answer, at=at)

    def __repr__(self):
        return f"Singleton({self.kind!r}, {self.name!r}{'' if self.db is None else ', db=' + repr(self.db)})"


def singleton(kind, name):
    return Singleton(kind, name)


def counter(name):
    return Singleton("counter", name)


def sequence(name):
    return Singleton("sequence", name)


def limiter(name, capacity, per_second):
    return Singleton("limiter", name, capacity=capacity, per_second=per_second)


def lock(name):
    return Singleton("lock", name)


def room(name):
    return Singleton("room", name)


class Singletons:
    """A database's singletons by kind, as JS's `env.SINGLETONS`:
    `counter("hits")`, `sequence`, `limiter(name, capacity, per_second)`,
    `lock`, `room`, and `get(kind, name)` for any kind."""

    __slots__ = ("db",)

    def __init__(self, db=None):
        self.db = db

    def get(self, kind, name):
        return Singleton(kind, name, self.db)

    def counter(self, name):
        return Singleton("counter", name, self.db)

    def sequence(self, name):
        return Singleton("sequence", name, self.db)

    def limiter(self, name, capacity, per_second):
        return Singleton("limiter", name, self.db, capacity=capacity, per_second=per_second)

    def lock(self, name):
        return Singleton("lock", name, self.db)

    def room(self, name):
        return Singleton("room", name, self.db)

    def __repr__(self):
        return f"Singletons({self.db!r})"
