# The Devon runtime for Python. Devon adds the code of a program below.
import http
import importlib
import re
import sys
import urllib.parse

I64 = 1 << 63


class Fault(Exception):
    pass


class Frame:
    """The arguments of one call, and the frame of the function around it."""

    def __init__(self, args, outer):
        self.args, self.outer, self.cache = args, outer, {}


def frame(env, depth):
    for _ in range(depth):
        env = env.outer
    return env


class Fn:
    def __init__(self, site, code, env):
        self.site, self.code, self.env = site, code, env

    def __eq__(self, other):
        return isinstance(other, Fn) and self.site is other.site and self.env is other.env

    def __call__(self, args):
        return self.code(Frame(args, self.env))


def text(value):
    """The text form of a value, the same as in the interpreter."""
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, Fn):
        return "fn " + value.site.hash
    if isinstance(value, tuple):
        return value[0] + "".join(f"({text(inner)})" for inner in value[1:])
    return str(value)


def read(ty, value):
    """A value of a type from its text form."""
    if ty == "Text":
        return value
    if ty == "Bool" and value in ("true", "false"):
        return value == "true"
    if ty == "Int" and re.fullmatch("[+-]?[0-9]+", value) and -I64 <= int(value) < I64:
        return int(value)
    raise ValueError(f'argument "{value}" is not a value of type {ty}')


def to_python(value):
    """An Option is None or the value itself, as Python code expects."""
    if isinstance(value, tuple):
        return None if value == ("None",) else to_python(value[1])
    return value


class Site:
    """A node inside the code. Option and Result values are tuples:
    ("Some", x), ("None",), ("Ok", x), ("Err", x)."""

    def __init__(self, kind, hash, data):
        self.kind, self.hash, self.data = kind, hash, data

    def fail(self, message):
        return Fault(f"{self.kind} {self.hash}: {message}")

    def strict(self, inputs):
        kind = self.kind
        if kind in ("Int", "Text"):
            return self.data
        if kind in ("Some", "None", "Ok", "Err"):
            return (kind, *inputs)
        a, b = inputs
        if kind == "Equal":
            return a == b
        if kind == "Less":
            return a < b
        result = a + b if kind == "Add" else a * b
        if isinstance(result, int) and not -I64 <= result < I64:
            raise self.fail("the result does not fit in its type")
        return result

    def truth(self, value):
        return value

    def param(self, env):
        depth, index = self.data
        return frame(env, depth).args[index]

    def function(self, code, env):
        return Fn(self, code, env)

    def call(self, function, args):
        return function(args)

    def pick(self, value, first, second):
        """Match: only the branch of the case that happened runs."""
        if value[0] == "None":
            return second()
        branch = first() if value[0] in ("Some", "Ok") else second()
        return branch([value[1]])

    def repeat(self, count, value, body):
        """Loop: the body gets the value so far and the step, from 0."""
        for step in range(count):
            value = body([value, step])
        return value

    def framed(self, env, depth, run):
        """Keep one result for each frame at this depth."""
        cache = frame(env, depth).cache
        if self not in cache:
            cache[self] = run()
        return cache[self]

    def once(self, run):
        """Keep one result for the whole run."""
        if not hasattr(self, "kept"):
            self.kept = run()
        return self.kept

    def unbound(self):
        raise self.fail("an external node needs a binding to run")

    def bound(self, name, result):
        """An external node bound to `module:name` of Python."""
        module, _, path = name.partition(":")
        try:
            function = importlib.import_module(module)
            for part in path.split("."):
                function = getattr(function, part)
        except (ImportError, AttributeError, ValueError):
            raise self.fail(f"python has no function {name}") from None

        def call(frame):
            try:
                value = function(*map(to_python, frame.args))
            except Exception as error:
                # A function that can fail has the type Result<T, Text>.
                if result[0] == "Result" and result[2] == "Text":
                    return ("Err", str(error))
                raise self.fail(f"the bound function failed: {error}") from None
            return self.from_python(value, result)

        return Fn(self, call, None)

    def from_python(self, value, ty):
        """Python has no types to check when a binding is saved, so the
        result of a bound function is checked on every call."""
        if ty[0] == "Result":
            return ("Ok", self.from_python(value, ty[1]))
        if ty[0] == "Option":
            return ("None",) if value is None else ("Some", self.from_python(value, ty[1]))
        want = {"Int": int, "Bool": bool, "Text": str}[ty]
        if type(value) is not want or (want is int and not -I64 <= value < I64):
            message = f"the bound function gave {value!r}, which is not a value of type {ty}"
            raise self.fail(message)
        return value


def start(params, program):
    """Read the arguments by the types of the parameters, run, print."""
    try:
        args = [read(ty, value) for ty, value in zip(params, sys.argv[1:])]
        value = program(None)
        print(text(value(args) if isinstance(value, Fn) else value))
    except (Fault, ValueError) as error:
        sys.exit(str(error))


def respond(method, path, query, body):
    """Answer one web request: the status and the text."""
    for want, pattern, keys, has_body, handler, types in ROUTES:
        parts, got = pattern.split("/"), path.split("/")
        fits = len(parts) == len(got) and all(
            bool(g) if p == "{}" else p == g for p, g in zip(parts, got)
        )
        if want != method or not fits:
            continue
        values = [g for p, g in zip(parts, got) if p == "{}"]
        for key in keys:
            if key not in query:
                return 400, f'the query value "{key}" is missing'
            values.append(query[key][0])
        values += [body] if has_body else []
        try:
            args = [read(ty, value) for ty, value in zip(types, values)]
        except ValueError as error:
            return 400, str(error)
        try:
            value = handler(None)(args)
        except Fault as fault:
            return 500, str(fault)
        # Nothing is a 404; an error value is a 400.
        if value == ("None",):
            return 404, "not found"
        if isinstance(value, tuple):
            return (400 if value[0] == "Err" else 200), text(value[1])
        return 200, text(value)
    return 404, f"no route for {method} {path}"


def app(environ, start_response):
    """The WSGI app: any WSGI server can run this file."""
    body = environ["wsgi.input"].read(int(environ.get("CONTENT_LENGTH") or 0)).decode()
    path = environ.get("PATH_INFO", "").encode("latin-1").decode()
    query = urllib.parse.parse_qs(environ.get("QUERY_STRING", ""), keep_blank_values=True)
    status, answer = respond(environ["REQUEST_METHOD"], path, query, body)
    headers = [("Content-Type", "text/plain; charset=utf-8")]
    start_response(f"{status} {http.HTTPStatus(status).phrase}", headers)
    return [answer.encode()]


def serve(port):
    """A small server from the standard library, for this machine only."""
    from wsgiref.simple_server import WSGIRequestHandler, make_server

    class Quiet(WSGIRequestHandler):
        def log_message(self, *args):
            pass

    server = make_server("127.0.0.1", port, app, handler_class=Quiet)
    print(f"listening on http://127.0.0.1:{server.server_port}", flush=True)
    server.serve_forever()
