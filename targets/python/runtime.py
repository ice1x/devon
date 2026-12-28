# The Devon runtime for Python. Devon puts the code of a program below it.
import http
import functools
import importlib
import itertools
import re
import sys
import urllib.parse

I64 = 1 << 63
I128 = 1 << 127
DAY = 86_400_000


def fits(number, limit=I64):
    return -limit <= number < limit


def quotient(a, b):
    """Integer division toward zero, as in Rust."""
    q = abs(a) // abs(b)
    return q if (a >= 0) == (b > 0) else -q


def divide(n, d, mode):
    """n / d as a whole number, rounded with mode."""
    whole = quotient(n, d)
    rest, unit = abs(n - whole * d), abs(d)
    half = (rest > unit - rest) - (rest < unit - rest)
    if mode == "down" or half < 0:
        up = False
    elif mode == "half_even" and half == 0:
        up = whole % 2 != 0
    else:
        up = True
    sign = 1 if (n < 0) == (d < 0) else -1
    return whole + (sign if up else 0)


def digits(text, start, end):
    """A whole number written with exactly these characters, or None."""
    part = text[start:end]
    ok = len(part) == end - start and re.fullmatch("[0-9]+", part)
    return int(part) if ok else None


class Dec:
    """The number units / 10^scale, with no zeros at the end of the
    fraction. The same rules as `Decimal` in devon-core."""

    __slots__ = ("units", "scale")

    def __init__(self, units, scale):
        while scale > 0 and units % 10 == 0:
            units, scale = quotient(units, 10), scale - 1
        self.units, self.scale = units, scale

    @staticmethod
    def new(units, scale):
        number = Dec(units, scale)
        return number if fits(units, I128) and number.scale <= 38 else None

    def raised(self, scale):
        if scale < self.scale or scale - self.scale > 38:
            return None
        units = self.units * 10 ** (scale - self.scale)
        return units if fits(units, I128) else None

    def add(self, other, sign=1):
        scale = max(self.scale, other.scale)
        a, b = self.raised(scale), other.raised(scale)
        if a is None or b is None or not fits(a + sign * b, I128):
            return None
        return Dec.new(a + sign * b, scale)

    def mul(self, other):
        units = self.units * other.units
        return Dec.new(units, self.scale + other.scale) if fits(units, I128) else None

    def cmp(self, other):
        scale = max(self.scale, other.scale)
        a, b = self.raised(scale), other.raised(scale)
        if a is None:
            # A number that does not fit is further from zero than the other.
            a, b = self.units, 0
        elif b is None:
            a, b = 0, other.units
        return (a > b) - (a < b)

    def round(self, places, mode):
        if self.scale <= places:
            return self
        return Dec(divide(self.units, 10 ** (self.scale - places), mode), places)

    def div(self, other, places, mode):
        """Both sides are made whole numbers first; None if one does not fit."""
        shift = places + other.scale - self.scale
        n, d = self.units * 10 ** max(shift, 0), other.units * 10 ** max(-shift, 0)
        if abs(shift) > 38 or not fits(n, I128) or not fits(d, I128):
            return None
        return Dec.new(divide(n, d, mode), places)

    def __eq__(self, other):
        return isinstance(other, Dec) and (self.units, self.scale) == (other.units, other.scale)

    def __str__(self):
        text = str(abs(self.units)).rjust(self.scale + 1, "0")
        whole, fraction = text[: len(text) - self.scale], text[len(text) - self.scale :]
        return ("-" if self.units < 0 else "") + whole + ("." + fraction if self.scale else "")

    @staticmethod
    def parse(text):
        number = text[1:] if text.startswith("-") else text
        whole, point, fraction = number.partition(".")
        good = re.fullmatch("[0-9]+", whole) and re.fullmatch("[0-9]*", fraction)
        if not good or (point and not fraction) or len(fraction) > 255:
            return None
        units = int(whole + fraction)
        if units >= I128:
            return None
        return Dec.new(-units if number != text else units, len(fraction))


class Money:
    def __init__(self, amount, currency):
        self.amount, self.currency = amount, currency

    def __eq__(self, other):
        return isinstance(other, Money) and (self.amount, self.currency) == (other.amount, other.currency)

    def __str__(self):
        return f"{self.amount} {self.currency}"


def to_days(year, month, day):
    year = year - 1 if month <= 2 else year
    era, in_era = year // 400, year % 400
    in_year = (153 * (month - 3 if month > 2 else month + 9) + 2) // 5 + day - 1
    return era * 146_097 + in_era * 365 + in_era // 4 - in_era // 100 + in_year - 719_468


def from_days(days):
    days += 719_468
    era, in_era = days // 146_097, days % 146_097
    year = (in_era - in_era // 1460 + in_era // 36_524 - in_era // 146_096) // 365
    in_year = in_era - (365 * year + year // 4 - year // 100)
    part = (5 * in_year + 2) // 153
    month = part + 3 if part < 10 else part - 9
    return year + era * 400 + (month <= 2), month, in_year - (153 * part + 2) // 5 + 1


PARTS = ("Year", "Month", "Day")


class Date:
    def __init__(self, days):
        self.days = days

    @staticmethod
    def new(days):
        return Date(days) if to_days(1, 1, 1) <= days <= to_days(9999, 12, 31) else None

    def __eq__(self, other):
        return isinstance(other, Date) and self.days == other.days

    def plus_months(self, months):
        """A day the month does not have becomes its last day."""
        year, month, day = from_days(self.days)
        year, month = divmod(year * 12 + month - 1 + months, 12)
        if not 1 <= year <= 9999:
            return None
        last = to_days(*((year + 1, 1) if month == 11 else (year, month + 2)), 1) - to_days(year, month + 1, 1)
        return Date.new(to_days(year, month + 1, min(day, last)))

    def __str__(self):
        return "%04d-%02d-%02d" % from_days(self.days)

    @staticmethod
    def parse(text):
        date = digits(text, 0, 4), digits(text, 5, 7), digits(text, 8, 10)
        if None in date:
            return None
        days = to_days(*date)
        real = len(text) == 10 and text[4] == "-" and text[7] == "-" and from_days(days) == date
        return Date.new(days) if real else None


class DateTime:
    """A moment in milliseconds from 1970 UTC, shown at an offset in minutes."""

    def __init__(self, millis, offset):
        self.millis, self.offset = millis, offset

    @staticmethod
    def new(millis, offset):
        local = millis + offset * 60_000
        good = fits(millis) and fits(local) and abs(offset) < 24 * 60
        return DateTime(millis, offset) if good and Date.new(local // DAY) else None

    def plus(self, duration):
        return DateTime.new(self.millis + duration.millis, self.offset)

    def __eq__(self, other):
        return isinstance(other, DateTime) and (self.millis, self.offset) == (other.millis, other.offset)

    def __str__(self):
        local = self.millis + self.offset * 60_000
        seconds, millis = divmod(local % DAY, 1000)
        year, month, day = from_days(local // DAY)
        text = "%04d-%02d-%02dT%02d:%02d:%02d" % (year, month, day, seconds // 3600, seconds // 60 % 60, seconds % 60)
        text += ".%03d" % millis if millis else ""
        sign = "-" if self.offset < 0 else "+"
        return text + "%s%02d:%02d" % (sign, abs(self.offset) // 60, abs(self.offset) % 60)

    @staticmethod
    def parse(text):
        date = Date.parse(text[:10])
        clock = digits(text, 11, 13), digits(text, 14, 16), digits(text, 17, 19)
        if date is None or None in clock or len(text) < 20:
            return None
        marks = (text[10], text[13], text[16]) == ("T", ":", ":")
        millis, zone = (digits(text, 20, 23), text[23:]) if text[19] == "." else (0, text[19:])
        if millis is None or zone == "":
            return None
        if zone == "Z":
            offset = 0
        else:
            hours, minutes = digits(zone, 1, 3), digits(zone, 4, 6)
            good = len(zone) == 6 and zone[3] == ":" and zone[0] in "+-"
            if hours is None or minutes is None or not good or minutes >= 60:
                return None
            offset = (-1 if zone[0] == "-" else 1) * (hours * 60 + minutes)
        hour, minute, second = clock
        if not (marks and hour < 24 and minute < 60 and second < 60):
            return None
        local = date.days * DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis
        return DateTime.new(local - offset * 60_000, offset)


class Duration:
    def __init__(self, millis):
        self.millis = millis

    def __eq__(self, other):
        return isinstance(other, Duration) and self.millis == other.millis

    def __str__(self):
        return f"{Dec(self.millis, 3)}s"

    @staticmethod
    def parse(text):
        seconds = Dec.parse(text[:-1]) if text.endswith("s") else None
        millis = seconds and seconds.raised(3)
        return Duration(millis) if millis is not None and fits(millis) else None


def less(a, b):
    if isinstance(a, Money):
        a, b = a.amount, b.amount
    if isinstance(a, Dec):
        return a.cmp(b) < 0
    key = {Date: "days", DateTime: "millis", Duration: "millis"}.get(type(a))
    return getattr(a, key) < getattr(b, key) if key else a < b


def add(a, b, sign=1):
    """a + b, or a - b with sign -1. None if the result does not fit in its type."""
    if isinstance(a, Money):
        amount = a.amount.add(b.amount, sign)
        return amount and Money(amount, a.currency)
    if isinstance(b, (Date, DateTime)):
        key = "days" if isinstance(a, Date) else "millis"
        between = getattr(a, key) - getattr(b, key)
        return between if key == "days" else Duration(between)
    if isinstance(a, Date):
        return Date.new(a.days + sign * b)
    if isinstance(a, DateTime):
        return a.plus(Duration(sign * b.millis))
    if isinstance(a, Duration):
        millis = a.millis + sign * b.millis
        return Duration(millis) if fits(millis) else None
    if isinstance(a, Dec):
        return a.add(b, sign)
    return a + b if isinstance(a, str) else a + sign * b if fits(a + sign * b) else None


def div(a, b, places, mode):
    if isinstance(a, Money):
        amount = a.amount.div(b, places, mode)
        return amount and Money(amount, a.currency)
    if isinstance(a, Dec):
        return a.div(b, places, mode)
    whole = divide(a, b, mode)
    return whole if fits(whole) else None


def mul(a, b):
    if isinstance(a, Money):
        amount = a.amount.mul(b)
        return amount and Money(amount, a.currency)
    if isinstance(a, Dec):
        return a.mul(b)
    return a * b if fits(a * b) else None


class Fault(Exception):
    pass


class Frame:
    """The arguments of one call, the frame of the function around it,
    and the function that made it, for Self."""

    def __init__(self, args, outer, me):
        self.args, self.outer, self.cache, self.me = args, outer, {}, me


# How many calls can be inside each other, as in the interpreter.
DEEP = 1000
calls = 0
sys.setrecursionlimit(100_000)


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
        global calls
        if calls >= DEEP:
            raise self.site.fail("the calls go too deep")
        calls += 1
        try:
            return self.code(Frame(args, self.env, self))
        finally:
            calls -= 1


class Map:
    """Pairs of a key and a value, with the keys in order."""

    def __init__(self, pairs):
        self.pairs = pairs

    def __eq__(self, other):
        return isinstance(other, Map) and self.pairs == other.pairs

    def place(self, key):
        """The first place whose key is not less than this key."""
        return next((i for i, (k, _) in enumerate(self.pairs) if not less(k, key)), len(self.pairs))

    def has(self, at, key):
        return at < len(self.pairs) and not less(key, self.pairs[at][0])

    def put(self, key, value):
        at, pairs = self.place(key), list(self.pairs)
        pairs[at:at + self.has(at, key)] = [(key, value)]
        return Map(pairs)

    def get(self, key):
        at = self.place(key)
        return ("Some", self.pairs[at][1]) if self.has(at, key) else ("None",)


def text(value, inner=False):
    """The text form of a value, the same as in the interpreter. Text
    inside another value is quoted."""
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, str):
        quoted = value.replace("\\", "\\\\").replace('"', '\\"')
        return f'"{quoted}"' if inner else value
    if isinstance(value, Fn):
        return "fn " + value.site.hash
    if isinstance(value, tuple) and value[0] == "Case":
        return f"{value[1]}({text(value[2], True)})"
    if isinstance(value, tuple) and value[0] == "Tuple":
        return "(" + ", ".join(text(item, True) for item in value[1:]) + ")"
    if isinstance(value, tuple):
        return value[0] + "".join(f"({text(item, True)})" for item in value[1:])
    if isinstance(value, list):
        return "[" + ", ".join(text(item, True) for item in value) + "]"
    if isinstance(value, Map):
        return "{" + ", ".join(f"{text(k, True)}: {text(v, True)}" for k, v in value.pairs) + "}"
    return str(value)


def read(ty, value):
    """A value of a type from its text form."""
    if isinstance(ty, tuple):
        got = inside(ty, value, 0)
        if got and got[1] == len(value):
            return got[0]
    elif ty == "Text":
        return value
    elif ty == "Bool" and value in ("true", "false"):
        return value == "true"
    elif ty == "Int" and re.fullmatch("[+-]?[0-9]+", value) and fits(int(value)):
        return int(value)
    elif ty == "Money" and " " in value:
        amount, currency = value.split(" ", 1)
        amount = Dec.parse(amount)
        if amount and re.fullmatch("[A-Z]{3}", currency):
            return Money(amount, currency)
    parse = {"Decimal": Dec, "Date": Date, "DateTime": DateTime, "Duration": Duration}.get(ty)
    value_read = parse and value.isascii() and parse.parse(value)
    if value_read:
        return value_read
    raise ValueError(f'argument "{value}" is not a value of type {type_text(ty)}')


def type_text(ty):
    """A type as the interpreter prints it."""
    if isinstance(ty, str):
        return ty
    inner = ", ".join(map(type_text, ty[1:]))
    return f"({inner})" if ty[0] == "Tuple" else f"{ty[0]}<{inner}>"


def inside(ty, s, at):
    """A value inside a compound text form and where it ends, or None.
    Text is quoted. Other simple values end before ",", ")", "]", "}"
    or, but for DateTime, ":"."""
    if ty == "Text":
        if not s.startswith('"', at):
            return None
        word, at = [], at + 1
        while at < len(s):
            c = s[at]
            if c == '"':
                return "".join(word), at + 1
            if c == "\\":
                at += 1
                if at == len(s) or s[at] not in '"\\':
                    return None
                c = s[at]
            word.append(c)
            at += 1
        return None
    if isinstance(ty, str):
        stops = ",)]}" if ty == "DateTime" else ",)]}:"
        ends = [i for i in (s.find(c, at) for c in stops) if i >= 0]
        end = min(ends, default=len(s))
        try:
            return read(ty, s[at:end]), end
        except ValueError:
            return None
    kind = ty[0]
    if kind == "Option":
        if s.startswith("None", at):
            return ("None",), at + 4
        return wrapped("Some", ty[1], s, at)
    if kind == "Result":
        return wrapped("Ok", ty[1], s, at) or wrapped("Err", ty[2], s, at)
    if kind == "Map":
        return pairs(ty, s, at)
    if kind == "Enum":
        # A case: its place, then its value in brackets: 1("a").
        number = re.compile("0|[1-9][0-9]*").match(s, at)
        if not number or int(number.group()) >= len(ty) - 1:
            return None
        index = int(number.group())
        got = wrapped("", ty[1 + index], s, number.end())
        return (("Case", index, got[0][1]), got[1]) if got else None
    types = iter(ty[1:]) if kind == "Tuple" else itertools.repeat(ty[1])
    got = items(s, at, "([" [kind == "List"], ")]"[kind == "List"], types)
    if not got or kind == "List":
        return got
    values, at = got
    return (("Tuple", *values), at) if len(values) == len(ty) - 1 else None


def pairs(ty, s, at):
    """`{key: value, ...}`, with each key once and in order."""
    if not s.startswith("{", at):
        return None
    found, at = [], at + 1
    while not s.startswith("}", at):
        if found:
            if not s.startswith(", ", at):
                return None
            at += 2
        key = inside(ty[1], s, at)
        value = key and s.startswith(": ", key[1]) and inside(ty[2], s, key[1] + 2)
        if not value or (found and not less(found[-1][0], key[0])):
            return None
        found.append((key[0], value[0]))
        at = value[1]
    return Map(found), at + 1


def wrapped(tag, ty, s, at):
    """`tag(value)`, as in Some(5)."""
    if not s.startswith(tag + "(", at):
        return None
    got = inside(ty, s, at + len(tag) + 1)
    if got and s.startswith(")", got[1]):
        return (tag, got[0]), got[1] + 1
    return None


def items(s, at, open, close, types):
    """Values between `open` and `close`, with ", " between them."""
    if not s.startswith(open, at):
        return None
    values, at = [], at + 1
    while not s.startswith(close, at):
        if values:
            if not s.startswith(", ", at):
                return None
            at += 2
        ty = next(types, None)
        got = ty and inside(ty, s, at)
        if not got:
            return None
        values.append(got[0])
        at = got[1]
    return values, at + 1


def to_python(value):
    """An Option is None or the value itself, as Python code expects."""
    if isinstance(value, tuple):
        return None if value == ("None",) else to_python(value[1])
    return value


class Site:
    """A node inside the code. Option, Result and tuple values are tuples:
    ("Some", x), ("None",), ("Ok", x), ("Err", x), ("Tuple", x, y)."""

    def __init__(self, kind, hash, data):
        self.kind, self.hash, self.data = kind, hash, data

    def fail(self, message):
        return Fault(f"{self.kind} {self.hash}: {message}")

    def strict(self, inputs):
        kind = self.kind
        if kind in ("Int", "Bool", "Text", "Decimal", "Date", "DateTime", "Duration"):
            return self.data
        if kind in ("Some", "None", "Ok", "Err"):
            return (kind, *inputs)
        if kind == "Money":
            return Money(inputs[0], self.data)
        if kind == "Not":
            return not inputs[0]
        if kind == "List":
            return list(inputs)
        if kind == "ToDecimal":
            return Dec(inputs[0], 0)
        if kind == "ToInt":
            number = inputs[0]
            if number.scale > 0:
                raise self.fail("the number is not whole")
            if not fits(number.units):
                raise self.fail("the result does not fit in its type")
            return number.units
        if kind == "Amount":
            return inputs[0].amount
        if kind == "Currency":
            return inputs[0].currency
        if kind == "Tuple":
            return ("Tuple", *inputs)
        if kind == "Case":
            return ("Case", self.data, inputs[0])
        if kind == "Field":
            return inputs[0][1 + self.data]
        if kind == "Map":
            return Map([])
        if kind == "Put":
            return inputs[0].put(inputs[1], inputs[2])
        if kind == "Lookup":
            return inputs[0].get(inputs[1])
        if kind == "Keys":
            return [k for k, _ in inputs[0].pairs]
        if kind == "Sort":
            if len({item.currency for item in inputs[0] if isinstance(item, Money)}) > 1:
                raise self.fail("the two amounts have different currencies")
            order = functools.cmp_to_key(lambda a, b: -1 if less(a, b) else int(less(b, a)))
            return sorted(inputs[0], key=order)
        if kind == "Size":
            return len(inputs[0])
        if kind == "Get":
            items, at = inputs
            return ("Some", items[at]) if 0 <= at < len(items) else ("None",)
        if kind == "Append":
            return inputs[0] + [inputs[1]]
        if kind == "Split":
            word, by = inputs
            return word.split(by) if by else list(word)
        if kind == "Join":
            return inputs[1].join(inputs[0])
        if kind == "Show":
            return text(inputs[0])
        if kind == "Parse":
            try:
                return ("Some", read(self.data, inputs[0]))
            except ValueError:
                return ("None",)
        if kind == "Length":
            return len(inputs[0])
        if kind == "Slice":
            word, start, end = inputs
            start = min(max(start, 0), len(word))
            return word[start:min(max(end, start), len(word))]
        if kind == "Contains":
            return inputs[1] in inputs[0]
        if kind == "DateOf":
            return Date((inputs[0].millis + inputs[0].offset * 60_000) // DAY)
        if kind == "Weekday":
            return (inputs[0].days + 3) % 7 + 1
        if kind in PARTS:
            return from_days(inputs[0].days)[PARTS.index(kind)]
        if kind == "Round":
            value = inputs[0]
            if isinstance(value, Money):
                return Money(value.amount.round(*self.data), value.currency)
            return value.round(*self.data)
        a, b = inputs
        if kind == "Equal":
            return a == b
        if isinstance(a, Money) and isinstance(b, Money) and a.currency != b.currency:
            raise self.fail("the two amounts have different currencies")
        if kind == "Less":
            return less(a, b)
        if kind == "Div":
            if b == 0 or b == Dec(0, 0):
                raise self.fail("division by zero")
            result = div(a, b, *self.data)
        elif kind == "Mul":
            result = mul(a, b)
        elif kind == "AddMonths":
            result = a.plus_months(b)
        else:
            result = add(a, b, -1 if kind == "Sub" else 1)
        if result is None:
            raise self.fail("the result does not fit in its type")
        return result

    def truth(self, value):
        return value

    def param(self, env):
        depth, index = self.data
        return frame(env, depth).args[index]

    def function(self, code, env):
        return Fn(self, code, env)

    def me(self, env):
        """Self: the function value that made the frame at this depth."""
        return frame(env, self.data).me

    def call(self, function, args):
        return function(args)

    def switch(self, value, branches, env):
        """Switch: only the function of the case runs."""
        return branches[value[1]](env)([value[2]])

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

    def fold(self, items, value, body):
        """Fold: the body gets the value so far and each item."""
        for item in items:
            value = body([value, item])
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


def run(params, program, args):
    """Read the arguments by the types of the parameters, run, give the text."""
    values = [read(ty, value) for ty, value in zip(params, args)]
    value = program(None)
    return text(value(values) if isinstance(value, Fn) else value)


def start(params, program):
    try:
        print(run(params, program, sys.argv[1:]))
    except (Fault, ValueError) as error:
        sys.exit(str(error))


def check(cases):
    """The test kit: one line for each case, a result or an error, with
    a back slash and a new line written as two characters."""
    for params, program, args in cases:
        try:
            line = run(params, program, args)
        except (Fault, ValueError) as error:
            line = f"error: {error}"
        print(line.replace("\\", "\\\\").replace("\n", "\\n"))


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
