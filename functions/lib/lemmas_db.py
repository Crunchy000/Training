# Lab's core/guest/linux/python/cap/lib/lemmas_db.py (main, 403b764), with
# only its link to the db task changed: the course's /dev/lab/db.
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
        tasks.where("Status", "=", "open").filter("Points", ">", 2).order("desc").limit(20).all()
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

__all__ = ["DbError", "Database", "Table", "Query", "database", "table", "transaction", "Singleton", "Singletons", "singleton", "counter", "sequence", "limiter", "lock", "room", "Automations", "automations", "event_of", "attachment"]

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

    def rollup(self, name):
        """A rollup of one of this database's tables (`Rollup`)."""
        return Rollup(name, self.name)

    def rollups(self):
        """The rollups this database has: [{"name", "from", "by", ...}, ...]."""
        return _rest("GET", _base(self.name) + "/_rollups")["rollups"]

    def singleton(self, kind, name):
        """A singleton of this database (`Singleton`)."""
        return Singleton(kind, name, self.name)

    @property
    def singletons(self):
        """This database's singletons by kind (`Singletons`), as JS's
        `env.DATABASES.shop.singletons`."""
        return Singletons(self.name)

    @property
    def automations(self):
        """This database's automations (`Automations`)."""
        return Automations(self.name)

    def attachment(self, a):
        """An attachment's file (an attachment of a record's field, or its
        id): its bytes."""
        return _attachment(a, self.name)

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
#     doc = tasks.upload(r["id"], "Files", pdf_bytes, "plan.pdf", "application/pdf")
#     db.attachment(doc["fields"]["Files"][0])  # its bytes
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


def _raw(method, path, data, timeout=60):
    """A request whose body is bytes: the answer's (status, Fields, bytes),
    a failure raised as `_rest` raises it."""
    wire = f"{method} {path} HTTP/1.1\r\ncontent-length: {len(data)}\r\n\r\n".encode("utf-8") + data
    tries = 0
    while True:
        status, fields, answer = _http._down(_http._exchange(wire, timeout, opener=_open))
        if status == 200:
            return status, fields, answer
        try:
            j = _json.loads(answer)
        except ValueError:
            j = {}
        if j.get("kind") == "retry" and tries < 2:
            tries += 1
            continue
        raise DbError(f"db: {j.get('error') or f'an answer of {status}'}", j.get("kind", "unknown"), j.get("code"), j.get("statement"), j.get("hint"))


def _attachment(a, db=None):
    aid = a.get("id") if isinstance(a, dict) else a
    if not (isinstance(aid, str) and len(aid) == 17 and aid.startswith("att") and aid[3:].isalnum() and aid.isascii()):
        raise TypeError('db: attachment takes an attachment ({"id": "att..."}) or its id')
    path = "/attachments/" + ("_" if db is None else _quote(db)) + "/" + aid
    if _os.environ.get("LEMMAS_DB_LOCAL"):
        import base64
        return base64.b64decode(_rest("GET", path)["file"])
    return _raw("GET", path, b"")[2]


def attachment(a):
    """An attachment's file in the function's first database: its bytes."""
    return _attachment(a)


def _transaction(calls, db=None):
    if not isinstance(calls, list) or not calls:
        raise TypeError("db: transaction takes a non-empty list of calls")
    return _rest("POST", _base(db) + "/batch", {"calls": calls})["results"]


_WHERE_OPS = ("=", "in", ">", ">=", "<", "<=")
_FILTER_OPS = ("=", "!=", ">", ">=", "<", "<=", "in", "notIn", "contains", "empty")


def _field_name(what, field):
    """A field's name as the store takes one (tables.rs, check_field): not
    AND, OR or NOT, which a filter reads as combining filters."""
    if not isinstance(field, str) or not field:
        raise TypeError(f"db: {what} takes (field, op, value)")
    if field in ("AND", "OR", "NOT") or field.startswith("$") or "." in field or "\0" in field or len(field.encode("utf-8")) > 255:
        raise TypeError(f"db: {field!r} is not a field's name (1 to 255 bytes, no '.', not '$' first, not AND, OR or NOT)")
    return field


def _comparable(what, field, op, v):
    """What a condition compares with: text, a number, True or False.
    Never a dict (in that place the store would have read conditions),
    nor a list, nor None: a request that sends one where a str was meant
    is an error here, before anything is sent, and at the store, which
    takes no other."""
    if isinstance(v, (str, bool)) or (isinstance(v, (int, float)) and v == v and v not in (float("inf"), float("-inf"))):
        return v
    at = f"db: {what}({field!r}, {op!r}, value)"
    if v is None:
        raise TypeError(f"{at}: None is no value to compare with (.filter({field!r}, 'empty', True) finds the records without the field)")
    if isinstance(v, dict):
        raise TypeError(f"{at}: {op} compares with text, a number, True or False, and takes no dict as the value")
    if isinstance(v, (list, tuple)):
        raise TypeError(f"{at}: {op} compares with text, a number, True or False, and takes no list as the value ('in' and 'notIn' take a list of them)")
    raise TypeError(f"{at}: {op} compares with text, a number, True or False")


def _operand(what, field, op, v):
    if op in ("in", "notIn"):
        if not isinstance(v, (list, tuple)):
            raise TypeError(f"db: {what}({field!r}, {op!r}, list): {op} takes a list of values")
        return [_comparable(what, field, op, x) for x in v]
    if op == "contains":
        if not isinstance(v, str):
            raise TypeError(f"db: {what}({field!r}, 'contains', text): contains takes text")
        return v
    if op == "empty":
        if not isinstance(v, bool):
            raise TypeError(f"db: {what}({field!r}, 'empty', True or False)")
        return v
    return _comparable(what, field, op, v)


def _condition(what, ops, field, args):
    """(field, op, value), (field, op, value, op, value) for a range, or
    (field, value) for =: {field: conditions}. A value is only ever a
    value (`_comparable`): what a request sends cannot be a condition of
    its own."""
    field = _field_name(what, field)
    c = {}
    if len(args) == 1:
        c["="] = _comparable(what, field, "=", args[0])
    elif len(args) in (2, 4):
        for op, value in zip(args[::2], args[1::2]):
            if not isinstance(op, str):
                raise TypeError(f"db: {what} takes (field, op, value): op is one of {' '.join(ops)}")
            if op not in ops:
                if what == "where" and op in _FILTER_OPS:
                    raise TypeError(f"db: where reads through an index, which {op} cannot: give it with .filter({field!r}, {op!r}, ...)")
                raise TypeError(f"db: {op} is not one of {what}'s conditions ({' '.join(ops)})")
            if op in c:
                raise TypeError(f"db: {what} gives {field} two conditions the same way ({op})")
            c[op] = _operand(what, field, op, value)
    else:
        raise TypeError(f"db: {what} takes (field, op, value), (field, op, value, op, value) for a range, or (field, value) for =")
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
            .filter({"OR": [{"Notes": {"contains": "urgent"}}, {"Rush": {"=": True}}]})
            .order("desc")                      # along where's field (an equality: the records' ids)
            .limit(50)
            .all())

    where takes =, in, or a range (>, >=, <, <=; both ends as
    where("Points", ">=", 3, "<", 9)); filter any condition of a select's
    filter, or a whole filter ({"OR": [...]}, {"NOT": {...}}). With no where
    the records are in the order they were made (a table with a primary
    field: its order). Sorting by another field, and totals, are the
    function's, or a rollup's.

    A value is only ever a value: where("Token", token) compares with =
    and takes text, a number, True or False, so a request that sends
    {"!=": ""} (or null, or a list) where a str was meant is an error,
    never a condition of its own. A whole filter given to .filter({...}),
    a select's filter and a when are the function's to build, and there a
    condition names what it compares by: {"Token": {"=": token}} (the
    store reads no plain value as =, and takes no object, list or null to
    compare with)."""

    def __init__(self, table, q=None):
        self.table = table
        self._q = dict(q or {"filters": ()})

    def _with(self, **change):
        return Query(self.table, {**self._q, **change})

    def where(self, field, *condition):
        if "where" in self._q:
            raise TypeError("db: a query has one where, read through its field's index: give the rest with .filter")
        return self._with(where=_condition("where", _WHERE_OPS, field, condition))

    def filter(self, field, *condition):
        if isinstance(field, dict) and not condition:
            f = field
        else:
            f = _condition("filter", _FILTER_OPS, field, condition)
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

    def expand(self, *names):
        """Link fields whose linked records come with each (record["linked"]["Customer"])."""
        return self._with(expand=[n for x in names for n in ([x] if isinstance(x, str) else x)])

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
        for k in ("fields", "expand"):
            if k in q:
                s[k] = q[k]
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


def _record_id(what, record_id):
    """A record's id, where a call takes one: a str (what a request sent
    in its place is not turned into one), and not one beginning with _,
    which no record's does: _fields, _parquet and the like are the
    table's own routes, and are not reached by an id."""
    if not isinstance(record_id, str) or not record_id:
        raise TypeError(f"db: {what} takes a record's id, a str")
    if record_id[0] == "_":
        raise TypeError(f"db: {what} takes a record's id, and none begins with _")
    return record_id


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
            if not all(isinstance(r, dict) for r in x):
                raise TypeError("db: create takes a record's fields, or a list of them")
            return _rest("POST", self.path, {"records": [{"fields": r} for r in x]})["records"]
        if not isinstance(x, dict):
            raise TypeError("db: create takes a record's fields, or a list of them")
        return _rest("POST", self.path, {"fields": x})

    def find(self, record_id, expand=None):
        """The record. expand: link fields, whose linked records come with it
        (record["linked"]["Customer"])."""
        q = "?" + "&".join("expand[]=" + _quote(f) for f in expand) if expand else ""
        return _rest("GET", f"{self.path}/{_quote(_record_id('find', record_id))}{q}")

    def _change(self, method, a, b, when=None):
        # (A list is the many-records form only when it is given alone: a
        # list where (id, fields) has its id is refused, not taken for
        # records of the sender's own choosing.)
        if isinstance(a, list):
            if b is not None or when is not None:
                raise TypeError("db: update takes (id, fields), where id is a record's id (a str), or a list of {id, fields} alone")
            return _rest(method, self.path, {"records": a})["records"]
        if not isinstance(a, str) or not a or not isinstance(b, dict):
            raise TypeError("db: update takes (id, fields) or [{id, fields}, ...]")
        body = {"fields": b}
        if when is not None:
            body["when"] = when
        return _rest(method, f"{self.path}/{_quote(_record_id('update', a))}", body)

    def update(self, a, b=None, when=None):
        """update(id, fields, when=filter) -> the record; update([{"id", "fields", "increment", "when"}, ...]) -> records.
        With when, written only while the filter holds of the record (else DbError, code LEMMAS_CONDITION)."""
        return self._change("PATCH", a, b, when)

    def replace(self, a, b=None, when=None):
        return self._change("PUT", a, b, when)

    def increment(self, id, by, when=None):
        """increment(id, {"Field": n, ...}, when=filter) -> the record, with the new values: added in one
        transaction, so none is lost to another's (an empty field counts as 0)."""
        if not isinstance(id, str) or not id or not isinstance(by, dict) or not all(isinstance(n, (int, float)) and not isinstance(n, bool) for n in by.values()):
            raise TypeError("db: increment takes (id, {field: number, ...})")
        body = {"increment": by}
        if when is not None:
            body["when"] = when
        return _rest("PATCH", f"{self.path}/{_quote(_record_id('increment', id))}", body)

    def upsert(self, records, fields_to_merge_on, replace=False):
        """-> {"records", "createdRecords", "updatedRecords"}"""
        return _rest("PUT" if replace else "PATCH", self.path, {"records": records, "performUpsert": {"fieldsToMergeOn": list(fields_to_merge_on)}})

    def delete(self, x):
        """delete(id) -> {"id", "deleted"}; delete([ids]) -> a list of them. A record that others
        link to (set_field's link): refused (LEMMAS_RULE), or with "unlinked": [{"table", "id",
        "field"}] (links cleared) and "alsoDeleted": [{"table", "id"}] (records deleted with it), as
        each link's onDelete says."""
        if isinstance(x, list):
            return _rest("DELETE", self.path + "?" + "&".join("records[]=" + _quote(_record_id("delete", i)) for i in x))["records"]
        return _rest("DELETE", f"{self.path}/{_quote(_record_id('delete', x))}")

    def upload(self, record_id, field, data, filename, content_type=None):
        """Add a file (bytes, or str as UTF-8; 3 MB at most) to `field` of
        record `record_id`: the record, with the attachment last in the
        field's list ({"id", "filename", "size", "type"}). Read it back
        with `attachment(...)`."""
        if isinstance(data, str):
            data = data.encode("utf-8")
        if not isinstance(record_id, str) or not isinstance(field, str) or not isinstance(filename, str) or not isinstance(data, (bytes, bytearray, memoryview)):
            raise TypeError("db: upload takes (record_id, field, data, filename, content_type=None)")
        path = f"{self.path}/{_quote(record_id)}/{_quote(field)}/uploadAttachment"
        if _os.environ.get("LEMMAS_DB_LOCAL"):
            import base64
            body = {"filename": filename, "file": base64.b64encode(bytes(data)).decode("ascii")}
            if content_type:
                body["contentType"] = content_type
            return _rest("POST", path, body)
        q = "filename=" + _quote(filename) + ("&contentType=" + _quote(content_type) if content_type else "")
        return _json.loads(_raw("POST", f"{path}?{q}", bytes(data))[2])

    def select(self, filter=None, sort=None, fields=None, max_records=None, page_size=None, offset=None, expand=None):
        """One page: {"records": [...], "offset", "cost"} (no offset: the last). cost is what the
        page read: {"records", "indexEntries", "index" (the field whose index it read by), "keys",
        "bytes"}. expand: link fields, whose linked records come with each record
        (record["linked"]["Customer"]: the record, or a list for a field that holds a list)."""
        q = {}
        for k, v in (("filter", filter), ("sort", sort), ("fields", fields), ("maxRecords", max_records), ("pageSize", page_size), ("offset", offset), ("expand", expand)):
            if v is not None:
                q[k] = v
        return _rest("POST", self.path + "/listRecords", q)

    def fields(self):
        """-> [{"name", "schema", "required", "unique", "index"}, ...]: the fields the table's records
        have had, and the rule of each that has one ("index": False on one whose index is off;
        "building": True while a field's index is built; "indexRefused", "uniqueRefused": why one
        was taken off)."""
        return _rest("GET", self.path + "/_fields")["fields"]

    def set_field(self, name, schema=None, required=False, unique=False, index=True, primary=False, link=None, lookup=None, formula=None, auto=None):
        """Set a field's rule -> the field. schema is a small part of JSON Schema
        ({"type": "string", "format": "date-time"}: kept in UTC); a write that does not meet a rule is
        refused (LEMMAS_RULE), and a second record with a unique field's value (LEMMAS_DUPLICATE).
        Every field has an index, for a big table's filters on the field and its pages sorted by
        it, and a text of an indexed field is 1024 bytes at most (LEMMAS_RULE): index=False takes a
        field's index off, for longer text. It can be put back at any time, is built beside the
        calls (a table's answers are the same before, during and after), and a table has at most 32
        (fields after its first 32 start with their index off). primary=True, set before the
        table's first record, makes the field the table's primary field: each record is made with a
        text of 1 to 255 bytes for it that no other has (LEMMAS_DUPLICATE), that value is the
        record's id (find, update and delete take it), and the table is in its order. It stays, and
        a record keeps its value. link={"table": "Customers", "onDelete": "refuse" | "clear" |
        "cascade"} makes the field a link: it holds the id of a record of that table, or a list of
        ids, and a write of an id with no record is refused (LEMMAS_RULE). A delete of a linked
        record is refused (the default), clears the links to it ("unlinked" in the delete's answer),
        or deletes the linking records too ("alsoDeleted"). select(filter={"Customer": {"=": id}}) finds
        the records that link to one, and select(expand=["Customer"]) gives each record's linked
        records with it. lookup={"link": "Customer", "field": "Name"} makes the field a lookup: each
        record keeps the Name of the record its Customer link names (a list of them where the link
        holds a list), a stored field to filter, sort and total by like any other. The store writes
        it: as the record's link is written, and, beside the calls, when the linked record's Name
        changes (until then the records hold the name as it was; fields() says "refreshing": True of
        the field meanwhile). A write that gives it another value is refused (LEMMAS_RULE).
        formula="Price * Qty" makes the field a formula, in CEL (core/DOCSTORE.md, "Formula
        fields": operators, ? :, text and list functions, timestamp() and duration(), math.round;
        numbers are JSON's, so 7 / 2 is 3.5). The store works it out of the record's other fields
        each time the record is written and stores it. Fields are named bare (Qty) or
        fields["Unit price"]; one with no value is null (has(Qty)). A text that is no formula, or
        names a field the table has not, is refused here (LEMMAS_INVALID); a record it cannot be
        worked out of has no value for it. The answer's "sample" says how the table's first
        records fared ({"records", "errors", "error"}).
        auto="createdTime", "modifiedTime", "createdBy", "modifiedBy" or "number" makes the field
        one of the record's details, which the store keeps of every record and writes
        (core/DOCSTORE.md, "Record details"): when it was made and last changed (a call that leaves
        it as it was changes nothing), by whom ("fn:NAME" for a function, "key:NAME" for a signed
        request, "account:..." for a person in the console), or its number in the table (1, 2,
        3...: never given twice; name a new field for it). A write that gives it another value is
        refused (LEMMAS_RULE).
        What is left out is taken off; unset_field(name) takes all of it off."""
        if not isinstance(name, str):
            raise TypeError("db: set_field takes (name, schema=None, required=False, unique=False, index=True, primary=False, link=None, lookup=None, formula=None, auto=None)")
        rule = {"required": bool(required), "unique": bool(unique), "primary": bool(primary)}
        # (A link keeps its index: index is not said of one.)
        if link is None or not index:
            rule["index"] = bool(index)
        if schema is not None:
            rule["schema"] = schema
        if link is not None:
            rule["link"] = link
        if lookup is not None:
            rule["lookup"] = lookup
        if formula is not None:
            rule["formula"] = formula
        if auto is not None:
            rule["auto"] = auto
        return _rest("PUT", f"{self.path}/_fields/{_quote(name)}", rule)

    def unset_field(self, name):
        return _rest("DELETE", f"{self.path}/_fields/{_quote(name)}")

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

    def where(self, field, *condition):
        """A query (`Query`) whose one condition read through an index is this."""
        return Query(self).where(field, *condition)

    def filter(self, field, *condition):
        """A query (`Query`) with this condition checked on each record."""
        return Query(self).filter(field, *condition)

    def order(self, direction="asc"):
        return Query(self).order(direction)

    def limit(self, n):
        return Query(self).limit(n)

    def __repr__(self):
        return f"Table({self.name!r}{'' if self.db is None else ', db=' + repr(self.db)})"


def table(name):
    """A table of records in the function's first database."""
    return Table(name)


class Rollup:
    """A table's totals, kept as its records are written, so that reading
    them reads no record (DOCSTORE.md, "Rollups"). For each group (the
    records with the same values of `by`; a date by day, week, month or
    year) a count, sums, averages, how many have a field filled in, a
    field's lowest and highest value and how many different values it has.

        sales = db.rollup("Sales")
        sales.define({"from": "Orders", "by": ["Customer", {"month": "Date"}], "sum": ["Amount"]})
        sales.totals(filter={"Customer": {"=": "ada"}})
        # [{"by": {"Customer": "ada", "Date": "2026-12"}, "count": 3, "sum": {"Amount": 120}}, ...]
        sales.totals(sort=[{"field": "sum.Amount", "direction": "desc"}], max_records=10)
        db.rollup("Seen").define({"from": "Orders", "by": ["Customer"], "min": ["Date"], "max": ["Date"], "distinct": ["Product"]})
        # totals: [{"by": {"Customer": "ada"}, "count": 3, "min": {"Date": "2026-11-03"}, "max": {"Date": "2026-12-24"}, "distinct": {"Product": 2}}, ...]
    """

    def __init__(self, name, db=None):
        if not isinstance(name, str) or not 0 < len(name.encode("utf-8")) <= 64 or "\0" in name:
            raise TypeError("db: a rollup's name is 1 to 64 bytes")
        self.name = name
        self.db = db
        self.path = f"{_base(db)}/_rollups/{_quote(name)}"

    def define(self, definition):
        """{"from", "by", "sum", "average", "filled", "min", "max", "distinct", "filter"} -> the rollup. Once; the same again
        changes nothing. A long table is counted in the background ("building": True until done)."""
        if not isinstance(definition, dict):
            raise TypeError("db: define takes {from, by, sum, average, filled, min, max, distinct, filter}")
        return _rest("PUT", self.path, definition)

    def page(self, filter=None, sort=None, max_records=None, offset=None):
        """-> {"totals": [...], "offset" (more: pass it back), "building"}"""
        q = {}
        for k, v in (("filter", filter), ("sort", sort), ("maxRecords", max_records), ("offset", offset)):
            if v is not None:
                q[k] = v
        return _rest("POST", self.path + "/totals", q)

    def totals(self, **kw):
        """The totals (100 at most, or max_records, up to 1000)."""
        return self.page(**kw)["totals"]

    def remove(self):
        return _rest("DELETE", self.path)

    def __repr__(self):
        return f"Rollup({self.name!r}{'' if self.db is None else ', db=' + repr(self.db)})"


def rollup(name):
    """A rollup in the function's first database."""
    return Rollup(name)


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


# ---- Automations (DOCSTORE.md, "Automations"): a function run when a
# table's records are created, updated, deleted or come to match a filter,
# at a schedule, or at a singleton's alarm. The function gets each event
# in its app's `automation(event)` (or `automation(event, env)`), and must
# have the database on its line.
#
#     db.automations().set("welcome", {"table": "Users", "on": "created", "function": "mailer"})
#     db.automations().set("done", {"table": "Tasks", "on": "matches", "filter": {"Status": {"=": "Done"}}, "function": "notify"})
#     db.automations().set("nightly", {"cron": "0 2 * * *", "function": "report"})   # UTC
#     db.automations().update("done", {"enabled": False})
#     db.automations().get("done")      # with its latest runs
#     db.automations().test("done")     # {"event"}: sent now

class Automations:
    """One database's automations (`automations()`; `Database.automations`)."""

    def __init__(self, db=None):
        self.db = db
        self.base = "/automations/" + ("_" if db is None else _quote(db))

    def _at(self, name):
        if not (isinstance(name, str) and 0 < len(name) <= 64 and all(c.isascii() and (c.isalnum() or c in "-_") for c in name)):
            raise TypeError("db: an automation's name is 1 to 64 of letters, digits, - and _")
        return f"{self.base}/{name}"

    def list(self):
        return _rest("GET", self.base)["automations"]

    def get(self, name):
        return _rest("GET", self._at(name))

    def set(self, name, definition):
        return _rest("PUT", self._at(name), definition)

    def update(self, name, patch):
        return _rest("PATCH", self._at(name), patch)

    def delete(self, name):
        return _rest("DELETE", self._at(name))

    def test(self, name, record_id=None):
        return _rest("POST", self._at(name) + "/test", {} if record_id is None else {"recordId": record_id})

    def __repr__(self):
        return f"Automations({self.db!r})"


def automations(db=None):
    """The automations of the function's database `db` (None: its first)."""
    return Automations(db)


def event_of(request):
    """The automation's event a request carries, checked: read back from
    the database it came from (only that database's functions reach it),
    so a visitor cannot pass one off. None: not an event, or not a real
    one."""
    get = request.headers.get
    eid, db = get("lemmas-event"), get("lemmas-database")
    if not eid or not db or len(eid) != 17 or not eid.startswith("evt") or not eid.isascii() or not eid.isalnum():
        return None
    try:
        return _rest("GET", f"/events/{_quote(db)}/{eid}")
    except DbError as e:
        if e.code == "LEMMAS_NOT_FOUND":
            return None
        raise
