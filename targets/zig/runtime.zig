// The Devon runtime for Zig. Devon puts the code of a program below it.
// It has the same rules as devon-core and the C runtime. A fault is the
// error Fault, with its text in faultText. Memory is never given back:
// a program runs once.
const std = @import("std");
const c = std.c;
const eql = std.mem.eql;

// The files of bound functions: {imports}

const gpa = std.heap.c_allocator;
const dayMs: i64 = 86400000;

fn alloc(comptime Item: type, n: usize) []Item {
    return gpa.alloc(Item, n) catch @panic("out of memory");
}

fn copyText(s: []const u8) []const u8 {
    const out = alloc(u8, s.len);
    @memcpy(out, s);
    return out;
}

// Text that grows.
const Buf = struct {
    items: std.ArrayList(u8) = .empty,

    fn put(b: *Buf, s: []const u8) void {
        b.items.appendSlice(gpa, s) catch @panic("out of memory");
    }
};

fn join(parts: []const []const u8) []const u8 {
    return std.mem.concat(gpa, u8, parts) catch @panic("out of memory");
}

const Fault = error{Fault};
var faultText: []const u8 = "";

fn fault(message: []const u8) Fault {
    faultText = message;
    return error.Fault;
}

// a + b, or a - b; null if it does not fit.
fn plus(a: i64, b: i64, sub: bool) ?i64 {
    const r = if (sub) @subWithOverflow(a, b) else @addWithOverflow(a, b);
    return if (r[1] != 0) null else r[0];
}

// 10^power, if it fits in 128 bits.
fn ten(power: i32) ?i128 {
    var out: i128 = 1;
    var i: i32 = 0;
    while (i < power) : (i += 1) {
        const r = @mulWithOverflow(out, 10);
        if (r[1] != 0) return null;
        out = r[0];
    }
    return out;
}

fn magnitude(x: i128) u128 {
    return if (x < 0) 0 -% @as(u128, @bitCast(x)) else @intCast(x);
}

fn show128(x: i128, b: *Buf) void {
    var rest = magnitude(x);
    var all: [48]u8 = undefined;
    var at: usize = 48;
    while (true) {
        at -= 1;
        all[at] = '0' + @as(u8, @intCast(rest % 10));
        rest /= 10;
        if (rest == 0) break;
    }
    b.put(all[at..]);
}

// n / d as a whole number, rounded with mode; null if it does not fit.
fn divide(n: i128, d: i128, mode: []const u8) ?i128 {
    if (n == std.math.minInt(i128) and d == -1) return null;
    var whole = @divTrunc(n, d);
    const r = magnitude(@rem(n, d));
    const other = magnitude(d) - r;
    var up = true;
    if (eql(u8, mode, "down") or r < other) {
        up = false;
    } else if (eql(u8, mode, "half_even") and r == other) {
        up = @rem(whole, 2) != 0;
    }
    if (up) whole += if ((n < 0) == (d < 0)) 1 else -1;
    return whole;
}

// The number units / 10^scale, with no zeros at the end of the fraction.
const Dec = struct { units: i128, scale: i32 };

fn normal(units: i128, scale: i32) Dec {
    var d: Dec = .{ .units = units, .scale = scale };
    while (d.scale > 0 and @rem(d.units, 10) == 0) {
        d.units = @divTrunc(d.units, 10);
        d.scale -= 1;
    }
    return d;
}

fn made(units: i128, scale: i32) ?Dec {
    const d = normal(units, scale);
    return if (d.scale > 38) null else d;
}

fn raised(d: Dec, to: i32) ?i128 {
    if (to < d.scale or to - d.scale > 38) return null;
    const r = @mulWithOverflow(d.units, ten(to - d.scale) orelse return null);
    return if (r[1] != 0) null else r[0];
}

fn decAdd(a: Dec, b: Dec, sub: bool) ?Dec {
    const to = @max(a.scale, b.scale);
    const x = raised(a, to) orelse return null;
    const y = raised(b, to) orelse return null;
    const r = if (sub) @subWithOverflow(x, y) else @addWithOverflow(x, y);
    return if (r[1] != 0) null else made(r[0], to);
}

fn decMul(a: Dec, b: Dec) ?Dec {
    const r = @mulWithOverflow(a.units, b.units);
    return if (r[1] != 0) null else made(r[0], a.scale + b.scale);
}

fn decCmp(a: Dec, b: Dec) std.math.Order {
    const to = @max(a.scale, b.scale);
    // A number that does not fit is further from zero than the other.
    const x = raised(a, to) orelse return std.math.order(a.units, 0);
    const y = raised(b, to) orelse return std.math.order(0, b.units);
    return std.math.order(x, y);
}

fn decRound(d: Dec, places: i32, mode: []const u8) Dec {
    if (d.scale <= places) return d;
    return normal(divide(d.units, ten(d.scale - places).?, mode).?, places);
}

// Both sides are made whole numbers first; null if one does not fit.
fn decDiv(a: Dec, b: Dec, places: i32, mode: []const u8) ?Dec {
    const shift = places + b.scale - a.scale;
    if (shift > 38 or shift < -38) return null;
    const n = @mulWithOverflow(a.units, ten(@max(shift, 0)).?);
    const m = @mulWithOverflow(b.units, ten(@max(-shift, 0)).?);
    if (n[1] != 0 or m[1] != 0) return null;
    return made(divide(n[0], m[0], mode) orelse return null, places);
}

fn showDec(d: Dec, b: *Buf) void {
    var digits: Buf = .{};
    show128(d.units, &digits);
    var all: Buf = .{};
    var i = digits.items.items.len;
    while (i < @as(usize, @intCast(d.scale)) + 1) : (i += 1) all.put("0");
    all.put(digits.items.items);
    const s = all.items.items;
    const scale: usize = @intCast(d.scale);
    if (d.units < 0) b.put("-");
    b.put(s[0 .. s.len - scale]);
    if (scale > 0) {
        b.put(".");
        b.put(s[s.len - scale ..]);
    }
}

fn onlyDigits(s: []const u8, many: bool) bool {
    if (many and s.len == 0) return false;
    for (s) |ch| {
        if (ch < '0' or ch > '9') return false;
    }
    return true;
}

fn parseDec(t: []const u8) ?Dec {
    const minus = t.len > 0 and t[0] == '-';
    const s = if (minus) t[1..] else t;
    const point = std.mem.indexOfScalar(u8, s, '.');
    const whole = s[0 .. point orelse s.len];
    const fraction = if (point) |p| s[p + 1 ..] else "";
    if (!onlyDigits(whole, true) or !onlyDigits(fraction, false) or (point != null and fraction.len == 0) or
        fraction.len > 255) return null;
    var units: u128 = 0;
    const limit: u128 = 1 << 127;
    for (s) |ch| {
        if (ch == '.') continue;
        const digit: u128 = ch - '0';
        if (units > (limit - digit) / 10) return null;
        units = units * 10 + digit;
    }
    if (units >= limit) return null;
    const signed: i128 = @intCast(units);
    return made(if (minus) -signed else signed, @intCast(fraction.len));
}

fn toDays(year_in: i64, month: i64, d: i64) i64 {
    const year = if (month <= 2) year_in - 1 else year_in;
    const era = @divFloor(year, 400);
    const inEra = @mod(year, 400);
    const shifted = if (month > 2) month - 3 else month + 9;
    const inYear = @divTrunc(153 * shifted + 2, 5) + d - 1;
    return era * 146097 + inEra * 365 + @divTrunc(inEra, 4) - @divTrunc(inEra, 100) + inYear - 719468;
}

const Ymd = struct { year: i64, month: i64, day: i64 };

fn fromDays(days_in: i64) Ymd {
    const days = days_in + 719468;
    const era = @divFloor(days, 146097);
    const inEra = @mod(days, 146097);
    var year = @divTrunc(inEra - @divTrunc(inEra, 1460) + @divTrunc(inEra, 36524) - @divTrunc(inEra, 146096), 365);
    const inYear = inEra - (365 * year + @divTrunc(year, 4) - @divTrunc(year, 100));
    const p = @divTrunc(5 * inYear + 2, 153);
    const month = if (p < 10) p + 3 else p - 9;
    if (month <= 2) year += 1;
    return .{ .year = year + era * 400, .month = month, .day = inYear - @divTrunc(153 * p + 2, 5) + 1 };
}

fn goodDate(days: i64) bool {
    return toDays(1, 1, 1) <= days and days <= toDays(9999, 12, 31);
}

// A day the month does not have becomes its last day.
fn plusMonths(date: i64, months: i64) ?i64 {
    const old = fromDays(date);
    const all = plus(old.year * 12 + old.month - 1, months, false) orelse return null;
    const y = @divFloor(all, 12);
    const m = @mod(all, 12) + 1;
    if (y < 1 or y > 9999) return null;
    const next = if (m == 12) toDays(y + 1, 1, 1) else toDays(y, m + 1, 1);
    const days = toDays(y, m, @min(old.day, next - toDays(y, m, 1)));
    return if (goodDate(days)) days else null;
}

fn pad(b: *Buf, number: i64, comptime width: usize) void {
    var all: [32]u8 = undefined;
    b.put(std.fmt.bufPrint(&all, "{d:0>" ++ std.fmt.comptimePrint("{d}", .{width}) ++ "}", .{@as(u64, @intCast(number))}) catch unreachable);
}

fn showDate(days: i64, b: *Buf) void {
    const d = fromDays(days);
    pad(b, d.year, 4);
    b.put("-");
    pad(b, d.month, 2);
    b.put("-");
    pad(b, d.day, 2);
}

fn goodMoment(millis: i64, offset: i64) bool {
    const local = plus(millis, offset * 60000, false) orelse return false;
    return offset > -24 * 60 and offset < 24 * 60 and goodDate(@divFloor(local, dayMs));
}

fn showDateTime(millis: i64, offset: i64, b: *Buf) void {
    const local = millis + offset * 60000;
    const inDay = @mod(local, dayMs);
    const seconds = @divTrunc(inDay, 1000);
    const rest = @rem(inDay, 1000);
    showDate(@divFloor(local, dayMs), b);
    b.put("T");
    pad(b, @divTrunc(seconds, 3600), 2);
    b.put(":");
    pad(b, @rem(@divTrunc(seconds, 60), 60), 2);
    b.put(":");
    pad(b, @rem(seconds, 60), 2);
    if (rest != 0) {
        b.put(".");
        pad(b, rest, 3);
    }
    b.put(if (offset < 0) "-" else "+");
    const size = if (offset < 0) -offset else offset;
    pad(b, @divTrunc(size, 60), 2);
    b.put(":");
    pad(b, @rem(size, 60), 2);
}

// A whole number written with exactly these characters.
fn digitsAt(t: []const u8, start: usize, end: usize) ?i64 {
    if (end > t.len or !onlyDigits(t[start..end], true)) return null;
    var out: i64 = 0;
    for (t[start..end]) |ch| out = out * 10 + (ch - '0');
    return out;
}

fn parseDate(t: []const u8) ?i64 {
    const year = digitsAt(t, 0, 4) orelse return null;
    const month = digitsAt(t, 5, 7) orelse return null;
    const d = digitsAt(t, 8, 10) orelse return null;
    if (t.len != 10 or t[4] != '-' or t[7] != '-') return null;
    const days = toDays(year, month, d);
    const back = fromDays(days);
    if (back.year != year or back.month != month or back.day != d or !goodDate(days)) return null;
    return days;
}

const Moment = struct { millis: i64, offset: i64 };

fn parseDateTime(t: []const u8) ?Moment {
    if (t.len < 20) return null;
    const date = parseDate(t[0..10]) orelse return null;
    const hour = digitsAt(t, 11, 13) orelse return null;
    const minute = digitsAt(t, 14, 16) orelse return null;
    const second = digitsAt(t, 17, 19) orelse return null;
    const marks = t[10] == 'T' and t[13] == ':' and t[16] == ':';
    var part: i64 = 0;
    var zone = t[19..];
    if (t[19] == '.') {
        part = digitsAt(t, 20, 23) orelse return null;
        zone = t[23..];
    }
    var offset: i64 = 0;
    if (zone.len == 0) return null;
    if (!eql(u8, zone, "Z")) {
        const hours = digitsAt(zone, 1, 3) orelse return null;
        const minutes = digitsAt(zone, 4, 6) orelse return null;
        const good = zone.len == 6 and zone[3] == ':' and (zone[0] == '+' or zone[0] == '-');
        if (!good or minutes >= 60) return null;
        offset = (hours * 60 + minutes) * @as(i64, if (zone[0] == '-') -1 else 1);
    }
    if (!marks or hour >= 24 or minute >= 60 or second >= 60) return null;
    const local = date * dayMs + ((hour * 60 + minute) * 60 + second) * 1000 + part;
    const millis = local - offset * 60000;
    return if (goodMoment(millis, offset)) .{ .millis = millis, .offset = offset } else null;
}

fn parseDuration(t: []const u8) ?i64 {
    if (t.len == 0 or t[t.len - 1] != 's') return null;
    const seconds = parseDec(t[0 .. t.len - 1]) orelse return null;
    const millis = raised(seconds, 3) orelse return null;
    return std.math.cast(i64, millis);
}

const Code = *const fn (?*Frame) Fault!Value;

const Value = union(enum) {
    nil,
    int: i64,
    boolean: bool,
    text: []const u8,
    dec: Dec,
    money: struct { amount: Dec, currency: []const u8 },
    date: i64,
    datetime: Moment,
    duration: i64,
    none,
    some: *const Value,
    ok: *const Value,
    err: *const Value,
    list: []const Value,
    tuple: []const Value,
    // A value of an Enum type: its case, by place, then the value.
    choice: []const Value,
    // Pairs of a key and a value, with the keys in order.
    dict: struct { keys: []const Value, values: []const Value },
    func: *const Fn,
    // The data of Round and Div.
    round: struct { places: i32, mode: []const u8 },
    // The data of Param.
    at: struct { depth: usize, index: usize },
};

fn copyValues(all: []const Value) []const Value {
    const out = alloc(Value, all.len);
    @memcpy(out, all);
    return out;
}

// A copy with room for one more value at the end.
fn longer(all: []const Value) []Value {
    const out = alloc(Value, all.len + 1);
    @memcpy(out[0..all.len], all);
    return out;
}

fn boxed(v: Value) *const Value {
    const out = gpa.create(Value) catch @panic("out of memory");
    out.* = v;
    return out;
}

fn mkInt(n: i64) Value {
    return .{ .int = n };
}
fn mkBool(b: bool) Value {
    return .{ .boolean = b };
}
fn txt(s: []const u8) Value {
    return .{ .text = s };
}
fn mkDec(units: i128, scale: i32) Value {
    return .{ .dec = .{ .units = units, .scale = scale } };
}
fn mkDate(days: i64) Value {
    return .{ .date = days };
}
fn mkDateTime(millis: i64, offset: i64) Value {
    return .{ .datetime = .{ .millis = millis, .offset = offset } };
}
fn mkDuration(millis: i64) Value {
    return .{ .duration = millis };
}
fn mkMoney(amount: Dec, currency: []const u8) Value {
    return .{ .money = .{ .amount = amount, .currency = currency } };
}
fn mkRound(places: i32, mode: []const u8) Value {
    return .{ .round = .{ .places = places, .mode = mode } };
}
fn mkAt(depth: usize, index: usize) Value {
    return .{ .at = .{ .depth = depth, .index = index } };
}
fn mkSome(v: Value) Value {
    return .{ .some = boxed(v) };
}
fn mkOk(v: Value) Value {
    return .{ .ok = boxed(v) };
}
fn mkErr(v: Value) Value {
    return .{ .err = boxed(v) };
}

fn h(hex: []const u8) Value {
    const out = alloc(u8, hex.len / 2);
    for (out, 0..) |*byte, i| byte.* = std.fmt.parseInt(u8, hex[2 * i .. 2 * i + 2], 16) catch unreachable;
    return txt(out);
}

// The name of a type with the types inside it, like "Option<Int>".
fn ty(open: []const u8, inner: []const Value, close: []const u8) Value {
    var b: Buf = .{};
    b.put(open);
    for (inner, 0..) |item, i| {
        if (i > 0) b.put(", ");
        b.put(item.text);
    }
    b.put(close);
    return txt(b.items.items);
}

const Site = struct {
    kind: []const u8,
    hash: []const u8,
    data: Value,
    kept: Value = .nil,
    done: bool = false,
};

var T: []Site = &.{};

fn site(i: usize, kind: []const u8, hash: []const u8, data: Value) void {
    if (i >= T.len) T = gpa.realloc(T, 2 * i + 16) catch @panic("out of memory");
    T[i] = .{ .kind = kind, .hash = hash, .data = data };
}

fn fail(s: *const Site, message: []const u8) Fault {
    return fault(join(&.{ s.kind, " ", s.hash, ": ", message }));
}

// Results kept in a frame, one for each site.
const Kept = struct { site: *const Site, value: Value, next: ?*Kept };

// The arguments of one call, the frame of the function around it, and
// the function that made it, for Self.
const Frame = struct {
    args: []const Value,
    outer: ?*Frame,
    kept: ?*Kept = null,
    me: *const Fn,
};

// How many calls can be inside each other, as in the interpreter.
const deep = 1000;
var calls: u32 = 0;

const Fn = struct { site: *const Site, code: Code, env: ?*Frame };

fn frameAt(env: ?*Frame, depth: usize) *Frame {
    var f = env.?;
    var left = depth;
    while (left > 0) : (left -= 1) f = f.outer.?;
    return f;
}

fn call(callee: Value, args: []const Value) Fault!Value {
    const fun = callee.func;
    if (calls >= deep) return fail(fun.site, "the calls go too deep");
    const f = gpa.create(Frame) catch @panic("out of memory");
    f.* = .{ .args = copyValues(args), .outer = fun.env, .me = fun };
    calls += 1;
    defer calls -= 1;
    return fun.code(f);
}

// Self: the function value that made the frame at this depth.
fn me(s: *const Site, env: ?*Frame) Value {
    return .{ .func = frameAt(env, s.data.at.depth).me };
}

fn truth(v: Value) bool {
    return v.boolean;
}

fn param(s: *const Site, env: ?*Frame) Value {
    return frameAt(env, s.data.at.depth).args[s.data.at.index];
}

fn function(s: *const Site, code: Code, env: ?*Frame) Value {
    const f = gpa.create(Fn) catch @panic("out of memory");
    f.* = .{ .site = s, .code = code, .env = env };
    return .{ .func = f };
}

// Match: only the branch of the case that happened runs.
// Switch: only the function of the case runs.
fn choose(v: Value, branches: []const Code, e: ?*Frame) Fault!Value {
    return call(try branches[@intCast(v.choice[0].int)](e), &.{v.choice[1]});
}

fn pick(v: Value, first: Code, second: Code, e: ?*Frame) Fault!Value {
    return switch (v) {
        .none => second(e),
        .err => |inside_value| call(try second(e), &.{inside_value.*}),
        .some, .ok => |inside_value| call(try first(e), &.{inside_value.*}),
        else => unreachable,
    };
}

// Loop: the body gets the value so far and the step, from 0.
fn repeat(in: []const Value) Fault!Value {
    var v = in[1];
    var step: i64 = 0;
    while (step < in[0].int) : (step += 1) v = try call(in[2], &.{ v, mkInt(step) });
    return v;
}

// Fold: the body gets the value so far and each item.
fn fold(in: []const Value) Fault!Value {
    var v = in[1];
    for (in[0].list) |item| v = try call(in[2], &.{ v, item });
    return v;
}

// The place of a result kept for each frame at this depth.
fn slot(env: ?*Frame, depth: usize, s: *const Site) *Value {
    const f = frameAt(env, depth);
    var k = f.kept;
    while (k) |known| : (k = known.next) {
        if (known.site == s) return &known.value;
    }
    const fresh = gpa.create(Kept) catch @panic("out of memory");
    fresh.* = .{ .site = s, .value = .nil, .next = f.kept };
    f.kept = fresh;
    return &fresh.value;
}

fn unbound(s: *const Site) Fault!Value {
    return fail(s, "an external node needs a binding to run");
}

// Whether this frame is a call of the function of this site.
fn called(e: ?*Frame, s: *const Site) bool {
    return if (e) |f| f.me.site == s else false;
}

// The result of a bound Zig function. An error is an Err for
// Result<T, Text>, else a fault. The compiler checks that the result is
// a `Want`.
fn bound(s: *const Site, result: Value, comptime Want: type, got: anytype) Fault!Value {
    const err = std.mem.startsWith(u8, result.text, "Result<") and std.mem.endsWith(u8, result.text, ", Text>");
    if (@typeInfo(@TypeOf(got)) == .error_union) {
        const value = got catch |e| {
            if (err) return mkErr(txt(@errorName(e)));
            return fail(s, join(&.{ "the bound function failed: ", @errorName(e) }));
        };
        return bound(s, result, Want, value);
    }
    const value: Value = switch (Want) {
        i64 => if (@typeInfo(@TypeOf(got)) != .int and @typeInfo(@TypeOf(got)) != .comptime_int)
            @compileError("the bound function does not give an integer")
        else
            mkInt(std.math.cast(i64, got) orelse return fail(s, "the bound function gave a number too big for Int")),
        bool => mkBool(got),
        else => txt(copyText(got)),
    };
    return if (err) mkOk(value) else value;
}

// Code to take an argument of a bound function.
fn asInt(v: Value) i64 {
    return v.int;
}
fn asBool(v: Value) bool {
    return v.boolean;
}
fn asText(v: Value) []const u8 {
    return v.text;
}

// A value inside another one: text is quoted, so it can be read back.
fn showInner(v: Value, b: *Buf) void {
    if (v != .text) return show(v, b);
    b.put("\"");
    for (v.text) |ch| {
        if (ch == '"' or ch == '\\') b.put("\\");
        b.put(&.{ch});
    }
    b.put("\"");
}

fn showItems(items: []const Value, b: *Buf) void {
    for (items, 0..) |item, i| {
        if (i > 0) b.put(", ");
        showInner(item, b);
    }
}

// The text form of a value, the same as in the interpreter.
fn show(v: Value, b: *Buf) void {
    var number: [32]u8 = undefined;
    switch (v) {
        .int => |n| b.put(std.fmt.bufPrint(&number, "{d}", .{n}) catch unreachable),
        .boolean => |x| b.put(if (x) "true" else "false"),
        .text => |s| b.put(s),
        .dec => |d| showDec(d, b),
        .money => |m| {
            showDec(m.amount, b);
            b.put(" ");
            b.put(m.currency);
        },
        .date => |days| showDate(days, b),
        .datetime => |m| showDateTime(m.millis, m.offset, b),
        .duration => |millis| {
            showDec(normal(millis, 3), b);
            b.put("s");
        },
        .list => |items| {
            b.put("[");
            showItems(items, b);
            b.put("]");
        },
        .tuple => |items| {
            b.put("(");
            showItems(items, b);
            b.put(")");
        },
        .choice => |items| {
            show(items[0], b);
            b.put("(");
            showInner(items[1], b);
            b.put(")");
        },
        .dict => |d| {
            b.put("{");
            for (d.keys, d.values, 0..) |key, value, i| {
                if (i > 0) b.put(", ");
                showInner(key, b);
                b.put(": ");
                showInner(value, b);
            }
            b.put("}");
        },
        .none => b.put("None"),
        .some, .ok, .err => |x| {
            b.put(switch (v) {
                .some => "Some(",
                .ok => "Ok(",
                else => "Err(",
            });
            showInner(x.*, b);
            b.put(")");
        },
        .func => |f| {
            b.put("fn ");
            b.put(f.site.hash);
        },
        else => unreachable,
    }
}

fn shown(v: Value) []const u8 {
    var b: Buf = .{};
    show(v, &b);
    return b.items.items;
}

fn decEqual(a: Dec, b: Dec) bool {
    return a.scale == b.scale and a.units == b.units;
}

fn allEqual(x: []const Value, y: []const Value) bool {
    if (x.len != y.len) return false;
    for (x, y) |a, b| {
        if (!equal(a, b)) return false;
    }
    return true;
}

fn equal(a: Value, b: Value) bool {
    return switch (a) {
        .none, .some, .ok, .err => std.meta.activeTag(a) == std.meta.activeTag(b) and switch (a) {
            .none => true,
            .some => |x| equal(x.*, b.some.*),
            .ok => |x| equal(x.*, b.ok.*),
            else => equal(a.err.*, b.err.*),
        },
        .money => |m| eql(u8, m.currency, b.money.currency) and decEqual(m.amount, b.money.amount),
        .list => |x| allEqual(x, b.list),
        .tuple => |x| allEqual(x, b.tuple),
        .choice => |x| allEqual(x, b.choice),
        .dict => |d| allEqual(d.keys, b.dict.keys) and allEqual(d.values, b.dict.values),
        .func => |f| f.site == b.func.site and f.env == b.func.env,
        .datetime => |m| m.millis == b.datetime.millis,
        .dec => |d| decEqual(d, b.dec),
        .text => |s| eql(u8, s, b.text),
        .boolean => |x| x == b.boolean,
        .int => |n| n == b.int,
        .date => |n| n == b.date,
        .duration => |n| n == b.duration,
        else => unreachable,
    };
}

fn less(a: Value, b: Value) bool {
    return switch (a) {
        .money => |m| decCmp(m.amount, b.money.amount) == .lt,
        .dec => |d| decCmp(d, b.dec) == .lt,
        .datetime => |m| m.millis < b.datetime.millis,
        .text => |s| std.mem.order(u8, s, b.text) == .lt,
        .int => |n| n < b.int,
        .date => |n| n < b.date,
        .duration => |n| n < b.duration,
        else => unreachable,
    };
}

// The result, or null if it does not fit in its type. a + b, or a - b.
fn add(a: Value, b: Value, sub: bool) ?Value {
    return switch (a) {
        .money => |m| mkMoney(decAdd(m.amount, b.money.amount, sub) orelse return null, m.currency),
        .date => |days| if (b == .date) mkInt(days - b.date) else blk: {
            const n = plus(days, b.int, sub) orelse return null;
            break :blk if (goodDate(n)) mkDate(n) else null;
        },
        .datetime => |m| if (b == .datetime) mkDuration(m.millis - b.datetime.millis) else blk: {
            const n = plus(m.millis, b.duration, sub) orelse return null;
            break :blk if (goodMoment(n, m.offset)) mkDateTime(n, m.offset) else null;
        },
        .duration => |n| mkDuration(plus(n, b.duration, sub) orelse return null),
        .dec => |d| .{ .dec = decAdd(d, b.dec, sub) orelse return null },
        .text => |s| txt(join(&.{ s, b.text })),
        else => mkInt(plus(a.int, b.int, sub) orelse return null),
    };
}

fn divValue(a: Value, b: Value, r: Value) ?Value {
    const places = r.round.places;
    const mode = r.round.mode;
    return switch (a) {
        .money => |m| mkMoney(decDiv(m.amount, b.dec, places, mode) orelse return null, m.currency),
        .dec => |d| .{ .dec = decDiv(d, b.dec, places, mode) orelse return null },
        else => mkInt(std.math.cast(i64, divide(a.int, b.int, mode) orelse return null) orelse return null),
    };
}

fn mul(a: Value, b: Value) ?Value {
    return switch (a) {
        .money => |m| mkMoney(decMul(m.amount, b.dec) orelse return null, m.currency),
        .dec => |d| .{ .dec = decMul(d, b.dec) orelse return null },
        else => blk: {
            const r = @mulWithOverflow(a.int, b.int);
            break :blk if (r[1] != 0) null else mkInt(r[0]);
        },
    };
}

// The first place whose key is not less than this key, and whether it is this key.
const Place = struct { at: usize, found: bool };

fn place(keys: []const Value, key: Value) Place {
    var at: usize = 0;
    while (at < keys.len and less(keys[at], key)) at += 1;
    return .{ .at = at, .found = at < keys.len and !less(key, keys[at]) };
}

fn has(s: []const u8, at: usize, word: []const u8) bool {
    return at <= s.len and std.mem.startsWith(u8, s[at..], word);
}

fn compound(type_name: []const u8) bool {
    return std.mem.indexOfAny(u8, type_name, "<(") != null;
}

// A value of a type from its text form, or null.
fn parse(type_name: []const u8, value: []const u8) ?Value {
    if (eql(u8, type_name, "Text")) return txt(value);
    if (eql(u8, type_name, "Bool")) {
        if (!eql(u8, value, "true") and !eql(u8, value, "false")) return null;
        return mkBool(value.len == 4);
    }
    if (eql(u8, type_name, "Int")) {
        const sign = value.len > 0 and (value[0] == '-' or value[0] == '+');
        if (!onlyDigits(value[@intFromBool(sign)..], true)) return null;
        return mkInt(std.fmt.parseInt(i64, value, 10) catch return null);
    }
    if (eql(u8, type_name, "Decimal")) return .{ .dec = parseDec(value) orelse return null };
    if (eql(u8, type_name, "Money")) {
        const space = std.mem.indexOfScalar(u8, value, ' ') orelse return null;
        const currency = value[space + 1 ..];
        var code = currency.len == 3;
        for (currency) |ch| code = code and ch >= 'A' and ch <= 'Z';
        if (!code) return null;
        return mkMoney(parseDec(value[0..space]) orelse return null, currency);
    }
    if (eql(u8, type_name, "Date")) return mkDate(parseDate(value) orelse return null);
    if (eql(u8, type_name, "DateTime")) return .{ .datetime = parseDateTime(value) orelse return null };
    if (eql(u8, type_name, "Duration")) return mkDuration(parseDuration(value) orelse return null);
    if (!compound(type_name)) return null;
    const got = inside(type_name, value, 0) orelse return null;
    return if (got.end == value.len) got.value else null;
}

// The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
fn typeArgs(type_name: []const u8) []const []const u8 {
    const open = std.mem.indexOfAny(u8, type_name, "<(").?;
    const in = type_name[open + 1 .. type_name.len - 1];
    var out: std.ArrayList([]const u8) = .empty;
    var depth: i32 = 0;
    var start: usize = 0;
    var i: usize = 0;
    while (i <= in.len) : (i += 1) {
        const ch = if (i < in.len) in[i] else ',';
        if (ch == '<' or ch == '(') depth += 1;
        if (ch == '>' or ch == ')') depth -= 1;
        if (ch == ',' and depth == 0) {
            if (i > start) out.append(gpa, in[start..i]) catch @panic("out of memory");
            start = i + 2;
        }
    }
    return out.items;
}

const Got = struct { value: Value, end: usize };

// `tag(value)`, as in Some(5).
fn wrapped(word: []const u8, type_name: []const u8, s: []const u8, at: usize) ?Got {
    if (!has(s, at, word)) return null;
    const got = inside(type_name, s, at + word.len) orelse return null;
    if (!has(s, got.end, ")")) return null;
    const v: Value = switch (word[0]) {
        'S' => mkSome(got.value),
        'O' => mkOk(got.value),
        else => mkErr(got.value),
    };
    return .{ .value = v, .end = got.end + 1 };
}

const Items = struct { values: []const Value, end: usize };

// Values between `open` and `close`, with ", " between them.
fn itemsIn(s: []const u8, start: usize, open: u8, close: u8, types: []const []const u8, many: bool) ?Items {
    if (start >= s.len or s[start] != open) return null;
    var out: std.ArrayList(Value) = .empty;
    var at = start + 1;
    while (!(at < s.len and s[at] == close)) {
        if (out.items.len > 0) {
            if (!has(s, at, ", ")) return null;
            at += 2;
        }
        const which = if (many) 0 else out.items.len;
        if (which >= types.len) return null;
        const got = inside(types[which], s, at) orelse return null;
        out.append(gpa, got.value) catch @panic("out of memory");
        at = got.end;
    }
    return .{ .values = out.items, .end = at + 1 };
}

// `{key: value, ...}`, with each key once and in order.
fn pairs(key_type: []const u8, value_type: []const u8, s: []const u8, start: usize) ?Got {
    if (start >= s.len or s[start] != '{') return null;
    var keys: std.ArrayList(Value) = .empty;
    var vals: std.ArrayList(Value) = .empty;
    var at = start + 1;
    while (!(at < s.len and s[at] == '}')) {
        if (keys.items.len > 0) {
            if (!has(s, at, ", ")) return null;
            at += 2;
        }
        const key = inside(key_type, s, at) orelse return null;
        if (!has(s, key.end, ": ")) return null;
        const value = inside(value_type, s, key.end + 2) orelse return null;
        if (keys.items.len > 0 and !less(keys.items[keys.items.len - 1], key.value)) return null;
        keys.append(gpa, key.value) catch @panic("out of memory");
        vals.append(gpa, value.value) catch @panic("out of memory");
        at = value.end;
    }
    return .{ .value = .{ .dict = .{ .keys = keys.items, .values = vals.items } }, .end = at + 1 };
}

// A value inside a compound text form and where it ends. Text is
// quoted. Other simple values end before ",", ")", "]", "}" or, but for
// DateTime, ":".
fn inside(type_name: []const u8, s: []const u8, start: usize) ?Got {
    if (eql(u8, type_name, "Text")) {
        if (start >= s.len or s[start] != '"') return null;
        var word: Buf = .{};
        var at = start + 1;
        while (at < s.len) : (at += 1) {
            var ch = s[at];
            if (ch == '"') return .{ .value = txt(word.items.items), .end = at + 1 };
            if (ch == '\\') {
                at += 1;
                if (at == s.len or (s[at] != '"' and s[at] != '\\')) return null;
                ch = s[at];
            }
            word.put(&.{ch});
        }
        return null;
    }
    if (!compound(type_name)) {
        const stops: []const u8 = if (eql(u8, type_name, "DateTime")) ",)]}" else ",)]}:";
        const stop = std.mem.indexOfAnyPos(u8, s, start, stops) orelse s.len;
        return .{ .value = parse(type_name, s[start..stop]) orelse return null, .end = stop };
    }
    const types = typeArgs(type_name);
    if (type_name[0] == '(') {
        const got = itemsIn(s, start, '(', ')', types, false) orelse return null;
        if (got.values.len != types.len) return null;
        return .{ .value = .{ .tuple = got.values }, .end = got.end };
    }
    if (std.mem.startsWith(u8, type_name, "Option<")) {
        if (has(s, start, "None")) return .{ .value = .none, .end = start + 4 };
        return wrapped("Some(", types[0], s, start);
    }
    if (std.mem.startsWith(u8, type_name, "Result<")) {
        return wrapped("Ok(", types[0], s, start) orelse wrapped("Err(", types[1], s, start);
    }
    if (std.mem.startsWith(u8, type_name, "Map<")) return pairs(types[0], types[1], s, start);
    if (std.mem.startsWith(u8, type_name, "Enum<")) {
        // A case: its place, then its value in brackets: 1("a").
        var stop = start;
        var index: usize = 0;
        while (stop < s.len and std.ascii.isDigit(s[stop]) and stop - start < 9) : (stop += 1) {
            index = index * 10 + (s[stop] - '0');
        }
        const good = stop > start and (stop - start == 1 or s[start] != '0') and index < types.len;
        if (!good) return null;
        const got = wrapped("(", types[index], s, stop) orelse return null;
        return .{ .value = .{ .choice = copyValues(&.{ mkInt(@intCast(index)), got.value.err.* }) }, .end = got.end };
    }
    const got = itemsIn(s, start, '[', ']', types, true) orelse return null;
    return .{ .value = .{ .list = got.values }, .end = got.end };
}

fn readArg(type_name: Value, value: Value) Fault!Value {
    return parse(type_name.text, value.text) orelse
        fault(join(&.{ "argument \"", value.text, "\" is not a value of type ", type_name.text }));
}

// The Unicode code points of a text, each as its own text.
fn chars(t: []const u8) []const Value {
    var out: std.ArrayList(Value) = .empty;
    var at: usize = 0;
    while (at < t.len) {
        var size: usize = 1;
        while (at + size < t.len and (t[at + size] & 0xC0) == 0x80) size += 1;
        out.append(gpa, txt(t[at .. at + size])) catch @panic("out of memory");
        at += size;
    }
    return out.items;
}

fn different(s: *const Site, a: Value, b: Value) Fault!void {
    if (b == .money and !eql(u8, a.money.currency, b.money.currency)) {
        return fail(s, "the two amounts have different currencies");
    }
}

fn lessFirst(_: void, a: Value, b: Value) bool {
    return less(a, b);
}

fn strict(s: *const Site, a: []const Value) Fault!Value {
    const kind = s.kind;
    const is = struct {
        fn f(k: []const u8, name: []const u8) bool {
            return eql(u8, k, name);
        }
    }.f;
    if (is(kind, "Int") or is(kind, "Bool") or is(kind, "Text") or is(kind, "Decimal") or is(kind, "Date") or
        is(kind, "DateTime") or is(kind, "Duration")) return s.data;
    if (is(kind, "None")) return .none;
    if (is(kind, "Some")) return mkSome(a[0]);
    if (is(kind, "Ok")) return mkOk(a[0]);
    if (is(kind, "Err")) return mkErr(a[0]);
    if (is(kind, "Money")) return mkMoney(a[0].dec, s.data.text);
    if (is(kind, "Not")) return mkBool(!a[0].boolean);
    if (is(kind, "List")) return .{ .list = copyValues(a) };
    if (is(kind, "Tuple")) return .{ .tuple = copyValues(a) };
    if (is(kind, "Case")) return .{ .choice = copyValues(&.{ s.data, a[0] }) };
    if (is(kind, "ToDecimal")) return mkDec(a[0].int, 0);
    if (is(kind, "ToInt")) {
        if (a[0].dec.scale > 0) return fail(s, "the number is not whole");
        return mkInt(std.math.cast(i64, a[0].dec.units) orelse return fail(s, "the result does not fit in its type"));
    }
    if (is(kind, "Amount")) return .{ .dec = a[0].money.amount };
    if (is(kind, "Currency")) return txt(a[0].money.currency);
    if (is(kind, "Field")) return a[0].tuple[@intCast(s.data.int)];
    if (is(kind, "Size")) return mkInt(@intCast(a[0].list.len));
    if (is(kind, "Map")) return .{ .dict = .{ .keys = &.{}, .values = &.{} } };
    if (is(kind, "Put")) {
        const d = a[0].dict;
        const p = place(d.keys, a[1]);
        if (p.found) {
            const vals = alloc(Value, d.values.len);
            @memcpy(vals, d.values);
            vals[p.at] = a[2];
            return .{ .dict = .{ .keys = d.keys, .values = vals } };
        }
        const keys = longer(d.keys);
        const vals = longer(d.values);
        std.mem.copyBackwards(Value, keys[p.at + 1 ..], d.keys[p.at..]);
        std.mem.copyBackwards(Value, vals[p.at + 1 ..], d.values[p.at..]);
        keys[p.at] = a[1];
        vals[p.at] = a[2];
        return .{ .dict = .{ .keys = keys, .values = vals } };
    }
    if (is(kind, "Lookup")) {
        const p = place(a[0].dict.keys, a[1]);
        return if (p.found) mkSome(a[0].dict.values[p.at]) else .none;
    }
    if (is(kind, "Keys")) return .{ .list = a[0].dict.keys };
    if (is(kind, "Sort")) {
        const items = alloc(Value, a[0].list.len);
        @memcpy(items, a[0].list);
        for (items) |item| try different(s, items[0], item);
        std.sort.block(Value, items, {}, lessFirst);
        return .{ .list = items };
    }
    if (is(kind, "Get")) {
        if (a[1].int < 0 or a[1].int >= a[0].list.len) return .none;
        return mkSome(a[0].list[@intCast(a[1].int)]);
    }
    if (is(kind, "Append")) {
        const items = longer(a[0].list);
        items[items.len - 1] = a[1];
        return .{ .list = items };
    }
    if (is(kind, "Split")) {
        const word = a[0].text;
        const by = a[1].text;
        if (by.len == 0) return .{ .list = chars(word) };
        var parts: std.ArrayList(Value) = .empty;
        var it = std.mem.splitSequence(u8, word, by);
        while (it.next()) |piece| parts.append(gpa, txt(piece)) catch @panic("out of memory");
        return .{ .list = parts.items };
    }
    if (is(kind, "Join")) {
        var b: Buf = .{};
        for (a[0].list, 0..) |item, i| {
            if (i > 0) b.put(a[1].text);
            b.put(item.text);
        }
        return txt(b.items.items);
    }
    if (is(kind, "Show")) return txt(shown(a[0]));
    if (is(kind, "Parse")) return if (parse(s.data.text, a[0].text)) |v| mkSome(v) else .none;
    if (is(kind, "Length")) return mkInt(@intCast(chars(a[0].text).len));
    if (is(kind, "Contains")) return mkBool(std.mem.indexOf(u8, a[0].text, a[1].text) != null);
    if (is(kind, "Slice")) {
        const all = chars(a[0].text);
        const size: i64 = @intCast(all.len);
        const start = std.math.clamp(a[1].int, 0, size);
        const end = std.math.clamp(a[2].int, start, size);
        var b: Buf = .{};
        for (all[@intCast(start)..@intCast(end)]) |ch| b.put(ch.text);
        return txt(b.items.items);
    }
    if (is(kind, "DateOf")) return mkDate(@divFloor(a[0].datetime.millis + a[0].datetime.offset * 60000, dayMs));
    if (is(kind, "Weekday")) return mkInt(@mod(a[0].date + 3, 7) + 1);
    if (is(kind, "Year")) return mkInt(fromDays(a[0].date).year);
    if (is(kind, "Month")) return mkInt(fromDays(a[0].date).month);
    if (is(kind, "Day")) return mkInt(fromDays(a[0].date).day);
    if (is(kind, "Round")) {
        const r = s.data.round;
        if (a[0] == .money) return mkMoney(decRound(a[0].money.amount, r.places, r.mode), a[0].money.currency);
        return .{ .dec = decRound(a[0].dec, r.places, r.mode) };
    }
    if (is(kind, "Equal")) return mkBool(equal(a[0], a[1]));
    try different(s, a[0], a[1]);
    if (is(kind, "Less")) return mkBool(less(a[0], a[1]));
    if (is(kind, "Div") and ((a[1] == .int and a[1].int == 0) or (a[1] == .dec and a[1].dec.units == 0))) {
        return fail(s, "division by zero");
    }
    const result = if (is(kind, "Div"))
        divValue(a[0], a[1], s.data)
    else if (is(kind, "Mul"))
        mul(a[0], a[1])
    else if (is(kind, "AddMonths"))
        (if (plusMonths(a[0].date, a[1].int)) |days| mkDate(days) else null)
    else
        add(a[0], a[1], is(kind, "Sub"));
    return result orelse fail(s, "the result does not fit in its type");
}

fn writeAll(fd: c_int, s: []const u8) void {
    var rest = s;
    while (rest.len > 0) {
        const n = c.write(fd, rest.ptr, rest.len);
        if (n <= 0) return;
        rest = rest[@intCast(n)..];
    }
}

// Read the arguments by the types of the parameters, run, give the text.
fn run(params: []const Value, program: Code, args: []const Value) Fault![]const u8 {
    const values = alloc(Value, params.len);
    for (params, values, 0..) |p, *v, i| v.* = try readArg(p, args[i]);
    var v = try program(null);
    if (v == .func) v = try call(v, values);
    return shown(v);
}

fn begin(params: []const Value, program: Code, init: std.process.Init.Minimal) void {
    const all = init.args.toSlice(gpa) catch @panic("out of memory");
    const args = alloc(Value, all.len - 1);
    for (all[1..], args) |arg, *v| v.* = txt(arg);
    const out = run(params, program, args) catch {
        writeAll(2, join(&.{ faultText, "\n" }));
        c.exit(1);
    };
    writeAll(1, join(&.{ out, "\n" }));
}

var output: Buf = .{};

// The test kit: one line for each case, a result or an error, with a
// back slash and a new line written as two characters.
fn check(params: []const Value, program: Code, args: []const Value) void {
    const line = run(params, program, args) catch join(&.{ "error: ", faultText });
    for (line) |ch| {
        output.put(switch (ch) {
            '\\' => "\\\\",
            '\n' => "\\n",
            else => &.{ch},
        });
    }
    output.put("\n");
}

fn flush() void {
    writeAll(1, output.items.items);
}

const Route = struct {
    method: []const u8,
    path: []const u8,
    keys: []const Value,
    body: bool,
    handler: Code,
    params: []const Value,
};

var routes: std.ArrayList(Route) = .empty;

fn route(method: Value, path: Value, keys: []const Value, body: bool, handler: Code, params: []const Value) void {
    const r: Route = .{
        .method = method.text,
        .path = path.text,
        .keys = copyValues(keys),
        .body = body,
        .handler = handler,
        .params = copyValues(params),
    };
    routes.append(gpa, r) catch @panic("out of memory");
}

fn split(t: []const u8, by: u8) []const []const u8 {
    var out: std.ArrayList([]const u8) = .empty;
    var it = std.mem.splitScalar(u8, t, by);
    while (it.next()) |piece| out.append(gpa, piece) catch @panic("out of memory");
    return out.items;
}

const Pair = struct { key: []const u8, value: []const u8 };
const Answer = struct { status: u16, text: []const u8 };

// Answer one web request: the status and the text.
fn respond(method: []const u8, path: []const u8, query: []const Pair, body: []const u8) Answer {
    for (routes.items) |r| {
        const parts = split(r.path, '/');
        const got = split(path, '/');
        var fits = parts.len == got.len;
        var i: usize = 0;
        while (fits and i < parts.len) : (i += 1) {
            fits = (eql(u8, parts[i], "{}") and got[i].len > 0) or eql(u8, parts[i], got[i]);
        }
        if (!eql(u8, r.method, method) or !fits) continue;
        var args: std.ArrayList(Value) = .empty;
        for (parts, got) |want, have| {
            if (eql(u8, want, "{}")) args.append(gpa, txt(have)) catch @panic("out of memory");
        }
        for (r.keys) |key| {
            const value = for (query) |q| {
                if (eql(u8, q.key, key.text)) break q.value;
            } else return .{ .status = 400, .text = join(&.{ "the query value \"", key.text, "\" is missing" }) };
            args.append(gpa, txt(value)) catch @panic("out of memory");
        }
        if (r.body) args.append(gpa, txt(body)) catch @panic("out of memory");
        // A value that cannot be read is a 400; a program error is a 500.
        for (args.items, r.params) |*arg, p| {
            arg.* = readArg(p, arg.*) catch return .{ .status = 400, .text = faultText };
        }
        const handler = r.handler(null) catch return .{ .status = 500, .text = faultText };
        const v = call(handler, args.items) catch return .{ .status = 500, .text = faultText };
        // Nothing is a 404; an error value is a 400.
        return switch (v) {
            .none => .{ .status = 404, .text = "not found" },
            .err => |x| .{ .status = 400, .text = shown(x.*) },
            .some, .ok => |x| .{ .status = 200, .text = shown(x.*) },
            else => .{ .status = 200, .text = shown(v) },
        };
    }
    return .{ .status = 404, .text = join(&.{ "no route for ", method, " ", path }) };
}

fn unescape(t: []const u8, plus_is_space: bool) []const u8 {
    var b: Buf = .{};
    var i: usize = 0;
    while (i < t.len) : (i += 1) {
        var ch = t[i];
        if (ch == '%' and i + 2 < t.len and std.ascii.isHex(t[i + 1]) and std.ascii.isHex(t[i + 2])) {
            ch = std.fmt.parseInt(u8, t[i + 1 .. i + 3], 16) catch unreachable;
            i += 2;
        } else if (plus_is_space and ch == '+') {
            ch = ' ';
        }
        b.put(&.{ch});
    }
    return b.items.items;
}

const socket = @extern(*const fn (c_int, c_int, c_int) callconv(.c) c_int, .{ .name = "socket" });
const closeFd = @extern(*const fn (c_int) callconv(.c) c_int, .{ .name = "close" });

// A small HTTP/1.1 server for this machine only.
fn serve(port: [*:0]const u8) void {
    const server = socket(c.AF.INET, c.SOCK.STREAM, 0);
    var yes: c_int = 1;
    _ = c.setsockopt(server, c.SOL.SOCKET, c.SO.REUSEADDR, &yes, @sizeOf(c_int));
    const number = std.fmt.parseInt(u16, std.mem.span(port), 10) catch 0;
    var address: c.sockaddr.in = .{ .port = std.mem.nativeToBig(u16, number), .addr = std.mem.nativeToBig(u32, 0x7f000001) };
    var size: c.socklen_t = @sizeOf(c.sockaddr.in);
    if (c.bind(server, @ptrCast(&address), size) != 0 or c.listen(server, 16) != 0) {
        writeAll(2, "listen: the port is not free\n");
        c.exit(1);
    }
    _ = c.getsockname(server, @ptrCast(&address), &size);
    var line: [64]u8 = undefined;
    writeAll(1, std.fmt.bufPrint(&line, "listening on http://127.0.0.1:{d}\n", .{std.mem.bigToNative(u16, address.port)}) catch unreachable);
    while (true) {
        const client = c.accept(server, null, null);
        if (client < 0) continue;
        defer _ = closeFd(client);
        var request: Buf = .{};
        var buffer: [4096]u8 = undefined;
        var found = std.mem.indexOf(u8, request.items.items, "\r\n\r\n");
        while (found == null) {
            const got = c.recv(client, &buffer, buffer.len, 0);
            if (got <= 0) break;
            request.put(buffer[0..@intCast(got)]);
            found = std.mem.indexOf(u8, request.items.items, "\r\n\r\n");
        }
        const head = found orelse continue;
        var length: usize = 0;
        const all = request.items.items;
        const header = std.mem.indexOf(u8, all, "\r\nContent-Length:") orelse std.mem.indexOf(u8, all, "\r\ncontent-length:");
        if (header) |at| {
            if (at < head) {
                const rest = std.mem.trimStart(u8, all[at + 17 ..], " ");
                const digits = rest[0 .. std.mem.indexOfNone(u8, rest, "0123456789") orelse rest.len];
                length = std.fmt.parseInt(usize, digits, 10) catch 0;
            }
        }
        while (request.items.items.len < head + 4 + length) {
            const got = c.recv(client, &buffer, buffer.len, 0);
            if (got <= 0) break;
            request.put(buffer[0..@intCast(got)]);
        }
        const text = request.items.items;
        const words = split(text[0..std.mem.indexOf(u8, text, "\r\n").?], ' ');
        const target = if (words.len > 1) words[1] else "/";
        const mark = std.mem.indexOfScalar(u8, target, '?');
        var query: std.ArrayList(Pair) = .empty;
        if (mark) |m| {
            for (split(target[m + 1 ..], '&')) |pair| {
                const equals = std.mem.indexOfScalar(u8, pair, '=');
                const key = unescape(pair[0 .. equals orelse pair.len], true);
                const known = for (query.items) |q| {
                    if (eql(u8, q.key, key)) break true;
                } else false;
                if (known) continue;
                const value = if (equals) |e| unescape(pair[e + 1 ..], true) else "";
                query.append(gpa, .{ .key = key, .value = value }) catch @panic("out of memory");
            }
        }
        const body = text[@min(head + 4, text.len)..@min(head + 4 + length, text.len)];
        const answer = respond(words[0], unescape(target[0 .. mark orelse target.len], false), query.items, body);
        var top: [200]u8 = undefined;
        const first = std.fmt.bufPrint(&top, "HTTP/1.1 {d} Devon\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {d}\r\nConnection: close\r\n\r\n", .{ answer.status, answer.text.len }) catch unreachable;
        _ = c.send(client, first.ptr, first.len, 0);
        _ = c.send(client, answer.text.ptr, answer.text.len, 0);
    }
}
