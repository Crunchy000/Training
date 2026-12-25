# Lab's core/guest/linux/python/cap/lib/lab_db.py (main, e3de38f), with
# only its link to the db task changed: the course's /dev/lab/db.
"""The function's databases (DOCSTORE.md; CAPABI.md, "Databases"): tables
of records in the shape of Airtable's API, and singletons.

Each call is one REST request on a link to the machine's db task
(`db_open`, call 89), which runs it on the native store in object storage,
on any node, and answers once its commit is stored. A call is all or
nothing; `transaction` makes several one. The function's line must say
`db` (its own database) or `db=NAME,...` (its tenant's, by name); each
request it serves may make 32 calls.

    import lab_db as db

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
error, stably, to match on ("LAB_NOT_FOUND", "LAB_INVALID", ...;
db/src/fail.rs), `.statement` is a transaction's call it failed on (from
1, or None) and `.hint` what to do about it, which the message ends with
too:

    try:
        tasks.find(record_id)
    except db.DbError as e:
        if e.code == "LAB_NOT_FOUND":
            ...

On a development machine (plain CPython, no core), with `LAB_DB_LOCAL`
set to a directory, every call runs on a store in files there instead,
through `lab --local` (its `lab db call`): the db task's calls, answers
and errors. The function's first database is `LAB_DB_FIRST` (a name, or
`fn:NAME`; default `fn:app`); `LAB_BIN` is the lab tool (default `lab` on
PATH):

    LAB_DB_LOCAL=.lab/db python3 -m pytest     # the handler's tests, on local files
"""

import json as _json
import os as _os
import time as _time

import wasi_http as _http

__all__ = ["DbError", "Database", "Table", "Query", "database", "table", "transaction", "Singleton", "Singletons", "singleton", "counter", "sequence", "limiter", "lock", "room"]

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


_open.device = "/dev/lab/db"  # the course's device for the db link (Lab's: db_open)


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
    """A call on the local store (LAB_DB_LOCAL): lab --local's answer,
    (status, JSON)."""
    name = _os.environ.get("LAB_DB_FIRST", "fn:app")
    import subprocess as _subprocess

    lab = _os.environ.get("LAB_BIN", "lab")
    req = {"method": method, "path": path}
    if body is not None:
        req["body"] = body
    try:
        r = _subprocess.run([lab, "--local-dir", _os.environ["LAB_DB_LOCAL"], "db", "call", name], input=_json.dumps(req).encode("utf-8"),
                            capture_output=True, timeout=timeout)
    except OSError as e:
        raise DbError(f"db: LAB_DB_LOCAL is set, but the lab tool ({lab}) did not run: {e}", "refused", "LAB_NO_TOOL", None,
                      "put lab on PATH, or name it in LAB_BIN (cargo build --release in core/tools/lab)") from None
    if not r.stdout.strip():
        raise DbError(f"db: {lab} --local: {r.stderr.decode('utf-8', 'replace').strip()}", "refused")
    j = _json.loads(r.stdout)
    return j.get("status", 0), j.get("body")


def _rest(method, path, body=None, timeout=60):
    if _os.environ.get("LAB_DB_LOCAL"):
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


_WHERE_OPS = ("=", "in", ">", ">=", "<", "<=")
_FILTER_OPS = ("=", "!=", ">", ">=", "<", "<=", "in", "notIn", "contains", "empty")
_NONE = object()


def _condition(what, ops, field, op, value):
    """(field, op, value), (field, value) for =, or (field, {op: value, ...}): {field: conditions}."""
    if not isinstance(field, str) or not field:
        raise TypeError(f"db: {what} takes (field, op, value)")
    if value is not _NONE:
        if not isinstance(op, str):
            raise TypeError(f"db: {what} takes (field, op, value): op is one of {' '.join(ops)}")
        c = {op: value}
    elif op is _NONE:
        raise TypeError(f"db: {what} takes (field, op, value)")
    else:
        c = op if isinstance(op, dict) else {"=": op}
    if not c:
        raise TypeError(f"db: {what} gives {field} a condition")
    for o in c:
        if o not in ops:
            if what == "where" and o in _FILTER_OPS:
                raise TypeError(f"db: where reads through an index, which {o} cannot: give it with .filter({field!r}, {o!r}, ...)")
            raise TypeError(f"db: {o} is not one of {what}'s conditions ({' '.join(ops)})")
    return {field: c}


class Query:
    """A table's query: one condition read through its field's index
    (where), any number checked on each record that index gives (filter),
    lowest or highest first along that index (order), and how many (limit).
    Each call gives a new query; all(), first(), pages() and iterating it
    read it.

        orders = (db.table("Orders")
            .where("Status", "=", "Paid")       # one only, read through Status's index
            .filter("Amount", ">", 100)         # any number, checked on each record
            .filter({"OR": [{"Notes": {"contains": "urgent"}}, {"Rush": True}]})
            .order("desc")                      # along where's field (an equality: the records' ids)
            .limit(50)
            .all())

    where takes =, in, or a range (>, >=, <, <=; both ends as
    where("Points", {">=": 3, "<": 9})); filter any condition of a select's
    filter, or a whole filter ({"OR": [...]}, {"NOT": {...}}). With no where
    the records are in the order they were made (a table with a primary
    field: its order). Sorting by another field, and totals, are the
    function's, or a rollup's."""

    def __init__(self, table, q=None):
        self.table = table
        self._q = dict(q or {"filters": ()})

    def _with(self, **change):
        return Query(self.table, {**self._q, **change})

    def where(self, field, op=_NONE, value=_NONE):
        if "where" in self._q:
            raise TypeError("db: a query has one where, read through its field's index: give the rest with .filter")
        return self._with(where=_condition("where", _WHERE_OPS, field, op, value))

    def filter(self, field, op=_NONE, value=_NONE):
        if isinstance(field, dict) and op is _NONE:
            f = field
        else:
            f = _condition("filter", _FILTER_OPS, field, op, value)
        return self._with(filters=(*self._q["filters"], f))

    def order(self, direction="asc"):
        if direction not in ("asc", "desc"):
            raise TypeError(f'db: order is "asc" or "desc", not {direction!r}')
        return self._with(order=direction)

    def limit(self, n):
        if not isinstance(n, int) or isinstance(n, bool) or n < 1:
            raise TypeError("db: limit is a whole number, 1 or more")
        return self._with(limit=n)

    def fields(self, *names):
        """Only these fields of each record."""
        return self._with(fields=[n for x in names for n in ([x] if isinstance(x, str) else x)])

    def to_select(self):
        """The select it is, as the db task takes it (a transaction's {"table", "select"})."""
        q = self._q
        s = {"order": q.get("order", "asc")}
        if "where" in q:
            s["where"] = q["where"]
        fs = q["filters"]
        if fs:
            s["filter"] = fs[0] if len(fs) == 1 else {"AND": list(fs)}
        if "limit" in q:
            s["maxRecords"] = q["limit"]
            s["pageSize"] = min(q["limit"], 100)
        if "fields" in q:
            s["fields"] = q["fields"]
        return s

    def page(self, offset=None):
        """One page: {"records", "offset" (none: the last), "cost"}."""
        body = self.to_select()
        if offset is not None:
            body["offset"] = offset
        return _rest("POST", self.table.path + "/listRecords", body)

    def pages(self):
        """Each page's records, in turn."""
        off = None
        while True:
            p = self.page(off)
            yield p["records"]
            off = p.get("offset")
            if off is None:
                return

    def __iter__(self):
        for page in self.pages():
            yield from page

    def all(self):
        return [r for page in self.pages() for r in page]

    def first(self):
        """The first record, or None."""
        rs = self.limit(1).page()["records"]
        return rs[0] if rs else None

    def __repr__(self):
        return f"Query({self.table!r}, {self.to_select()!r})"


class Table:
    """A table of records: create, find, update, replace, upsert, delete,
    select (a page), iterate (every page) and all; and a query (`Query`):
    where, filter, order, limit."""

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
        With when, written only while the filter holds of the record (else DbError, code LAB_CONDITION)."""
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

    def where(self, field, op=_NONE, value=_NONE):
        """A query (`Query`) whose one condition read through an index is this."""
        return Query(self).where(field, op, value)

    def filter(self, field, op=_NONE, value=_NONE):
        """A query (`Query`) with this condition checked on each record."""
        return Query(self).filter(field, op, value)

    def order(self, direction="asc"):
        return Query(self).order(direction)

    def limit(self, n):
        return Query(self).limit(n)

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
