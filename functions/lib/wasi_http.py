# Lab's wasi_http.py (core/guest/linux/python/cap/lib, main 403b764), for
# the functions course: only its transport (_exchange) is the
# simulation's, and env.ASSETS (a function's public/ files) is left out.
"""The request and response a handler sees: shaped after wasi:http 0.3's
`handler.handle(request) -> response` (its `fields`, `request` and
`response` resources), with plain Python values in place of streams: the
gateway (one strict HTTP/1.1 parser, trusted) hands over a whole request,
and the whole response goes back.

    def handle(request):            # or: async def handle(request)
        return {"hello": request.query.get("name", "world")}

A handler may return a `Response`, or, the friendly way:

    str              200, text/plain; charset=utf-8
    bytes            200, application/octet-stream
    dict or list     200, application/json
    None             204, no body
    (body, status)   or (body, status, headers): any of the above, with
                     that status and those headers added

Outgoing requests (wasi:http's `client.send`), when the tenant's line
allows them (`fetch=N`: N for each request it serves):

    r = fetch("https://api.example.com/v1", headers={"accept": "application/json"})
    r.status_code, r.headers.get("content-type"), r.json()

    send(Request("POST", "/v1", {"content-type": "text/plain"}, b"hi",
                 scheme="https", authority="api.example.com"))

Both return an `IncomingResponse`, or raise `HTTPError`, whose `code` is
wasi:http's error-code name (`destination-IP-prohibited`, say). `fetch`
follows redirects (each a request of its own against the cap); `send`
makes exactly the one request.

Calls to the tenant's other functions, which its line names
(`call=NAME,...`; at most 32 for each request it serves):

    r = call("users", "/v1/42")
    r = call("orders", "/v1", "POST", body={"item": 7})

The node's egress task routes each call to that function and retries what
cannot have reached it yet. It returns an `IncomingResponse` too, or raises
`HTTPError`.

WebSockets: return a `WebSocket` (a subclass of it) to take a handshake;
the gateway answers 101, does the framing, pings and limits, and the
socket's methods are called as its messages come (a method may be async):

    class Echo(WebSocket):
        def on_open(self):                 # once the 101 is out
            self.send("hello")
        def on_message(self, message):     # str (text) or bytes (binary), whole
            self.send(message)
        def on_close(self, code, reason):  # the client closed, or went
            pass

    def handle(request):
        if request.websocket:
            return Echo(protocol="chat")   # the subprotocol, if any
        return "a plain request"

`send(str | bytes)` sends a message (at most 1 MiB), `close(code=1000,
reason="")` closes. A run that holds a socket lives as long as it does, and
serves its other connections meanwhile.

Event-driven WebSockets hold no run while they are idle: return one with
`events=True` and the gateway keeps the connection, waking the app for
each message with a request of its own (each may be a fresh run, so
nothing in memory lasts from one to the next). `on_open` runs at the
handshake as before; then the app's module-level functions are called:

    def handle(request):
        if request.websocket:
            return WebSocket(events=True, attachment={"user": "ada", "n": 0})

    def websocket_message(ws, message):    # str or bytes, whole
        a = ws.attachment
        a["n"] += 1
        ws.attachment = a                  # kept with the socket
        ws.send(f"{a['user']}: {message}")

    def websocket_close(ws, code, reason): # 1006: it went with no close
        pass

`ws.attachment` is a JSON value the gateway keeps with the socket and
gives back with each message (at most 2 KiB as JSON); `send` and `close`
work while a handler runs. Sending to another socket is not done yet.
"""

import json as _json
import os as _os
import time as _time
from urllib.parse import parse_qsl as _parse_qsl, unquote_to_bytes as _unquote_to_bytes, urljoin as _urljoin, urlsplit as _urlsplit

__all__ = ["Fields", "Request", "Response", "IncomingResponse", "HTTPError", "WebSocket", "Env", "env", "wsgi", "to_response", "send", "fetch", "call"]


class Fields:
    """Header fields (wasi:http `fields`): names compared without case,
    each name may hold several values, order kept."""

    __slots__ = ("_items",)

    def __init__(self, items=None):
        self._items = []
        if items is None:
            return
        if isinstance(items, dict):
            items = items.items()
        for name, value in items:
            self.append(name, value)

    def append(self, name, value):
        self._items.append((str(name).lower(), str(value)))

    def set(self, name, value):
        self.delete(name)
        self.append(name, value)

    def delete(self, name):
        n = name.lower()
        self._items = [(k, v) for k, v in self._items if k != n]

    def get(self, name, default=None):
        n = name.lower()
        for k, v in self._items:
            if k == n:
                return v
        return default

    def get_all(self, name):
        n = name.lower()
        return [v for k, v in self._items if k == n]

    def has(self, name):
        return self.get(name) is not None

    __contains__ = has

    def __getitem__(self, name):
        v = self.get(name)
        if v is None:
            raise KeyError(name)
        return v

    def __setitem__(self, name, value):
        self.set(name, value)

    def items(self):
        return list(self._items)

    def __iter__(self):
        return iter(self._items)

    def __len__(self):
        return len(self._items)

    def __repr__(self):
        return f"Fields({self._items!r})"


class Request:
    """An incoming request (wasi:http `incoming-request`)."""

    __slots__ = ("method", "path_with_query", "scheme", "authority", "headers", "body", "_query")

    def __init__(self, method, path_with_query, headers, body=b"", scheme="http", authority=None):
        self.method = method
        self.path_with_query = path_with_query
        self.scheme = scheme
        self.headers = headers if isinstance(headers, Fields) else Fields(headers)
        self.authority = authority if authority is not None else self.headers.get("host")
        self.body = body
        self._query = None

    @property
    def path(self):
        return self.path_with_query.split("?", 1)[0]

    @property
    def query(self):
        """The query string as a dict (the last value of a repeated name)."""
        if self._query is None:
            q = self.path_with_query.partition("?")[2]
            self._query = dict(_parse_qsl(q, keep_blank_values=True))
        return self._query

    @property
    def websocket(self):
        """A WebSocket handshake (the gateway passes on only RFC 6455's):
        return a `WebSocket` to take it."""
        return self.method == "GET" and (self.headers.get("upgrade") or "").lower() == "websocket"

    @property
    def protocols(self):
        """The subprotocols the client offers, in its order."""
        return [p.strip() for v in self.headers.get_all("sec-websocket-protocol") for p in v.split(",") if p.strip()]

    def text(self):
        return self.body.decode("utf-8")

    def json(self):
        return _json.loads(self.body)

    def __repr__(self):
        return f"Request({self.method} {self.path_with_query}, {len(self.body)} bytes)"


class Response:
    """An outgoing response (wasi:http `outgoing-response`)."""

    __slots__ = ("status_code", "headers", "body")

    def __init__(self, body=b"", status=200, headers=None):
        self.status_code = int(status)
        self.headers = headers if isinstance(headers, Fields) else Fields(headers)
        if isinstance(body, str):
            body = body.encode("utf-8")
            if "content-type" not in self.headers:
                self.headers.append("content-type", "text/plain; charset=utf-8")
        elif isinstance(body, (dict, list)):
            body = _json.dumps(body, separators=(",", ":")).encode("utf-8")
            if "content-type" not in self.headers:
                self.headers.append("content-type", "application/json")
        elif isinstance(body, (bytes, bytearray, memoryview)):
            body = bytes(body)
            if body and "content-type" not in self.headers:
                self.headers.append("content-type", "application/octet-stream")
        else:
            raise TypeError(f"a response body is str, bytes, dict or list, not {type(body).__name__}")
        self.body = body

    @classmethod
    def json(cls, value, status=200, headers=None):
        return cls(value, status, headers)

    def __repr__(self):
        return f"Response({self.status_code}, {len(self.body)} bytes)"


class WebSocket:
    """A WebSocket the handler took (see above): subclass it, or pass
    `on_open`, `on_message` and `on_close` callables. The gateway in front
    speaks RFC 6455 to the client; between the two, each message is a
    record (FIN and opcode, a 4-byte length, the payload)."""

    MAX_MESSAGE = 1 << 20
    MAX_ATTACHMENT = 2048
    # Event-driven (above): no run holds the socket.
    events = False

    def __init__(self, protocol=None, headers=None, *, on_open=None, on_message=None, on_close=None, events=None, attachment=None):
        self.protocol = protocol
        self.headers = Fields(headers)
        self.request = None
        self.closed = False
        self._out = None
        self._attach = b""
        if events is not None:
            self.events = bool(events)
        if attachment is not None:
            self.attachment = attachment
        for name, f in (("on_open", on_open), ("on_message", on_message), ("on_close", on_close)):
            if f is not None:
                setattr(self, name, f)

    @property
    def attachment(self):
        """A JSON value kept with the socket (None if none)."""
        return _json.loads(self._attach) if self._attach else None

    @attachment.setter
    def attachment(self, value):
        b = b"" if value is None else _json.dumps(value, separators=(",", ":")).encode("utf-8")
        if len(b) > self.MAX_ATTACHMENT:
            raise ValueError(f"a WebSocket's attachment is at most {self.MAX_ATTACHMENT} bytes as JSON")
        self._attach = b

    def on_open(self):
        pass

    def on_message(self, message):
        pass

    def on_close(self, code, reason):
        pass

    def send(self, message):
        """Send a message: text for a str, binary for bytes."""
        if self.closed:
            raise RuntimeError("the WebSocket is closed")
        if self._out is None:
            raise RuntimeError("an event-driven WebSocket sends only while one of its handlers runs")
        if isinstance(message, str):
            op, data = 1, message.encode("utf-8")
        elif isinstance(message, (bytes, bytearray, memoryview)):
            op, data = 2, bytes(message)
        else:
            raise TypeError("a WebSocket message is str or bytes")
        if len(data) > self.MAX_MESSAGE:
            raise ValueError(f"a WebSocket message is at most {self.MAX_MESSAGE} bytes")
        self._out(_record(op, data))

    def close(self, code=1000, reason=""):
        """Close the socket with `code` (1000, 3000 to 4999 for an app's
        own) and a reason of at most 123 bytes."""
        if self.closed:
            return
        if self._out is None:
            raise RuntimeError("an event-driven WebSocket closes only while one of its handlers runs")
        r = reason.encode("utf-8")[:123]
        self._out(_record(8, int(code).to_bytes(2, "big") + r))
        self.closed = True


def _record(op, data, fin=True):
    return bytes([(0x80 if fin else 0) | op]) + len(data).to_bytes(4, "big") + data


def to_response(result):
    """What a handler returned, as a Response (the friendly wrapper)."""
    if isinstance(result, (Response, WebSocket)):
        return result
    if isinstance(result, IncomingResponse):
        return Response(result.body, result.status_code, Fields([(k, v) for k, v in result.headers if k != "content-length"]))
    if result is None:
        return Response(b"", 204)
    if isinstance(result, tuple) and 2 <= len(result) <= 3:
        body, status = result[0], result[1]
        headers = result[2] if len(result) == 3 else None
        if isinstance(body, Response):
            body.status_code = int(status)
            for k, v in Fields(headers or ()):
                body.headers.set(k, v)
            return body
        return Response(b"" if body is None else body, status, headers)
    return Response(result)


# ---- the handler's env ------------------------------------------------------


class _Tables:
    """`env.TABLES.Tasks` (or `env.TABLES["Tasks"]`): a table of the
    function's first database."""

    __slots__ = ()

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return self[name]

    def __getitem__(self, name):
        import lemmas_db
        return lemmas_db.table(name)

    def __repr__(self):
        return "TABLES"


class _Databases:
    """`env.DATABASES.shop` (or `env.DATABASES["my-shop"]`): one of the
    databases the function's line names."""

    __slots__ = ()

    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return self[name]

    def __getitem__(self, name):
        import lemmas_db
        return lemmas_db.database(name)

    def __repr__(self):
        return "DATABASES"


class Env:
    """What a JS function gets as `fetch(request, env, ctx)`'s env: the
    function's environment (its line's `env=` file) as attributes, and its
    bindings, which win over a variable of the same name:

        env.GREETING                      env["GREETING"], env.get("GREETING", "hi")
        env.OBJECTS                       its object storage (lemmas_objects: get, put, ...)
        env.DB                            its first database (lemmas_db.Database)
        env.DATABASES.shop                another its line names
        env.TABLES.Tasks                  a table of its first database
        env.SINGLETONS.counter("hits")    its first database's singletons

    The variables are read when asked, so a layer sees its own. A name it
    has not is an AttributeError (or KeyError), as in Python, not JS's
    undefined: `env.get(name)` for maybe."""

    __slots__ = ()
    _BINDINGS = ("OBJECTS", "DB", "DATABASES", "TABLES", "SINGLETONS")

    def _binding(self, name):
        if name == "OBJECTS":
            import lemmas_objects
            return lemmas_objects
        if name == "DB":
            import lemmas_db
            return lemmas_db.database()
        if name == "DATABASES":
            return _Databases()
        if name == "TABLES":
            return _Tables()
        import lemmas_db
        return lemmas_db.Singletons()

    def __getattr__(self, name):
        try:
            return self[name]
        except KeyError:
            raise AttributeError(f"env has no {name!r}") from None

    def __getitem__(self, name):
        if name in self._BINDINGS:
            return self._binding(name)
        return _os.environ[name]

    def get(self, name, default=None):
        try:
            return self[name]
        except KeyError:
            return default

    def __contains__(self, name):
        return name in self._BINDINGS or name in _os.environ

    def keys(self):
        return sorted(set(_os.environ) | set(self._BINDINGS))

    def __iter__(self):
        return iter(self.keys())

    def __repr__(self):
        return f"Env({', '.join(self.keys())})"


env = Env()


def _wants_env(f):
    """Whether a handler takes the env: `handle(request, env)`, a second
    positional parameter."""
    skip = 0
    if hasattr(f, "__func__"):  # a bound method: its self is given
        f, skip = f.__func__, 1
    elif not hasattr(f, "__code__") and hasattr(type(f), "__call__") and hasattr(type(f).__call__, "__code__"):
        f, skip = type(f).__call__, 1  # an object with __call__
    co = getattr(f, "__code__", None)
    if co is None:
        return False
    return bool(co.co_flags & 0x04) or co.co_argcount - skip >= 2  # *args, or two


# ---- WSGI apps (Flask's) ----------------------------------------------------


def wsgi(app):
    """A WSGI app (PEP 3333: Flask's, or any other) as a handler:
    `handle = wsgi(app)`. Each request is one call of the app, its
    response joined whole. The env is `environ["lemmas.env"]` (and
    `wasi_http.env` anywhere). There are no threads: `wsgi.multithread`
    is false."""
    import io
    import sys

    def handle(request):
        path, _, qs = request.path_with_query.partition("?")
        host = request.authority or "localhost"
        name, _, port = host.rpartition(":") if host.rpartition(":")[2].isdigit() else (host, "", "")
        environ = {
            "REQUEST_METHOD": request.method,
            "SCRIPT_NAME": "",
            "PATH_INFO": _unquote_to_bytes(path).decode("latin-1"),
            "QUERY_STRING": qs,
            "REQUEST_URI": request.path_with_query,
            "RAW_URI": request.path_with_query,
            "SERVER_NAME": name,
            "SERVER_PORT": port or ("443" if request.scheme == "https" else "80"),
            "SERVER_PROTOCOL": "HTTP/1.1",
            "REMOTE_ADDR": "",
            "wsgi.version": (1, 0),
            "wsgi.url_scheme": request.scheme or "http",
            "wsgi.input": io.BytesIO(request.body),
            "wsgi.errors": sys.stderr,
            "wsgi.multithread": False,
            "wsgi.multiprocess": True,
            "wsgi.run_once": False,
            "lemmas.env": env,
        }
        if request.body or "content-length" in request.headers:
            environ["CONTENT_LENGTH"] = str(len(request.body))
        for k, v in request.headers:
            if k == "content-type":
                environ["CONTENT_TYPE"] = v
            elif k != "content-length":
                key = "HTTP_" + k.upper().replace("-", "_")
                environ[key] = environ[key] + "," + v if key in environ else v
        out = {"written": []}

        def start_response(status, headers, exc_info=None):
            if exc_info and "status" in out and out.get("sent"):
                raise exc_info[1].with_traceback(exc_info[2])
            out["status"], out["headers"] = status, headers
            return out["written"].append

        it = app(environ, start_response)
        try:
            chunks = []
            for chunk in it:
                if chunk:
                    out["sent"] = True
                    chunks.append(chunk)
        finally:
            if hasattr(it, "close"):
                it.close()
        if "status" not in out:
            raise RuntimeError("the WSGI app returned without calling start_response")
        body = b"".join(out["written"]) + b"".join(chunks)
        return Response(body, int(out["status"].split(" ", 1)[0]),
                        Fields([(k, v) for k, v in out["headers"] if k.lower() not in ("content-length", "transfer-encoding")]))
    return handle


# ---- outgoing requests (wasi:http `client.send`) ----------------------------


class HTTPError(Exception):
    """An outgoing request that got no response: `code` is wasi:http's
    error-code name."""

    def __init__(self, code, message=None):
        super().__init__(message or code)
        self.code = code


class IncomingResponse:
    """A response to an outgoing request (wasi:http `incoming-response`)."""

    __slots__ = ("status_code", "headers", "body", "url", "redirected")

    def __init__(self, status, headers, body, url, redirected=False):
        self.status_code = status
        self.headers = headers
        self.body = body
        self.url = url
        self.redirected = redirected

    @property
    def ok(self):
        return 200 <= self.status_code < 300

    def text(self):
        return self.body.decode("utf-8", "replace")

    def json(self):
        return _json.loads(self.body)

    def __repr__(self):
        return f"IncomingResponse({self.status_code}, {len(self.body)} bytes, {self.url})"


# The WASI errno fetch_open and call_open give (CAPABI.md, calls 88, 90).
_EAGAIN, _EBUSY, _EDQUOT, _ENOTCAPABLE = 6, 10, 19, 76
_MAX = int(_os.environ.get("PY_FETCH_MB", "32")) << 20
_DROP = {"host", "content-length", "transfer-encoding", "connection"}


_TOKEN = frozenset("!#$%&'*+-.^_`|~0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz")


def _token(s):
    return isinstance(s, str) and bool(s) and all(c in _TOKEN for c in s)


def _clean(target):
    """A path and query as one word of a request line: every character
    outside visible ASCII (a space, a CR or LF among them) percent-encoded,
    as a browser's URL has them. What a caller put in a path stays in the
    path: it cannot end the line and begin a field of its own."""
    return "".join(c if "!" <= c <= "~" else "".join(f"%{b:02X}" for b in c.encode("utf-8", "surrogatepass")) for c in target)


def _wire(method, url, headers, body):
    # Every part is checked, not only the values: a space, CR or LF in the
    # method, the URL or a field's name would end that part for the egress
    # task, and what follows would be read as fields the caller chose
    # (ahead of the function's own).
    if not _token(method):
        raise HTTPError("HTTP-request-method-invalid", f"{method!r} is not a method")
    if not isinstance(url, str) or not url or not all("!" <= c <= "~" for c in url):
        raise HTTPError("HTTP-request-URI-invalid", "the URL has a space, a control character or a character outside ASCII: percent-encode it")
    lines = [f"{method} {url} HTTP/1.1"]
    for k, v in headers:
        if k.lower() in _DROP:
            continue
        if not _token(k):
            raise HTTPError("HTTP-request-denied", f"{k!r} is not a header's name")
        if any(c in str(v) for c in "\r\n\0"):
            raise HTTPError("HTTP-request-denied", f"header {k}: a CR, LF or NUL in its value")
        lines.append(f"{k}: {v}")
    if body:
        lines.append(f"content-length: {len(body)}")
    return ("\r\n".join(lines) + "\r\n\r\n").encode("utf-8") + (body or b"")


_ENOSPC = 51

_FETCH_REFUSED = {
    _EDQUOT: "too many subrequests: this request has made all its tenant allows (fetch=)",
    _ENOSPC: "the tenant has used its egress for today (egress_mib=); outgoing requests are refused until the next UTC day",
    _ENOTCAPABLE: "this function may make no outgoing requests (no fetch= on its tenant's line)",
}


def _dechunk(b):
    """A chunked body, whole: (bytes, complete)."""
    out, at = bytearray(), 0
    while True:
        nl = b.find(b"\r\n", at)
        if nl < 0:
            return bytes(out), False
        size = b[at:nl].split(b";", 1)[0].strip()
        try:
            n = int(size, 16)
        except ValueError:
            return bytes(out), False
        at = nl + 2
        if n == 0:
            return bytes(out), b.find(b"\r\n\r\n", nl) >= 0
        if len(b) < at + n + 2 or b[at + n:at + n + 2] != b"\r\n":
            return bytes(out), False
        out += b[at:at + n]
        at += n + 2


def _exchange(wire, timeout, callee=None, opener=None):
    """Write `wire` to the platform's device for it (a call, or `opener`'s:
    lemmas_db's) and read its whole answer. (On Lab this is a link to a
    machine service; in the course's simulation, a device file.)"""
    # An outgoing request (fetch, send) goes to the course's egress device;
    # a call to /dev/lab/call; lemmas_db's and lemmas_objects' to their own.
    dev = getattr(opener, "device", "/dev/lab/call" if callee is not None else "/dev/lab/fetch")
    with open(dev, "wb") as f:
        f.write(wire)
    with open(dev, "rb") as f:
        return f.read()


def send(request, timeout=60):
    """One outgoing request (wasi:http `client.send`): a `Request` with
    its scheme and authority. Its response, or `HTTPError`."""
    url = f"{request.scheme}://{request.authority}{request.path_with_query or '/'}"
    return _answer(_exchange(_wire(request.method, url, request.headers, request.body), timeout), url)


def _answer(raw, url):
    return IncomingResponse(*_down(raw), url)


def _down(raw):
    """A service's whole answer: (status, Fields, body), or HTTPError."""
    if raw.startswith(b"LAB-ERR "):
        code, _, why = raw[8:].split(b"\r\n", 1)[0].decode("utf-8", "replace").partition(" ")
        raise HTTPError(code, why or None)
    head, sep, rest = raw.partition(b"\r\n\r\n")
    if not sep:
        raise HTTPError("HTTP-response-incomplete")
    lines = head.decode("latin-1").split("\r\n")
    parts = lines[0].split(" ", 2)
    if len(parts) < 2 or parts[0] != "HTTP/1.1" or not parts[1].isdigit():
        raise HTTPError("HTTP-protocol-error")
    fields = Fields()
    for ln in lines[1:]:
        k, _, v = ln.partition(":")
        if k.lower() != "transfer-encoding":
            fields.append(k.strip(), v.strip())
    body, whole = _dechunk(rest)
    if not whole:
        raise HTTPError("HTTP-response-incomplete")
    if len(body) > _MAX:
        raise HTTPError("HTTP-response-body-size")
    return int(parts[1]), fields, body


def _body(headers, body):
    """Fields and bytes for a request's `headers` and `body` (str, bytes,
    or a dict or list, sent as JSON)."""
    hs = headers if isinstance(headers, Fields) else Fields(headers)
    if isinstance(body, str):
        body = body.encode("utf-8")
        if "content-type" not in hs:
            hs.append("content-type", "text/plain;charset=UTF-8")
    elif isinstance(body, (dict, list)):
        body = _json.dumps(body, separators=(",", ":")).encode("utf-8")
        if "content-type" not in hs:
            hs.append("content-type", "application/json")
    elif body is not None:
        body = bytes(body)
    return hs, body


def call(name, path="/", method="GET", headers=None, body=None, *, timeout=60):
    """A call to another function of this tenant, `name`, which its line's
    `call=` names (CAPABI.md, "Calls between functions"): the node's
    egress task routes it to that function and retries what cannot have
    reached it yet. `path` is the path and query it is asked for (a
    space, a control character or one outside ASCII in it is sent
    percent-encoded, so a value put into it stays in it; quote a value
    that may hold `/`, `?` or `..` yourself, urllib.parse.quote(v,
    safe="")); `body` as for `fetch`. Its response (redirects are not
    followed), or `HTTPError`."""
    if not isinstance(name, str) or not 1 <= len(name) <= 64 or not all(c in "abcdefghijklmnopqrstuvwxyz0123456789-" for c in name):
        raise HTTPError("destination-not-found", f"{name!r} is not a function's name")
    if not isinstance(path, str):
        raise TypeError("call: the path is a str")
    if not path.startswith("/"):
        path = "/" + path
    hs, body = _body(headers, body)
    url = f"http://{name}{_clean(path)}"
    return _answer(_exchange(_wire(method.upper(), url, hs, body or b""), timeout, name), url)


def fetch(url, method="GET", headers=None, body=None, *, redirect="follow", timeout=60):
    """An outgoing request to `url`, as the Fetch API makes it: redirects
    followed (each one a request against the tenant's cap) unless
    `redirect` is "manual" (or "error": an HTTPError). `body` may be str,
    bytes, or a dict or list (sent as JSON)."""
    hs, body = _body(headers, body)
    method = method.upper()
    for hop in range(21):
        u = _urlsplit(url)._replace(fragment="")
        url = u.geturl()
        if u.scheme not in ("http", "https") or not u.netloc:
            raise HTTPError("HTTP-request-URI-invalid", f"{url}: not an http or https URL")
        path = _clean((u.path or "/") + (f"?{u.query}" if u.query else ""))
        r = send(Request(method, path, hs, body or b"", scheme=u.scheme, authority=u.netloc), timeout)
        loc = r.headers.get("location")
        if r.status_code in (301, 302, 303, 307, 308) and loc and redirect != "manual":
            if redirect == "error":
                raise HTTPError("HTTP-request-denied", "redirected, and redirect is 'error'")
            nxt = _urljoin(url, loc)
            if _urlsplit(nxt).netloc != u.netloc or _urlsplit(nxt).scheme != u.scheme:
                hs.delete("authorization")
            if (r.status_code == 303 and method != "HEAD") or (r.status_code in (301, 302) and method == "POST"):
                method, body = "GET", None
                hs.delete("content-type")
            url = nxt
            continue
        r.url, r.redirected = url, hop > 0
        return r
    raise HTTPError("loop-detected", "more than 20 redirects")
