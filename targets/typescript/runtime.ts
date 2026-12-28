// The Devon runtime for TypeScript on Node. Devon puts the code of a
// program below it. It has the same rules as devon-core. Int values are
// bigint, so they are exact.
import http from "node:http";
// The modules of bound functions: {imports}

type Value = any;

const I64 = 1n << 63n;
const I128 = 1n << 127n;
const DAY = 86_400_000n;

class Fault extends Error {}

function h(hex: string): string {
  return Buffer.from(hex, "hex").toString();
}

function fits(number: bigint, limit = I64): boolean {
  return -limit <= number && number < limit;
}

const abs = (number: bigint) => (number < 0n ? -number : number);

// Division and rest that round down, as in Python.
function floorDiv(a: bigint, b: bigint): bigint {
  const q = a / b;
  return a % b !== 0n && a < 0n !== b < 0n ? q - 1n : q;
}

const floorMod = (a: bigint, b: bigint) => a - floorDiv(a, b) * b;

// n / d as a whole number, rounded with mode.
function divide(n: bigint, d: bigint, mode: string): bigint {
  const whole = n / d;
  const rest = abs(n - whole * d);
  const other = abs(d) - rest;
  let up = true;
  if (mode === "down" || rest < other) up = false;
  else if (mode === "half_even" && rest === other) up = whole % 2n !== 0n;
  const sign = n < 0n === d < 0n ? 1n : -1n;
  return whole + (up ? sign : 0n);
}

// A whole number written with exactly these characters, or null.
function digits(text: string, start: number, end: number): bigint | null {
  const part = text.slice(start, end);
  return part.length === end - start && /^[0-9]+$/.test(part) ? BigInt(part) : null;
}

// The number units / 10^scale, with no zeros at the end of the fraction.
class Dec {
  units: bigint;
  scale: number;

  constructor(units: bigint, scale: number) {
    while (scale > 0 && units % 10n === 0n) {
      units /= 10n;
      scale -= 1;
    }
    this.units = units;
    this.scale = scale;
  }

  static make(units: bigint, scale: number): Dec | null {
    const number = new Dec(units, scale);
    return fits(units, I128) && number.scale <= 38 ? number : null;
  }

  raised(scale: number): bigint | null {
    if (scale < this.scale || scale - this.scale > 38) return null;
    const units = this.units * 10n ** BigInt(scale - this.scale);
    return fits(units, I128) ? units : null;
  }

  add(other: Dec, sign = 1n): Dec | null {
    const scale = Math.max(this.scale, other.scale);
    const [a, b] = [this.raised(scale), other.raised(scale)];
    if (a === null || b === null || !fits(a + sign * b, I128)) return null;
    return Dec.make(a + sign * b, scale);
  }

  mul(other: Dec): Dec | null {
    const units = this.units * other.units;
    return fits(units, I128) ? Dec.make(units, this.scale + other.scale) : null;
  }

  cmp(other: Dec): number {
    const scale = Math.max(this.scale, other.scale);
    let [a, b] = [this.raised(scale), other.raised(scale)];
    // A number that does not fit is further from zero than the other.
    if (a === null) [a, b] = [this.units, 0n];
    else if (b === null) [a, b] = [0n, other.units];
    return a < b! ? -1 : a > b! ? 1 : 0;
  }

  round(places: number, mode: string): Dec {
    if (this.scale <= places) return this;
    return new Dec(divide(this.units, 10n ** BigInt(this.scale - places), mode), places);
  }

  // Both sides are made whole numbers first; null if one does not fit.
  div(other: Dec, places: number, mode: string): Dec | null {
    const shift = places + other.scale - this.scale;
    const n = this.units * 10n ** BigInt(Math.max(shift, 0));
    const d = other.units * 10n ** BigInt(Math.max(-shift, 0));
    if (Math.abs(shift) > 38 || !fits(n, I128) || !fits(d, I128)) return null;
    return Dec.make(divide(n, d, mode), places);
  }

  toString(): string {
    const text = abs(this.units).toString().padStart(this.scale + 1, "0");
    const cut = text.length - this.scale;
    const sign = this.units < 0n ? "-" : "";
    return sign + text.slice(0, cut) + (this.scale ? "." + text.slice(cut) : "");
  }

  static parse(text: string): Dec | null {
    const number = text.startsWith("-") ? text.slice(1) : text;
    const point = number.indexOf(".");
    const whole = point < 0 ? number : number.slice(0, point);
    const fraction = point < 0 ? "" : number.slice(point + 1);
    const good = /^[0-9]+$/.test(whole) && /^[0-9]*$/.test(fraction);
    if (!good || (point >= 0 && !fraction) || fraction.length > 255) return null;
    const units = BigInt(whole + fraction);
    if (units >= I128) return null;
    return Dec.make(number !== text ? -units : units, fraction.length);
  }
}

class Money {
  readonly amount: Dec;
  readonly currency: string;

  constructor(amount: Dec, currency: string) {
    this.amount = amount;
    this.currency = currency;
  }

  toString(): string {
    return `${this.amount} ${this.currency}`;
  }
}

function toDays(year: bigint, month: bigint, day: bigint): bigint {
  if (month <= 2n) year -= 1n;
  const [era, inEra] = [floorDiv(year, 400n), floorMod(year, 400n)];
  const inYear = (153n * (month > 2n ? month - 3n : month + 9n) + 2n) / 5n + day - 1n;
  return era * 146_097n + inEra * 365n + inEra / 4n - inEra / 100n + inYear - 719_468n;
}

function fromDays(days: bigint): [bigint, bigint, bigint] {
  days += 719_468n;
  const [era, inEra] = [floorDiv(days, 146_097n), floorMod(days, 146_097n)];
  const year = (inEra - inEra / 1460n + inEra / 36_524n - inEra / 146_096n) / 365n;
  const inYear = inEra - (365n * year + year / 4n - year / 100n);
  const part = (5n * inYear + 2n) / 153n;
  const month = part < 10n ? part + 3n : part - 9n;
  const day = inYear - (153n * part + 2n) / 5n + 1n;
  return [year + era * 400n + (month <= 2n ? 1n : 0n), month, day];
}

const pad = (number: bigint, width: number) => number.toString().padStart(width, "0");

// A calendar day: days from 1970.
class Day {
  readonly days: bigint;

  constructor(days: bigint) {
    this.days = days;
  }

  static make(days: bigint): Day | null {
    return toDays(1n, 1n, 1n) <= days && days <= toDays(9999n, 12n, 31n) ? new Day(days) : null;
  }

  // A day the month does not have becomes its last day.
  plusMonths(months: bigint): Day | null {
    const [year, month, day] = fromDays(this.days);
    const all = year * 12n + month - 1n + months;
    const [y, m] = [floorDiv(all, 12n), floorMod(all, 12n) + 1n];
    if (y < 1n || y > 9999n) return null;
    const last = (m === 12n ? toDays(y + 1n, 1n, 1n) : toDays(y, m + 1n, 1n)) - toDays(y, m, 1n);
    return Day.make(toDays(y, m, day < last ? day : last));
  }

  toString(): string {
    const [year, month, day] = fromDays(this.days);
    return `${pad(year, 4)}-${pad(month, 2)}-${pad(day, 2)}`;
  }

  static parse(text: string): Day | null {
    const date = [digits(text, 0, 4), digits(text, 5, 7), digits(text, 8, 10)];
    if (date.includes(null)) return null;
    const [year, month, day] = date as bigint[];
    const days = toDays(year, month, day);
    const back = fromDays(days);
    const real = text.length === 10 && text[4] === "-" && text[7] === "-";
    return real && back.every((part, i) => part === date[i]) ? Day.make(days) : null;
  }
}

// A moment in milliseconds from 1970 UTC, shown at an offset in minutes.
class Moment {
  readonly millis: bigint;
  readonly offset: bigint;

  constructor(millis: bigint, offset: bigint) {
    this.millis = millis;
    this.offset = offset;
  }

  static make(millis: bigint, offset: bigint): Moment | null {
    const local = millis + offset * 60_000n;
    const good = fits(millis) && fits(local) && abs(offset) < 24n * 60n;
    return good && Day.make(floorDiv(local, DAY)) ? new Moment(millis, offset) : null;
  }

  plus(span: Span): Moment | null {
    return Moment.make(this.millis + span.millis, this.offset);
  }

  toString(): string {
    const local = this.millis + this.offset * 60_000n;
    const inDay = floorMod(local, DAY);
    const [seconds, millis] = [inDay / 1000n, inDay % 1000n];
    let text = `${new Day(floorDiv(local, DAY))}T${pad(seconds / 3600n, 2)}`;
    text += `:${pad((seconds / 60n) % 60n, 2)}:${pad(seconds % 60n, 2)}`;
    text += millis ? `.${pad(millis, 3)}` : "";
    const offset = abs(this.offset);
    const sign = this.offset < 0n ? "-" : "+";
    return text + `${sign}${pad(offset / 60n, 2)}:${pad(offset % 60n, 2)}`;
  }

  static parse(text: string): Moment | null {
    const date = Day.parse(text.slice(0, 10));
    const clock = [digits(text, 11, 13), digits(text, 14, 16), digits(text, 17, 19)];
    if (date === null || clock.includes(null) || text.length < 20) return null;
    const marks = text[10] === "T" && text[13] === ":" && text[16] === ":";
    const dot = text[19] === ".";
    const millis = dot ? digits(text, 20, 23) : 0n;
    const zone = text.slice(dot ? 23 : 19);
    if (millis === null || zone === "") return null;
    let offset = 0n;
    if (zone !== "Z") {
      const [hours, minutes] = [digits(zone, 1, 3), digits(zone, 4, 6)];
      const good = zone.length === 6 && zone[3] === ":" && "+-".includes(zone[0]);
      if (hours === null || minutes === null || !good || minutes >= 60n) return null;
      offset = (zone[0] === "-" ? -1n : 1n) * (hours * 60n + minutes);
    }
    const [hour, minute, second] = clock as bigint[];
    if (!(marks && hour < 24n && minute < 60n && second < 60n)) return null;
    const local = date.days * DAY + ((hour * 60n + minute) * 60n + second) * 1000n + millis;
    return Moment.make(local - offset * 60_000n, offset);
  }
}

class Span {
  readonly millis: bigint;

  constructor(millis: bigint) {
    this.millis = millis;
  }

  toString(): string {
    return `${new Dec(this.millis, 3)}s`;
  }

  static parse(text: string): Span | null {
    const seconds = text.endsWith("s") ? Dec.parse(text.slice(0, -1)) : null;
    const millis = seconds && seconds.raised(3);
    return millis !== null && fits(millis) ? new Span(millis) : null;
  }
}

class Opt {
  readonly tag: string;
  readonly value?: Value;

  constructor(tag: string, value?: Value) {
    this.tag = tag;
    this.value = value;
  }
}

// The arguments of one call, the frame of the function around it, and
// the function that made it, for Self.
class Frame {
  cache = new Map<Site, Value>();

  readonly args: Value[];
  readonly outer: Frame | null;
  readonly me: Fn;

  constructor(args: Value[], outer: Frame | null, me: Fn) {
    this.args = args;
    this.outer = outer;
    this.me = me;
  }
}

// How many calls can be inside each other, as in the interpreter.
const DEEP = 1000;
let calls = 0;

function frame(env: Frame | null, depth: number): Frame {
  for (let i = 0; i < depth; i++) env = env!.outer;
  return env!;
}

class Fn {
  readonly site: Site;
  readonly code: (e: Frame) => Value;
  readonly env: Frame | null;

  constructor(site: Site, code: (e: Frame) => Value, env: Frame | null) {
    this.site = site;
    this.code = code;
    this.env = env;
  }

  call(args: Value[]): Value {
    if (calls >= DEEP) throw this.site.fail("the calls go too deep");
    calls++;
    try {
      return this.code(new Frame(args, this.env, this));
    } finally {
      calls--;
    }
  }
}

class Tuple {
  items: Value[];
  constructor(items: Value[]) {
    this.items = items;
  }
}

// A value of an Enum type: its case, by place, and the value.
class Variant {
  index: number;
  value: Value;
  constructor(index: number, value: Value) {
    this.index = index;
    this.value = value;
  }
}

// Pairs of a key and a value, with the keys in order.
class Dict {
  keys: Value[];
  values: Value[];
  constructor(keys: Value[], values: Value[]) {
    this.keys = keys;
    this.values = values;
  }

  // The first place whose key is not less than this key, and whether it is this key.
  place(key: Value): [number, boolean] {
    let at = 0;
    while (at < this.keys.length && less(this.keys[at], key)) at++;
    return [at, at < this.keys.length && !less(key, this.keys[at])];
  }

  put(key: Value, value: Value): Dict {
    const [at, found] = this.place(key);
    const [keys, values] = [[...this.keys], [...this.values]];
    keys.splice(at, found ? 1 : 0, key);
    values.splice(at, found ? 1 : 0, value);
    return new Dict(keys, values);
  }
}

// The text form of a value, the same as in the interpreter.
function text(value: Value): string {
  if (value instanceof Fn) return "fn " + value.site.hash;
  if (value instanceof Opt) return value.tag === "None" ? "None" : `${value.tag}(${inner(value.value)})`;
  if (Array.isArray(value)) return "[" + value.map(inner).join(", ") + "]";
  if (value instanceof Tuple) return "(" + value.items.map(inner).join(", ") + ")";
  if (value instanceof Variant) return `${value.index}(${inner(value.value)})`;
  if (value instanceof Dict) return "{" + value.keys.map((k: Value, at: number) => `${inner(k)}: ${inner(value.values[at])}`).join(", ") + "}";
  return String(value);
}

// A value inside another one: text is quoted, so it can be read back.
function inner(value: Value): string {
  return typeof value === "string" ? `"${value.replace(/[\\"]/g, "\\$&")}"` : text(value);
}

function equal(a: Value, b: Value): boolean {
  if (a instanceof Dec) return a.units === b.units && a.scale === b.scale;
  if (a instanceof Money) return a.currency === b.currency && equal(a.amount, b.amount);
  if (a instanceof Opt) return a.tag === b.tag && (a.tag === "None" || equal(a.value, b.value));
  if (a instanceof Fn) return a.site === b.site && a.env === b.env;
  if (a instanceof Day) return a.days === b.days;
  if (a instanceof Moment) return a.millis === b.millis && a.offset === b.offset;
  if (a instanceof Span) return a.millis === b.millis;
  if (Array.isArray(a)) return a.length === b.length && a.every((item, at) => equal(item, b[at]));
  if (a instanceof Tuple) return equal(a.items, b.items);
  if (a instanceof Variant) return a.index === b.index && equal(a.value, b.value);
  if (a instanceof Dict) return equal(a.keys, b.keys) && equal(a.values, b.values);
  return a === b;
}

function less(a: Value, b: Value): boolean {
  if (a instanceof Money) return a.amount.cmp(b.amount) < 0;
  if (a instanceof Dec) return a.cmp(b) < 0;
  if (a instanceof Day) return a.days < b.days;
  if (a instanceof Moment || a instanceof Span) return a.millis < b.millis;
  // Text is in the order of its UTF-8 bytes, as in Rust.
  if (typeof a === "string") return Buffer.compare(Buffer.from(a), Buffer.from(b)) < 0;
  return a < b;
}

// The result, or null if it does not fit in its type.
// a + b, or a - b with sign -1n.
function add(a: Value, b: Value, sign = 1n): Value | null {
  if (a instanceof Money) {
    const amount = a.amount.add(b.amount, sign);
    return amount && new Money(amount, a.currency);
  }
  if (b instanceof Day) return a.days - b.days;
  if (b instanceof Moment) return new Span(a.millis - b.millis);
  if (a instanceof Day) return Day.make(a.days + sign * b);
  if (a instanceof Moment) return a.plus(new Span(sign * b.millis));
  if (a instanceof Span) {
    const millis = a.millis + sign * b.millis;
    return fits(millis) ? new Span(millis) : null;
  }
  if (a instanceof Dec) return a.add(b, sign);
  if (typeof a === "string") return a + b;
  return fits(a + sign * b) ? a + sign * b : null;
}

function div(a: Value, b: Value, places: number, mode: string): Value | null {
  if (a instanceof Money) {
    const amount = a.amount.div(b, places, mode);
    return amount && new Money(amount, a.currency);
  }
  if (a instanceof Dec) return a.div(b, places, mode);
  const whole = divide(a, b, mode);
  return fits(whole) ? whole : null;
}

function mul(a: Value, b: Value): Value | null {
  if (a instanceof Money) {
    const amount = a.amount.mul(b);
    return amount && new Money(amount, a.currency);
  }
  if (a instanceof Dec) return a.mul(b);
  return fits(a * b) ? a * b : null;
}

// A value of a type from its text form.
function read(ty: Value, value: string): Value {
  let got: Value = null;
  if (ty === "Text") got = value;
  if (ty === "Bool" && (value === "true" || value === "false")) got = value === "true";
  if (ty === "Int" && /^[+-]?[0-9]+$/.test(value) && fits(BigInt(value))) got = BigInt(value);
  if (ty === "Money" && value.includes(" ")) {
    const space = value.indexOf(" ");
    const [amount, currency] = [Dec.parse(value.slice(0, space)), value.slice(space + 1)];
    if (amount && /^[A-Z]{3}$/.test(currency)) got = new Money(amount, currency);
  }
  const parse = { Decimal: Dec.parse, Date: Day.parse, DateTime: Moment.parse, Duration: Span.parse }[ty as string];
  if (parse && /^[\x00-\x7f]*$/.test(value)) got = parse(value);
  if (Array.isArray(ty)) {
    const found = inside(ty, value, 0);
    if (found && found[1] === value.length) got = found[0];
  }
  if (got === null) throw new Fault(`argument "${value}" is not a value of type ${typeText(ty)}`);
  return got;
}

// A type as the interpreter prints it.
function typeText(ty: Value): string {
  if (!Array.isArray(ty)) return ty;
  const [kind, ...types] = ty;
  const items = types.map(typeText).join(", ");
  return kind === "Tuple" ? `(${items})` : `${kind}<${items}>`;
}

// A value inside a compound text form and where it ends. Text is
// quoted. Other simple values end before ",", ")", "]", "}" or, but for
// DateTime, ":".
function inside(ty: Value, s: string, at: number): [Value, number] | null {
  if (ty === "Text") {
    if (s[at] !== '"') return null;
    let word = "";
    for (at++; at < s.length; at++) {
      let c = s[at];
      if (c === '"') return [word, at + 1];
      if (c === "\\") {
        c = s[++at];
        if (c !== '"' && c !== "\\") return null;
      }
      word += c;
    }
    return null;
  }
  if (ty === undefined) return null;
  if (!Array.isArray(ty)) {
    const end = s.slice(at).search(ty === "DateTime" ? /[,)\]}]/ : /[,)\]}:]/);
    const stop = end < 0 ? s.length : at + end;
    try {
      return [read(ty, s.slice(at, stop)), stop];
    } catch (error) {
      if (error instanceof Fault) return null;
      throw error;
    }
  }
  const [kind, ...types] = ty;
  if (kind === "Option") return s.startsWith("None", at) ? [new Opt("None"), at + 4] : wrapped("Some", types[0], s, at);
  if (kind === "Result") return wrapped("Ok", types[0], s, at) ?? wrapped("Err", types[1], s, at);
  if (kind === "List") return items(s, at, "[", "]", () => types[0]);
  if (kind === "Map") return pairs(types[0], types[1], s, at);
  if (kind === "Enum") {
    // A case: its place, then its value in brackets: 1("a").
    const number = /^(0|[1-9][0-9]*)\(/.exec(s.slice(at));
    const index = number ? Number(number[1]) : types.length;
    const got = index < types.length ? wrapped("", types[index], s, at + number![1].length) : null;
    return got ? [new Variant(index, got[0].value), got[1]] : null;
  }
  const got = items(s, at, "(", ")", (n) => types[n]);
  return got && got[0].length === types.length ? [new Tuple(got[0]), got[1]] : null;
}

// `{key: value, ...}`, with each key once and in order.
function pairs(keyType: Value, valueType: Value, s: string, at: number): [Value, number] | null {
  if (s[at] !== "{") return null;
  const map = new Dict([], []);
  for (at++; s[at] !== "}"; ) {
    if (map.keys.length > 0) {
      if (!s.startsWith(", ", at)) return null;
      at += 2;
    }
    const key = inside(keyType, s, at);
    const value = key && s.startsWith(": ", key[1]) ? inside(valueType, s, key[1] + 2) : null;
    if (!key || !value) return null;
    if (map.keys.length > 0 && !less(map.keys[map.keys.length - 1], key[0])) return null;
    map.keys.push(key[0]);
    map.values.push(value[0]);
    at = value[1];
  }
  return [map, at + 1];
}

// `tag(value)`, as in Some(5).
function wrapped(tag: string, ty: Value, s: string, at: number): [Value, number] | null {
  if (!s.startsWith(tag + "(", at)) return null;
  const got = inside(ty, s, at + tag.length + 1);
  return got && s[got[1]] === ")" ? [new Opt(tag, got[0]), got[1] + 1] : null;
}

// Values between `open` and `close`, with ", " between them.
function items(s: string, at: number, open: string, close: string, ty: (n: number) => Value): [Value[], number] | null {
  if (s[at] !== open) return null;
  const values: Value[] = [];
  for (at++; s[at] !== close; ) {
    if (values.length > 0) {
      if (!s.startsWith(", ", at)) return null;
      at += 2;
    }
    const got = inside(ty(values.length), s, at);
    if (!got) return null;
    values.push(got[0]);
    at = got[1];
  }
  return [values, at + 1];
}

// A node inside the code.
class Site {
  kept: Value;
  done = false;

  readonly kind: string;
  readonly hash: string;
  readonly data: Value;

  constructor(kind: string, hash: string, data: Value) {
    this.kind = kind;
    this.hash = hash;
    this.data = data;
  }

  fail(message: string): Fault {
    return new Fault(`${this.kind} ${this.hash}: ${message}`);
  }

  strict(inputs: Value[]): Value {
    const kind = this.kind;
    if (["Int", "Bool", "Text", "Decimal", "Date", "DateTime", "Duration"].includes(kind)) return this.data;
    if (["Some", "None", "Ok", "Err"].includes(kind)) return new Opt(kind, inputs[0]);
    if (kind === "Money") return new Money(inputs[0], this.data);
    if (kind === "Not") return !inputs[0];
    if (kind === "List") return inputs;
    if (kind === "Tuple") return new Tuple(inputs);
    if (kind === "ToDecimal") return new Dec(inputs[0], 0);
    if (kind === "ToInt") {
      if (inputs[0].scale > 0) throw this.fail("the number is not whole");
      if (!fits(inputs[0].units)) throw this.fail("the result does not fit in its type");
      return inputs[0].units;
    }
    if (kind === "Amount") return inputs[0].amount;
    if (kind === "Currency") return inputs[0].currency;
    if (kind === "Field") return inputs[0].items[this.data];
    if (kind === "Case") return new Variant(this.data, inputs[0]);
    if (kind === "Size") return BigInt(inputs[0].length);
    if (kind === "Map") return new Dict([], []);
    if (kind === "Put") return inputs[0].put(inputs[1], inputs[2]);
    if (kind === "Lookup") {
      const [at, found] = inputs[0].place(inputs[1]);
      return found ? new Opt("Some", inputs[0].values[at]) : new Opt("None");
    }
    if (kind === "Keys") return [...inputs[0].keys];
    if (kind === "Sort") {
      const items = [...inputs[0]];
      if (items.some((item) => item instanceof Money && item.currency !== items[0].currency)) {
        throw this.fail("the two amounts have different currencies");
      }
      return items.sort((a, b) => (less(a, b) ? -1 : less(b, a) ? 1 : 0));
    }
    if (kind === "Get") {
      const [items, at] = inputs;
      return at >= 0n && at < BigInt(items.length) ? new Opt("Some", items[Number(at)]) : new Opt("None");
    }
    if (kind === "Append") return [...inputs[0], inputs[1]];
    if (kind === "Split") return inputs[1] === "" ? [...inputs[0]] : inputs[0].split(inputs[1]);
    if (kind === "Join") return inputs[0].join(inputs[1]);
    if (kind === "Show") return text(inputs[0]);
    if (kind === "Parse") {
      try {
        return new Opt("Some", read(this.data, inputs[0]));
      } catch (error) {
        if (error instanceof Fault) return new Opt("None");
        throw error;
      }
    }
    // Text is counted in code points, not in UTF-16 units.
    if (kind === "Length") return BigInt([...inputs[0]].length);
    if (kind === "Contains") return inputs[0].includes(inputs[1]);
    if (kind === "Slice") {
      const chars = [...inputs[0]];
      const size = BigInt(chars.length);
      const start = inputs[1] < 0n ? 0n : inputs[1] > size ? size : inputs[1];
      const end = inputs[2] < start ? start : inputs[2] > size ? size : inputs[2];
      return chars.slice(Number(start), Number(end)).join("");
    }
    if (kind === "DateOf") return new Day(floorDiv(inputs[0].millis + inputs[0].offset * 60_000n, DAY));
    if (kind === "Weekday") return floorMod(inputs[0].days + 3n, 7n) + 1n;
    const part = ["Year", "Month", "Day"].indexOf(kind);
    if (part >= 0) return fromDays(inputs[0].days)[part];
    if (kind === "Round") {
      const [places, mode] = this.data;
      const value = inputs[0];
      if (value instanceof Money) return new Money(value.amount.round(places, mode), value.currency);
      return value.round(places, mode);
    }
    const [a, b] = inputs;
    if (kind === "Equal") return equal(a, b);
    if (a instanceof Money && b instanceof Money && a.currency !== b.currency) {
      throw this.fail("the two amounts have different currencies");
    }
    if (kind === "Less") return less(a, b);
    if (kind === "Div" && (b === 0n || (b instanceof Dec && b.units === 0n))) {
      throw this.fail("division by zero");
    }
    let result;
    if (kind === "Div") result = div(a, b, ...(this.data as [number, string]));
    else if (kind === "Mul") result = mul(a, b);
    else if (kind === "AddMonths") result = a.plusMonths(b);
    else result = add(a, b, kind === "Sub" ? -1n : 1n);
    if (result === null) throw this.fail("the result does not fit in its type");
    return result;
  }

  truth(value: Value): boolean {
    return value;
  }

  param(env: Frame): Value {
    const [depth, index] = this.data;
    return frame(env, depth).args[index];
  }

  // Self: the function value that made the frame at this depth.
  me(env: Frame): Fn {
    return frame(env, this.data).me;
  }

  function(code: (e: Frame) => Value, env: Frame | null): Fn {
    return new Fn(this, code, env);
  }

  call(fn: Fn, args: Value[]): Value {
    return fn.call(args);
  }

  // Match: only the branch of the case that happened runs.
  pick(value: Opt, first: () => Fn, second: () => Fn): Value {
    if (value.tag === "None") return second();
    const branch = value.tag === "Some" || value.tag === "Ok" ? first() : second();
    return branch.call([value.value]);
  }

  // Switch: only the function of the case runs.
  choose(value: Variant, branches: ((e: Frame | null) => Value)[], e: Frame | null): Value {
    return branches[value.index](e).call([value.value]);
  }

  // Loop: the body gets the value so far and the step, from 0.
  repeat(count: bigint, value: Value, body: Fn): Value {
    for (let step = 0n; step < count; step++) value = body.call([value, step]);
    return value;
  }

  // Fold: the body gets the value so far and each item.
  fold(items: Value[], value: Value, body: Fn): Value {
    for (const item of items) value = body.call([value, item]);
    return value;
  }

  // Keep one result for each frame at this depth.
  framed(env: Frame, depth: number, run: () => Value): Value {
    const cache = frame(env, depth).cache;
    if (!cache.has(this)) cache.set(this, run());
    return cache.get(this);
  }

  // Keep one result for the whole run.
  once(run: () => Value): Value {
    if (!this.done) {
      this.kept = run();
      this.done = true;
    }
    return this.kept;
  }

  unbound(): Value {
    throw this.fail("an external node needs a binding to run");
  }

  // An external node bound to a JavaScript function. JavaScript does not
  // know Devon types, so the values are changed and checked on every
  // call, as in Python.
  bound(fn: Value, result: Value): Fn {
    const site = this;
    const code = (e: Frame) => {
      if (typeof fn !== "function") throw site.fail(`the bound value is not a function`);
      let value: Value;
      try {
        value = fn(...e.args.map((arg) => site.toJs(arg)));
      } catch (error) {
        // A function that can fail has the type Result<T, Text>.
        const message = error instanceof Error ? error.message : String(error);
        if (result[0] === "Result" && result[2] === "Text") return new Opt("Err", message);
        throw site.fail(`the bound function failed: ${message}`);
      }
      return site.fromJs(value, result);
    };
    return new Fn(this, code, null);
  }

  // An Int is a JavaScript number if it is exact as one; an Option is
  // null or the value.
  toJs(value: Value): Value {
    if (value instanceof Opt) return value.tag === "None" ? null : this.toJs(value.value);
    if (typeof value !== "bigint") return value;
    if (abs(value) > BigInt(Number.MAX_SAFE_INTEGER)) throw this.fail(`${value} is too big for a JavaScript number`);
    return Number(value);
  }

  fromJs(value: Value, ty: Value): Value {
    if (ty[0] === "Result") return new Opt("Ok", this.fromJs(value, ty[1]));
    if (ty[0] === "Option") return value == null ? new Opt("None") : new Opt("Some", this.fromJs(value, ty[1]));
    if (ty === "Int" && Number.isSafeInteger(value)) return BigInt(value);
    if (ty === "Int" && typeof value === "bigint" && fits(value)) return value;
    if (ty === "Text" && typeof value === "string") return value;
    if (ty === "Bool" && typeof value === "boolean") return value;
    const shown = typeof value === "bigint" ? `${value}n` : (JSON.stringify(value) ?? String(value));
    throw this.fail(`the bound function gave ${shown}, which is not a value of type ${ty}`);
  }
}

// Read the arguments by the types of the parameters, run, give the text.
function run(params: Value[], program: (e: Frame | null) => Value, args: string[]): string {
  const values = params.map((ty, i) => read(ty, args[i]));
  const value = program(null);
  return text(value instanceof Fn ? value.call(values) : value);
}

function start(params: Value[], program: (e: Frame | null) => Value): void {
  try {
    console.log(run(params, program, process.argv.slice(2)));
  } catch (error) {
    if (!(error instanceof Fault)) throw error;
    process.stderr.write(error.message + "\n");
    process.exitCode = 1;
  }
}

// The test kit: one line for each case, a result or an error, with a
// back slash and a new line written as two characters.
function check(cases: [Value[], (e: Frame | null) => Value, string[]][]): void {
  const lines = cases.map(([params, program, args]) => {
    let line: string;
    try {
      line = run(params, program, args);
    } catch (error) {
      if (!(error instanceof Fault)) throw error;
      line = "error: " + error.message;
    }
    return line.replaceAll("\\", "\\\\").replaceAll("\n", "\\n") + "\n";
  });
  process.stdout.write(lines.join(""));
}

type Route = [string, string, string[], boolean, (e: Frame | null) => Value, Value[]];

// Answer one web request: the status and the text.
function respond(routes: Route[], method: string, path: string, query: URLSearchParams, body: string): [number, string] {
  for (const [want, pattern, keys, hasBody, handler, types] of routes) {
    const [parts, got] = [pattern.split("/"), path.split("/")];
    const fit = parts.length === got.length && parts.every((p, i) => (p === "{}" ? got[i] !== "" : p === got[i]));
    if (want !== method || !fit) continue;
    const values = got.filter((_, i) => parts[i] === "{}");
    for (const key of keys) {
      if (!query.has(key)) return [400, `the query value "${key}" is missing`];
      values.push(query.get(key)!);
    }
    if (hasBody) values.push(body);
    let args: Value[];
    try {
      args = types.map((ty, i) => read(ty, values[i]));
    } catch (error) {
      return [400, (error as Error).message];
    }
    let value: Value;
    try {
      value = handler(null).call(args);
    } catch (error) {
      return [500, (error as Error).message];
    }
    // Nothing is a 404; an error value is a 400.
    if (value instanceof Opt) {
      if (value.tag === "None") return [404, "not found"];
      return [value.tag === "Err" ? 400 : 200, text(value.value)];
    }
    return [200, text(value)];
  }
  return [404, `no route for ${method} ${path}`];
}

// A small server from the standard library, for this machine only.
function serve(routes: Route[], port: number): void {
  const server = http.createServer((request, response) => {
    const chunks: Buffer[] = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const url = new URL(request.url!, "http://devon");
      const path = decodeURIComponent(url.pathname);
      const body = Buffer.concat(chunks).toString();
      const [status, answer] = respond(routes, request.method!, path, url.searchParams, body);
      const length = Buffer.byteLength(answer);
      response.writeHead(status, { "Content-Type": "text/plain; charset=utf-8", "Content-Length": length });
      response.end(answer);
    });
  });
  server.listen(port, "127.0.0.1", () => {
    const address = server.address() as { port: number };
    console.log(`listening on http://127.0.0.1:${address.port}`);
  });
}
