// The Devon runtime for C. Devon puts the code of a program below it.
// It has the same rules as devon-core and the C++ runtime. A fault jumps
// back with longjmp. Memory is never given back: a program runs once.
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <setjmp.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

// The headers of bound functions: {imports}

typedef int64_t i64;
typedef __int128 i128;
typedef unsigned __int128 u128;

static const i64 day = 86400000;

static void *grab(size_t size) {
  void *out = malloc(size ? size : 1);
  if (!out) fputs("out of memory\n", stderr), exit(2);
  return out;
}

// Text is bytes with a zero after them, as C functions want.
typedef struct {
  const char *s;
  size_t n;
} Text;

static Text sized(const char *s, size_t n) {
  char *out = grab(n + 1);
  memcpy(out, s, n);
  out[n] = 0;
  return (Text){out, n};
}

static Text cstr(const char *s) { return (Text){s, strlen(s)}; }

// Text that grows.
typedef struct {
  char *s;
  size_t n, cap;
} Buf;

static void put(Buf *b, const char *s, size_t n) {
  if (b->n + n + 1 > b->cap) {
    b->cap = (b->n + n + 1) * 2;
    b->s = realloc(b->s, b->cap);
    if (!b->s) fputs("out of memory\n", stderr), exit(2);
  }
  memcpy(b->s + b->n, s, n);
  b->n += n;
  b->s[b->n] = 0;
}

static void say(Buf *b, const char *s) { put(b, s, strlen(s)); }
static Text built(Buf *b) { return b->s ? (Text){b->s, b->n} : cstr(""); }

// The C texts until NULL, one after the other.
static const char *join(const char *first, ...) {
  Buf b = {0};
  va_list rest;
  va_start(rest, first);
  for (const char *s = first; s; s = va_arg(rest, const char *)) say(&b, s);
  va_end(rest);
  return built(&b).s;
}

// A fault of the program: its text is the error.
static jmp_buf *catcher;
static const char *faultText;

_Noreturn static void fault(const char *text) {
  faultText = text;
  longjmp(*catcher, 1);
}

// Division and rest that round down, as in Python.
static i64 floorDiv(i64 a, i64 b) {
  i64 q = a / b;
  if (a % b != 0 && ((a < 0) != (b < 0))) q--;
  return q;
}

static i64 floorMod(i64 a, i64 b) { return a - floorDiv(a, b) * b; }

// a + b, or a - b; false if it does not fit.
static bool plus(i64 a, i64 b, bool sub, i64 *out) {
  return !(sub ? __builtin_sub_overflow(a, b, out) : __builtin_add_overflow(a, b, out));
}

// 10^power, if it fits in 128 bits.
static bool ten(int power, i128 *out) {
  *out = 1;
  for (int i = 0; i < power; i++) {
    if (__builtin_mul_overflow(*out, (i128)10, out)) return false;
  }
  return true;
}

static void show128(i128 number, Buf *b) {
  u128 rest = number < 0 ? (u128)0 - (u128)number : (u128)number;
  char digits[48];
  int at = 48;
  do digits[--at] = (char)('0' + (int)(rest % 10)), rest /= 10;
  while (rest);
  put(b, digits + at, (size_t)(48 - at));
}

// n / d as a whole number, rounded with mode; false if it does not fit.
static bool divide(i128 n, i128 d, const char *mode, i128 *out) {
  if (n == (i128)((u128)1 << 127) && d == -1) return false;
  i128 whole = n / d, rest = n % d;
  u128 r = rest < 0 ? (u128)0 - (u128)rest : (u128)rest;
  u128 abs = d < 0 ? (u128)0 - (u128)d : (u128)d;
  u128 other = abs - r;
  int half = r < other ? -1 : r > other ? 1 : 0;
  bool up = true;
  if (!strcmp(mode, "down") || half < 0) up = false;
  else if (!strcmp(mode, "half_even") && half == 0) up = (whole & 1) != 0;
  if (up) whole += (n < 0) == (d < 0) ? 1 : -1;
  *out = whole;
  return true;
}

// The number units / 10^scale, with no zeros at the end of the fraction.
typedef struct {
  i128 units;
  int scale;
} Dec;

static Dec normal(i128 units, int scale) {
  while (scale > 0 && units % 10 == 0) units /= 10, scale--;
  return (Dec){units, scale};
}

static bool made(i128 units, int scale, Dec *out) {
  *out = normal(units, scale);
  return out->scale <= 38;
}

static bool raised(Dec d, int to, i128 *out) {
  i128 power;
  if (to < d.scale || to - d.scale > 38 || !ten(to - d.scale, &power)) return false;
  return !__builtin_mul_overflow(d.units, power, out);
}

static int most(int a, int b) { return a > b ? a : b; }

static bool decAdd(Dec a, Dec b, bool sub, Dec *out) {
  int to = most(a.scale, b.scale);
  i128 x, y, sum;
  if (!raised(a, to, &x) || !raised(b, to, &y)) return false;
  if (sub ? __builtin_sub_overflow(x, y, &sum) : __builtin_add_overflow(x, y, &sum)) return false;
  return made(sum, to, out);
}

static bool decMul(Dec a, Dec b, Dec *out) {
  i128 units;
  if (__builtin_mul_overflow(a.units, b.units, &units)) return false;
  return made(units, a.scale + b.scale, out);
}

static int decCmp(Dec a, Dec b) {
  int to = most(a.scale, b.scale);
  i128 x, y;
  bool fx = raised(a, to, &x), fy = raised(b, to, &y);
  // A number that does not fit is further from zero than the other.
  if (!fx) x = a.units, y = 0;
  else if (!fy) x = 0, y = b.units;
  return x < y ? -1 : x > y ? 1 : 0;
}

static Dec decRound(Dec d, int places, const char *mode) {
  i128 power, whole;
  if (d.scale <= places) return d;
  ten(d.scale - places, &power);
  divide(d.units, power, mode, &whole);
  return normal(whole, places);
}

// Both sides are made whole numbers first; false if one does not fit.
static bool decDiv(Dec a, Dec b, int places, const char *mode, Dec *out) {
  int shift = places + b.scale - a.scale;
  i128 n, m, up, down, whole;
  if (shift > 38 || shift < -38) return false;
  ten(most(shift, 0), &up);
  ten(most(-shift, 0), &down);
  if (__builtin_mul_overflow(a.units, up, &n) || __builtin_mul_overflow(b.units, down, &m)) return false;
  return divide(n, m, mode, &whole) && made(whole, places, out);
}

static void showDec(Dec d, Buf *b) {
  Buf digits = {0}, all = {0};
  show128(d.units, &digits);
  for (size_t i = digits.n; i < (size_t)d.scale + 1; i++) say(&all, "0");
  put(&all, digits.s, digits.n);
  if (d.units < 0) say(b, "-");
  put(b, all.s, all.n - (size_t)d.scale);
  if (d.scale > 0) say(b, "."), put(b, all.s + all.n - d.scale, (size_t)d.scale);
}

static i64 num(const char *text) { return strtoll(text, NULL, 10); }

static bool onlyDigits(const char *s, size_t n, bool many) {
  if (many && n == 0) return false;
  for (size_t i = 0; i < n; i++) {
    if (s[i] < '0' || s[i] > '9') return false;
  }
  return true;
}

static bool parseDec(Text t, Dec *out) {
  bool minus = t.n > 0 && t.s[0] == '-';
  const char *s = t.s + minus, *point = memchr(s, '.', t.n - minus);
  size_t whole = point ? (size_t)(point - s) : t.n - minus;
  size_t fraction = point ? t.n - minus - whole - 1 : 0;
  if (!onlyDigits(s, whole, true) || !onlyDigits(s + whole + 1, fraction, false) ||
      (point && fraction == 0) || fraction > 255) {
    return false;
  }
  u128 units = 0, limit = (u128)1 << 127;
  for (size_t i = 0; i < whole + fraction + (point != NULL); i++) {
    if (s[i] == '.') continue;
    unsigned digit = (unsigned)(s[i] - '0');
    if (units > (limit - digit) / 10) return false;
    units = units * 10 + digit;
  }
  if (units >= limit) return false;
  return made(minus ? -(i128)units : (i128)units, (int)fraction, out);
}

static i64 toDays(i64 year, i64 month, i64 d) {
  if (month <= 2) year--;
  i64 era = floorDiv(year, 400), inEra = floorMod(year, 400);
  i64 shifted = month > 2 ? month - 3 : month + 9;
  i64 inYear = (153 * shifted + 2) / 5 + d - 1;
  return era * 146097 + inEra * 365 + inEra / 4 - inEra / 100 + inYear - 719468;
}

static void fromDays(i64 days, i64 *year, i64 *month, i64 *d) {
  days += 719468;
  i64 era = floorDiv(days, 146097), inEra = floorMod(days, 146097);
  *year = (inEra - inEra / 1460 + inEra / 36524 - inEra / 146096) / 365;
  i64 inYear = inEra - (365 * *year + *year / 4 - *year / 100);
  i64 part = (5 * inYear + 2) / 153;
  *month = part < 10 ? part + 3 : part - 9;
  if (*month <= 2) ++*year;
  *year += era * 400;
  *d = inYear - (153 * part + 2) / 5 + 1;
}

static bool goodDate(i64 days) { return toDays(1, 1, 1) <= days && days <= toDays(9999, 12, 31); }

// A day the month does not have becomes its last day.
static bool plusMonths(i64 date, i64 months, i64 *out) {
  i64 year, month, d, all;
  fromDays(date, &year, &month, &d);
  if (!plus(year * 12 + month - 1, months, false, &all)) return false;
  i64 y = floorDiv(all, 12), m = floorMod(all, 12) + 1;
  if (y < 1 || y > 9999) return false;
  i64 next = m == 12 ? toDays(y + 1, 1, 1) : toDays(y, m + 1, 1), last = next - toDays(y, m, 1);
  *out = toDays(y, m, d < last ? d : last);
  return goodDate(*out);
}

static void pad(Buf *b, i64 number, int width) {
  char text[32];
  snprintf(text, sizeof text, "%0*lld", width, (long long)number);
  say(b, text);
}

static void showDate(i64 days, Buf *b) {
  i64 year, month, d;
  fromDays(days, &year, &month, &d);
  pad(b, year, 4), say(b, "-"), pad(b, month, 2), say(b, "-"), pad(b, d, 2);
}

static bool moment(i64 millis, i64 offset) {
  i64 local;
  if (!plus(millis, offset * 60000, false, &local) || offset <= -24 * 60 || offset >= 24 * 60) return false;
  return goodDate(floorDiv(local, day));
}

static void showDateTime(i64 millis, i64 offset, Buf *b) {
  i64 local = millis + offset * 60000;
  i64 inDay = floorMod(local, day), seconds = inDay / 1000, rest = inDay % 1000;
  showDate(floorDiv(local, day), b);
  say(b, "T"), pad(b, seconds / 3600, 2), say(b, ":"), pad(b, seconds / 60 % 60, 2);
  say(b, ":"), pad(b, seconds % 60, 2);
  if (rest != 0) say(b, "."), pad(b, rest, 3);
  say(b, offset < 0 ? "-" : "+");
  if (offset < 0) offset = -offset;
  pad(b, offset / 60, 2), say(b, ":"), pad(b, offset % 60, 2);
}

// A whole number written with exactly these characters.
static bool digits(Text t, size_t start, size_t end, i64 *out) {
  if (end > t.n || !onlyDigits(t.s + start, end - start, true)) return false;
  *out = 0;
  for (size_t i = start; i < end; i++) *out = *out * 10 + (t.s[i] - '0');
  return true;
}

static bool parseDate(Text t, i64 *out) {
  i64 year, month, d, y, m, dd;
  if (!digits(t, 0, 4, &year) || !digits(t, 5, 7, &month) || !digits(t, 8, 10, &d) || t.n != 10 ||
      t.s[4] != '-' || t.s[7] != '-') {
    return false;
  }
  *out = toDays(year, month, d);
  fromDays(*out, &y, &m, &dd);
  return y == year && m == month && dd == d && goodDate(*out);
}

static bool parseDateTime(Text t, i64 *millis, i64 *offset) {
  i64 date, hour, minute, second, part = 0;
  if (t.n < 20 || !parseDate((Text){t.s, 10}, &date) || !digits(t, 11, 13, &hour) ||
      !digits(t, 14, 16, &minute) || !digits(t, 17, 19, &second)) {
    return false;
  }
  bool marks = t.s[10] == 'T' && t.s[13] == ':' && t.s[16] == ':';
  Text zone = {t.s + 19, t.n - 19};
  if (t.s[19] == '.') {
    if (!digits(t, 20, 23, &part)) return false;
    zone = (Text){t.s + 23, t.n - 23};
  }
  *offset = 0;
  if (zone.n == 0) return false;
  if (!(zone.n == 1 && zone.s[0] == 'Z')) {
    i64 hours, minutes;
    bool good = zone.n == 6 && zone.s[3] == ':' && (zone.s[0] == '+' || zone.s[0] == '-');
    if (!digits(zone, 1, 3, &hours) || !digits(zone, 4, 6, &minutes) || !good || minutes >= 60) return false;
    *offset = (hours * 60 + minutes) * (zone.s[0] == '-' ? -1 : 1);
  }
  if (!marks || hour >= 24 || minute >= 60 || second >= 60) return false;
  i64 local = date * day + ((hour * 60 + minute) * 60 + second) * 1000 + part;
  *millis = local - *offset * 60000;
  return moment(*millis, *offset);
}

static bool parseDuration(Text t, i64 *out) {
  Dec seconds;
  i128 millis;
  if (t.n == 0 || t.s[t.n - 1] != 's' || !parseDec(sized(t.s, t.n - 1), &seconds)) return false;
  if (!raised(seconds, 3, &millis) || millis > INT64_MAX || millis < INT64_MIN) return false;
  *out = (i64)millis;
  return true;
}

typedef struct Value Value;
typedef struct Frame Frame;
typedef struct Site Site;
typedef struct Fn Fn;
typedef Value (*Code)(Frame *);

typedef struct {
  Value *at;
  size_t n;
} Values;

enum Tag { NIL, INT, BOOL, TEXT, DEC, MONEY, DATE, DATETIME, DURATION, NONE, SOME, OK, ERR,
           LIST, TUPLE, CASE, DICT, FN, ROUND, AT };

struct Value {
  enum Tag tag;
  union {
    i64 n;  // Int, Date in days, Duration in milliseconds
    bool b;
    Text text;
    Dec dec;
    struct {
      Dec amount;
      Text currency;
    } money;
    struct {
      i64 millis, offset;
    } moment;
    Value *inner;  // Some, Ok and Err
    Values items;  // List, Tuple, and Case: its place, then its value
    // Pairs of a key and a value, with the keys in order.
    struct {
      Values keys, values;
    } dict;
    Fn *fn;
    // The data of Round and Div.
    struct {
      int places;
      const char *mode;
    } round;
    // The data of Param.
    struct {
      int depth, index;
    } at;
  };
};

static const Value nil;

static Values values(const Value *all, size_t n) {
  Value *at = grab(n * sizeof(Value));
  if (n) memcpy(at, all, n * sizeof(Value));
  return (Values){at, n};
}

// A copy with room for one more value at the end.
static Values longer(Values v) {
  Value *at = grab((v.n + 1) * sizeof(Value));
  if (v.n) memcpy(at, v.at, v.n * sizeof(Value));
  return (Values){at, v.n + 1};
}

// The values written here, as one Values: VALUES(a, b, c).
#define VALUES(...) \
  values((Value[]){nil, __VA_ARGS__} + 1, sizeof((Value[]){nil, __VA_ARGS__}) / sizeof(Value) - 1)

static Value integer(i64 n) { return (Value){INT, .n = n}; }
static Value boolean(bool b) { return (Value){BOOL, .b = b}; }
static Value text(Text t) { return (Value){TEXT, .text = t}; }
static Value txt(const char *s) { return text(cstr(s)); }
static Value decimal(Dec d) { return (Value){DEC, .dec = d}; }
static Value date(i64 days) { return (Value){DATE, .n = days}; }
static Value datetime(i64 millis, i64 offset) { return (Value){DATETIME, .moment = {millis, offset}}; }
static Value duration(i64 millis) { return (Value){DURATION, .n = millis}; }
static Value money(Dec amount, Text currency) { return (Value){MONEY, .money = {amount, currency}}; }
static Value list(Values items) { return (Value){LIST, .items = items}; }
static Value rounding(int places, const char *mode) { return (Value){ROUND, .round = {places, mode}}; }
static Value at(int depth, int index) { return (Value){AT, .at = {depth, index}}; }
static Value dec(const char *units, int scale) {
  u128 out = 0;
  for (const char *c = units + (units[0] == '-'); *c; c++) out = out * 10 + (u128)(*c - '0');
  return decimal((Dec){(i128)(units[0] == '-' ? (u128)0 - out : out), scale});
}

static Value opt(enum Tag tag, Value inner) {
  Value out = {tag};
  if (tag != NONE) out.inner = values(&inner, 1).at;
  return out;
}

static Value h(const char *hex) {
  size_t n = strlen(hex) / 2;
  char *out = grab(n + 1);
  for (size_t i = 0; i < n; i++) {
    char pair[3] = {hex[2 * i], hex[2 * i + 1], 0};
    out[i] = (char)strtol(pair, NULL, 16);
  }
  out[n] = 0;
  return text((Text){out, n});
}

// The name of a type with the types inside it, like "Option<Int>".
static Value ty(const char *open, Values inner, const char *close) {
  Buf b = {0};
  say(&b, open);
  for (size_t i = 0; i < inner.n; i++) {
    if (i) say(&b, ", ");
    put(&b, inner.at[i].text.s, inner.at[i].text.n);
  }
  say(&b, close);
  return text(built(&b));
}

struct Site {
  const char *kind, *hash;
  Value data, kept;
  bool done;
};

static Site *T;
static size_t sites;

static void site(size_t i, const char *kind, const char *hash, Value data) {
  if (i >= sites) {
    sites = 2 * i + 16;
    T = realloc(T, sites * sizeof(Site));
    if (!T) fputs("out of memory\n", stderr), exit(2);
  }
  T[i] = (Site){kind, hash, data, nil, false};
}

_Noreturn static void fail(const Site *site, const char *message) {
  fault(join(site->kind, " ", site->hash, ": ", message, NULL));
}

// Results kept in a frame, one for each site.
typedef struct Kept {
  const Site *site;
  Value value;
  struct Kept *next;
} Kept;

// The arguments of one call, the frame of the function around it, and
// the function that made it, for Self.
struct Frame {
  Values args;
  Frame *outer;
  Kept *kept;
  Fn *me;
};

struct Fn {
  const Site *site;
  Code code;
  Frame *env;
};

static Frame *frame(Frame *env, int depth) {
  for (; depth > 0; depth--) env = env->outer;
  return env;
}

// How many calls can be inside each other, as in the interpreter.
static const int deep = 1000;
static int calls;

static Value call(Value function, Values args) {
  if (calls >= deep) fail(function.fn->site, "the calls go too deep");
  Frame *f = grab(sizeof(Frame));
  *f = (Frame){args, function.fn->env, NULL, function.fn};
  calls++;
  Value out = function.fn->code(f);
  calls--;
  return out;
}

static bool truth(Value value) { return value.b; }

static Value param(const Site *site, Frame *env) {
  return frame(env, site->data.at.depth)->args.at[site->data.at.index];
}

static Value function(const Site *site, Code code, Frame *env) {
  Fn *fn = grab(sizeof(Fn));
  *fn = (Fn){site, code, env};
  return (Value){FN, .fn = fn};
}

// Self: the function value that made the frame at this depth.
static Value me(const Site *site, Frame *env) { return (Value){FN, .fn = frame(env, site->data.at.depth)->me}; }

// Match: only the branch of the case that happened runs.
static Value pick(Value value, Code first, Code second, Frame *e) {
  if (value.tag == NONE) return second(e);
  return call(value.tag == ERR ? second(e) : first(e), VALUES(*value.inner));
}

// Switch: only the function of the case runs.
static Value choose(Value value, Code *branches, Frame *e) {
  return call(branches[value.items.at[0].n](e), VALUES(value.items.at[1]));
}

// Loop: the body gets the value so far and the step, from 0.
static Value repeat(Values in) {
  Value value = in.at[1];
  for (i64 step = 0; step < in.at[0].n; step++) value = call(in.at[2], VALUES(value, integer(step)));
  return value;
}

// Fold: the body gets the value so far and each item.
static Value fold(Values in) {
  Value value = in.at[1];
  for (size_t i = 0; i < in.at[0].items.n; i++) value = call(in.at[2], VALUES(value, in.at[0].items.at[i]));
  return value;
}

// The place of a result kept for each frame at this depth.
static Value *slot(Frame *env, int depth, const Site *site) {
  Frame *f = frame(env, depth);
  for (Kept *k = f->kept; k; k = k->next) {
    if (k->site == site) return &k->value;
  }
  Kept *k = grab(sizeof(Kept));
  *k = (Kept){site, nil, f->kept};
  f->kept = k;
  return &k->value;
}

static Value unbound(const Site *site) { fail(site, "an external node needs a binding to run"); }

// Whether this frame is a call of the function of this site.
static bool called(Frame *e, const Site *site) { return e && e->me->site == site; }

static bool starts(Text t, const char *prefix) {
  size_t n = strlen(prefix);
  return t.n >= n && !memcmp(t.s, prefix, n);
}

static bool ends(Text t, const char *suffix) {
  size_t n = strlen(suffix);
  return t.n >= n && !memcmp(t.s + t.n - n, suffix, n);
}

// The result of a bound C function. errno set by it is an Err for
// Result<T, Text>, else a fault.
static Value bound(const Site *site, Value result, int error, Value got) {
  bool err = starts(result.text, "Result<") && ends(result.text, ", Text>");
  if (error && err) return opt(ERR, txt(strerror(error)));
  if (error) fail(site, join("the bound function failed: ", strerror(error), NULL));
  return err ? opt(OK, got) : got;
}

// Code to take an argument of a bound function and to give its result.
#define DEVON_CALL(f, ...) f(__VA_ARGS__)
static long long asInt(Value v) { return v.n; }
static bool asBool(Value v) { return v.b; }
static const char *asText(Value v) { return v.text.s; }
static Value toBool(bool b) { return boolean(b); }
static Value toText(const char *s) { return text(sized(s ? s : "", s ? strlen(s) : 0)); }
static Value fromSize(unsigned long long n) {
  if (n > INT64_MAX) fault(join("the bound function gave a number too big for Int", NULL));
  return integer((i64)n);
}
#define toInt(x) _Generic((x), unsigned long: fromSize, unsigned long long: fromSize, default: integer)(x)

static void show(Value value, Buf *b);

// A value inside another one: text is quoted, so it can be read back.
static void inner(Value value, Buf *b) {
  if (value.tag != TEXT) {
    show(value, b);
    return;
  }
  say(b, "\"");
  for (size_t i = 0; i < value.text.n; i++) {
    char c = value.text.s[i];
    if (c == '"' || c == '\\') say(b, "\\");
    put(b, &c, 1);
  }
  say(b, "\"");
}

static void inners(Values items, Buf *b) {
  for (size_t i = 0; i < items.n; i++) {
    if (i) say(b, ", ");
    inner(items.at[i], b);
  }
}

// The text form of a value, the same as in the interpreter.
static void show(Value value, Buf *b) {
  static const char *tags[] = {[SOME] = "Some(", [OK] = "Ok(", [ERR] = "Err("};
  char number[32];
  switch (value.tag) {
    case INT:
      snprintf(number, sizeof number, "%lld", (long long)value.n);
      say(b, number);
      break;
    case BOOL: say(b, value.b ? "true" : "false"); break;
    case TEXT: put(b, value.text.s, value.text.n); break;
    case DEC: showDec(value.dec, b); break;
    case MONEY:
      showDec(value.money.amount, b), say(b, " ");
      put(b, value.money.currency.s, value.money.currency.n);
      break;
    case DATE: showDate(value.n, b); break;
    case DATETIME: showDateTime(value.moment.millis, value.moment.offset, b); break;
    case DURATION: showDec(normal(value.n, 3), b), say(b, "s"); break;
    case LIST: say(b, "["), inners(value.items, b), say(b, "]"); break;
    case TUPLE: say(b, "("), inners(value.items, b), say(b, ")"); break;
    case CASE: show(value.items.at[0], b), say(b, "("), inner(value.items.at[1], b), say(b, ")"); break;
    case DICT:
      say(b, "{");
      for (size_t i = 0; i < value.dict.keys.n; i++) {
        if (i) say(b, ", ");
        inner(value.dict.keys.at[i], b), say(b, ": "), inner(value.dict.values.at[i], b);
      }
      say(b, "}");
      break;
    case NONE: say(b, "None"); break;
    case SOME:
    case OK:
    case ERR: say(b, tags[value.tag]), inner(*value.inner, b), say(b, ")"); break;
    default: say(b, "fn "), say(b, value.fn->site->hash);
  }
}

static Text shown(Value value) {
  Buf b = {0};
  show(value, &b);
  return built(&b);
}

static bool same(Text a, Text b) { return a.n == b.n && !memcmp(a.s, b.s, a.n); }

static bool decEqual(Dec a, Dec b) { return a.scale == b.scale && a.units == b.units; }

static bool equal(Value a, Value b);

static bool allEqual(Values x, Values y) {
  if (x.n != y.n) return false;
  for (size_t i = 0; i < x.n; i++) {
    if (!equal(x.at[i], y.at[i])) return false;
  }
  return true;
}

static bool equal(Value a, Value b) {
  switch (a.tag) {
    case NONE:
    case SOME:
    case OK:
    case ERR: return a.tag == b.tag && (a.tag == NONE || equal(*a.inner, *b.inner));
    case MONEY:
      return same(a.money.currency, b.money.currency) && decEqual(a.money.amount, b.money.amount);
    case LIST:
    case TUPLE:
    case CASE: return allEqual(a.items, b.items);
    case DICT: return allEqual(a.dict.keys, b.dict.keys) && allEqual(a.dict.values, b.dict.values);
    case FN: return a.fn->site == b.fn->site && a.fn->env == b.fn->env;
    case DATETIME: return a.moment.millis == b.moment.millis;
    case DEC: return decEqual(a.dec, b.dec);
    case TEXT: return same(a.text, b.text);
    case BOOL: return a.b == b.b;
    default: return a.n == b.n;
  }
}

static bool less(Value a, Value b) {
  switch (a.tag) {
    case MONEY: return decCmp(a.money.amount, b.money.amount) < 0;
    case DEC: return decCmp(a.dec, b.dec) < 0;
    case DATETIME: return a.moment.millis < b.moment.millis;
    case TEXT: {
      int order = memcmp(a.text.s, b.text.s, a.text.n < b.text.n ? a.text.n : b.text.n);
      return order < 0 || (order == 0 && a.text.n < b.text.n);
    }
    default: return a.n < b.n;
  }
}

// The result, or false if it does not fit in its type. a + b, or a - b.
static bool add(Value a, Value b, bool sub, Value *out) {
  i64 n;
  Dec d;
  switch (a.tag) {
    case MONEY:
      if (!decAdd(a.money.amount, b.money.amount, sub, &d)) return false;
      return *out = money(d, a.money.currency), true;
    case DATE:
      if (b.tag == DATE) return *out = integer(a.n - b.n), true;
      if (!plus(a.n, b.n, sub, &n) || !goodDate(n)) return false;
      return *out = date(n), true;
    case DATETIME:
      if (b.tag == DATETIME) return *out = duration(a.moment.millis - b.moment.millis), true;
      if (!plus(a.moment.millis, b.n, sub, &n) || !moment(n, a.moment.offset)) return false;
      return *out = datetime(n, a.moment.offset), true;
    case DURATION:
      if (!plus(a.n, b.n, sub, &n)) return false;
      return *out = duration(n), true;
    case DEC:
      if (!decAdd(a.dec, b.dec, sub, &d)) return false;
      return *out = decimal(d), true;
    case TEXT: {
      Buf buf = {0};
      put(&buf, a.text.s, a.text.n), put(&buf, b.text.s, b.text.n);
      return *out = text(built(&buf)), true;
    }
    default:
      if (!plus(a.n, b.n, sub, &n)) return false;
      return *out = integer(n), true;
  }
}

static bool divValue(Value a, Value b, Value r, Value *out) {
  Dec d;
  i128 whole;
  if (a.tag == MONEY) {
    if (!decDiv(a.money.amount, b.dec, r.round.places, r.round.mode, &d)) return false;
    return *out = money(d, a.money.currency), true;
  }
  if (a.tag == DEC) {
    if (!decDiv(a.dec, b.dec, r.round.places, r.round.mode, &d)) return false;
    return *out = decimal(d), true;
  }
  if (!divide(a.n, b.n, r.round.mode, &whole) || whole > INT64_MAX || whole < INT64_MIN) return false;
  return *out = integer((i64)whole), true;
}

static bool mul(Value a, Value b, Value *out) {
  Dec d;
  i64 n;
  if (a.tag == MONEY) {
    if (!decMul(a.money.amount, b.dec, &d)) return false;
    return *out = money(d, a.money.currency), true;
  }
  if (a.tag == DEC) {
    if (!decMul(a.dec, b.dec, &d)) return false;
    return *out = decimal(d), true;
  }
  if (__builtin_mul_overflow(a.n, b.n, &n)) return false;
  return *out = integer(n), true;
}

// The first place whose key is not less than this key, and whether it is this key.
static size_t place(Values keys, Value key, bool *found) {
  size_t at = 0;
  while (at < keys.n && less(keys.at[at], key)) at++;
  *found = at < keys.n && !less(key, keys.at[at]);
  return at;
}

static bool has(Text s, size_t at, const char *word) {
  size_t n = strlen(word);
  return at + n <= s.n && !memcmp(s.s + at, word, n);
}

static Text part(Text s, size_t from, size_t to) { return sized(s.s + from, to - from); }

static bool inside(Text type, Text s, size_t at, Value *out, size_t *end);

static bool compound(Text type) { return memchr(type.s, '<', type.n) || memchr(type.s, '(', type.n); }

// A value of a type from its text form, or false.
static bool parse(Text type, Text value, Value *out) {
  Dec d;
  i64 n, offset;
  if (!strcmp(type.s, "Text")) return *out = text(value), true;
  if (!strcmp(type.s, "Bool")) {
    if (!same(value, cstr("true")) && !same(value, cstr("false"))) return false;
    return *out = boolean(value.n == 4), true;
  }
  if (!strcmp(type.s, "Int")) {
    bool sign = value.n > 0 && (value.s[0] == '-' || value.s[0] == '+');
    if (!onlyDigits(value.s + sign, value.n - sign, true)) return false;
    errno = 0;
    n = strtoll(value.s, NULL, 10);
    if (errno) return false;
    return *out = integer(n), true;
  }
  if (!strcmp(type.s, "Decimal")) return parseDec(value, &d) && (*out = decimal(d), true);
  if (!strcmp(type.s, "Money")) {
    const char *space = memchr(value.s, ' ', value.n);
    if (!space) return false;
    Text currency = part(value, (size_t)(space - value.s) + 1, value.n);
    bool code = currency.n == 3;
    for (size_t i = 0; i < currency.n; i++) code = code && currency.s[i] >= 'A' && currency.s[i] <= 'Z';
    if (!code || !parseDec(part(value, 0, (size_t)(space - value.s)), &d)) return false;
    return *out = money(d, currency), true;
  }
  if (!strcmp(type.s, "Date")) return parseDate(value, &n) && (*out = date(n), true);
  if (!strcmp(type.s, "DateTime")) return parseDateTime(value, &n, &offset) && (*out = datetime(n, offset), true);
  if (!strcmp(type.s, "Duration")) return parseDuration(value, &n) && (*out = duration(n), true);
  size_t end;
  return compound(type) && inside(type, value, 0, out, &end) && end == value.n;
}

// The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
static Values typeArgs(Text type) {
  size_t open = strcspn(type.s, "<(");
  Text in = {type.s + open + 1, type.n - open - 2};
  Value found[64];
  size_t n = 0, start = 0;
  int depth = 0;
  for (size_t i = 0; i <= in.n; i++) {
    char c = i < in.n ? in.s[i] : ',';
    if (c == '<' || c == '(') depth++;
    if (c == '>' || c == ')') depth--;
    if (c == ',' && depth == 0) {
      if (i > start && n < 64) found[n++] = text(part(in, start, i));
      start = i + 2;
    }
  }
  return values(found, n);
}

// `tag(value)`, as in Some(5).
static bool wrapped(enum Tag tag, const char *word, Text type, Text s, size_t at, Value *out, size_t *end) {
  Value got;
  if (!has(s, at, word) || !inside(type, s, at + strlen(word), &got, end) || !has(s, *end, ")")) return false;
  *out = opt(tag, got);
  return ++*end, true;
}

// Values between `open` and `close`, with ", " between them.
static bool itemsIn(Text s, size_t at, char open, char close, Values types, bool many, Values *out,
                    size_t *end) {
  if (at >= s.n || s.s[at] != open) return false;
  Value found[256], *all = found;
  size_t n = 0, room = 256;
  for (at++; !(at < s.n && s.s[at] == close);) {
    if (n > 0) {
      if (!has(s, at, ", ")) return false;
      at += 2;
    }
    size_t which = many ? 0 : n;
    if (which >= types.n) return false;
    if (n == room) {
      Value *more = grab(2 * room * sizeof(Value));
      memcpy(more, all, n * sizeof(Value));
      all = more, room *= 2;
    }
    if (!inside(types.at[which].text, s, at, &all[n], &at)) return false;
    n++;
  }
  *out = values(all, n);
  return *end = at + 1, true;
}

// `{key: value, ...}`, with each key once and in order.
static bool pairs(Text keyType, Text valueType, Text s, size_t at, Value *out, size_t *end) {
  if (at >= s.n || s.s[at] != '{') return false;
  Value d = {DICT};
  for (at++; !(at < s.n && s.s[at] == '}');) {
    Value key, value;
    if (d.dict.keys.n > 0) {
      if (!has(s, at, ", ")) return false;
      at += 2;
    }
    if (!inside(keyType, s, at, &key, &at) || !has(s, at, ": ")) return false;
    if (!inside(valueType, s, at + 2, &value, &at)) return false;
    if (d.dict.keys.n > 0 && !less(d.dict.keys.at[d.dict.keys.n - 1], key)) return false;
    Values keys = longer(d.dict.keys), vals = longer(d.dict.values);
    keys.at[keys.n - 1] = key, vals.at[vals.n - 1] = value;
    d.dict.keys = keys, d.dict.values = vals;
  }
  *out = d;
  return *end = at + 1, true;
}

// A value inside a compound text form and where it ends. Text is
// quoted. Other simple values end before ",", ")", "]", "}" or, but for
// DateTime, ":".
static bool inside(Text type, Text s, size_t at, Value *out, size_t *end) {
  if (!strcmp(type.s, "Text")) {
    if (at >= s.n || s.s[at] != '"') return false;
    Buf word = {0};
    for (at++; at < s.n; at++) {
      char c = s.s[at];
      if (c == '"') return *out = text(built(&word)), *end = at + 1, true;
      if (c == '\\') {
        if (++at == s.n || (s.s[at] != '"' && s.s[at] != '\\')) return false;
        c = s.s[at];
      }
      put(&word, &c, 1);
    }
    return false;
  }
  if (!compound(type)) {
    const char *stops = strcmp(type.s, "DateTime") ? ",)]}:" : ",)]}";
    size_t stop = at;
    while (stop < s.n && !(s.s[stop] && strchr(stops, s.s[stop]))) stop++;
    *end = stop;
    return parse(type, part(s, at, stop), out);
  }
  Values types = typeArgs(type), items;
  if (type.s[0] == '(') {
    if (!itemsIn(s, at, '(', ')', types, false, &items, end) || items.n != types.n) return false;
    return *out = (Value){TUPLE, .items = items}, true;
  }
  if (starts(type, "Option<")) {
    if (has(s, at, "None")) return *out = opt(NONE, nil), *end = at + 4, true;
    return wrapped(SOME, "Some(", types.at[0].text, s, at, out, end);
  }
  if (starts(type, "Result<")) {
    return wrapped(OK, "Ok(", types.at[0].text, s, at, out, end) ||
           wrapped(ERR, "Err(", types.at[1].text, s, at, out, end);
  }
  if (starts(type, "Map<")) return pairs(types.at[0].text, types.at[1].text, s, at, out, end);
  if (starts(type, "Enum<")) {
    // A case: its place, then its value in brackets: 1("a").
    size_t stop = at, index = 0;
    while (stop < s.n && s.s[stop] >= '0' && s.s[stop] <= '9' && stop - at < 9) index = index * 10 + (size_t)(s.s[stop++] - '0');
    bool good = stop > at && (stop - at == 1 || s.s[at] != '0') && index < types.n;
    if (!good || !wrapped(SOME, "(", types.at[index].text, s, stop, out, end)) return false;
    return *out = (Value){CASE, .items = VALUES(integer((i64)index), *out->inner)}, true;
  }
  if (!itemsIn(s, at, '[', ']', types, true, &items, end)) return false;
  return *out = list(items), true;
}

static Value readArg(Value type, Value value) {
  Value out;
  if (!parse(type.text, value.text, &out)) {
    fault(join("argument \"", value.text.s, "\" is not a value of type ", type.text.s, NULL));
  }
  return out;
}

// The Unicode code points of a text, each as its own text.
static Values chars(Text t) {
  Value *all = grab((t.n + 1) * sizeof(Value));
  size_t n = 0;
  for (size_t at = 0; at < t.n;) {
    size_t size = 1;
    while (at + size < t.n && (t.s[at + size] & 0xC0) == 0x80) size++;
    all[n++] = text(part(t, at, at + size));
    at += size;
  }
  return (Values){all, n};
}

// Where `word` is in `t` from `from`, or t.n.
static size_t find(Text t, Text word, size_t from) {
  for (size_t at = from; at + word.n <= t.n; at++) {
    if (!memcmp(t.s + at, word.s, word.n)) return at;
  }
  return t.n + 1;
}

static void different(const Site *site, Value a, Value b) {
  if (b.tag == MONEY && !same(a.money.currency, b.money.currency)) {
    fail(site, "the two amounts have different currencies");
  }
}

// A stable merge sort in Less order.
static void sortValues(Value *items, size_t n, Value *room) {
  if (n < 2) return;
  size_t half = n / 2, i = 0, j = half, k = 0;
  sortValues(items, half, room);
  sortValues(items + half, n - half, room);
  while (i < half || j < n) {
    bool right = j < n && (i == half || less(items[j], items[i]));
    room[k++] = right ? items[j++] : items[i++];
  }
  memcpy(items, room, n * sizeof(Value));
}

static Value strict(const Site *site, Values in) {
  const char *kind = site->kind;
  Value *a = in.at, r;
  bool found;
  if (!strcmp(kind, "Int") || !strcmp(kind, "Bool") || !strcmp(kind, "Text") || !strcmp(kind, "Decimal") || !strcmp(kind, "Date") ||
      !strcmp(kind, "DateTime") || !strcmp(kind, "Duration")) {
    return site->data;
  }
  if (!strcmp(kind, "None")) return opt(NONE, nil);
  if (!strcmp(kind, "Some")) return opt(SOME, a[0]);
  if (!strcmp(kind, "Ok")) return opt(OK, a[0]);
  if (!strcmp(kind, "Err")) return opt(ERR, a[0]);
  if (!strcmp(kind, "Money")) return money(a[0].dec, site->data.text);
  if (!strcmp(kind, "Not")) return boolean(!a[0].b);
  if (!strcmp(kind, "List")) return list(in);
  if (!strcmp(kind, "Tuple")) return (Value){TUPLE, .items = in};
  if (!strcmp(kind, "Case")) return (Value){CASE, .items = VALUES(site->data, a[0])};
  if (!strcmp(kind, "ToDecimal")) return decimal((Dec){a[0].n, 0});
  if (!strcmp(kind, "ToInt")) {
    if (a[0].dec.scale > 0) fail(site, "the number is not whole");
    if (a[0].dec.units > INT64_MAX || a[0].dec.units < INT64_MIN) fail(site, "the result does not fit in its type");
    return integer((i64)a[0].dec.units);
  }
  if (!strcmp(kind, "Amount")) return decimal(a[0].money.amount);
  if (!strcmp(kind, "Currency")) return text(a[0].money.currency);
  if (!strcmp(kind, "Field")) return a[0].items.at[site->data.n];
  if (!strcmp(kind, "Size")) return integer((i64)a[0].items.n);
  if (!strcmp(kind, "Map")) return (Value){DICT};
  if (!strcmp(kind, "Put")) {
    Values keys = a[0].dict.keys, vals = a[0].dict.values;
    size_t at = place(keys, a[1], &found);
    Value d = {DICT, .dict = {found ? values(keys.at, keys.n) : longer(keys), found ? values(vals.at, vals.n) : longer(vals)}};
    if (!found) {
      memmove(d.dict.keys.at + at + 1, keys.at + at, (keys.n - at) * sizeof(Value));
      memmove(d.dict.values.at + at + 1, vals.at + at, (vals.n - at) * sizeof(Value));
      d.dict.keys.at[at] = a[1];
    }
    d.dict.values.at[at] = a[2];
    return d;
  }
  if (!strcmp(kind, "Lookup")) {
    size_t at = place(a[0].dict.keys, a[1], &found);
    return found ? opt(SOME, a[0].dict.values.at[at]) : opt(NONE, nil);
  }
  if (!strcmp(kind, "Keys")) return list(a[0].dict.keys);
  if (!strcmp(kind, "Sort")) {
    Values items = values(a[0].items.at, a[0].items.n);
    for (size_t i = 0; i < items.n; i++) different(site, items.at[0], items.at[i]);
    sortValues(items.at, items.n, grab(items.n * sizeof(Value)));
    return list(items);
  }
  if (!strcmp(kind, "Get")) {
    if (a[1].n < 0 || a[1].n >= (i64)a[0].items.n) return opt(NONE, nil);
    return opt(SOME, a[0].items.at[a[1].n]);
  }
  if (!strcmp(kind, "Append")) {
    Values items = longer(a[0].items);
    items.at[items.n - 1] = a[1];
    return list(items);
  }
  if (!strcmp(kind, "Split")) {
    Text word = a[0].text, by = a[1].text;
    if (by.n == 0) return list(chars(word));
    Value *parts = grab((word.n + 1) * sizeof(Value));
    size_t n = 0, from = 0, at;
    while ((at = find(word, by, from)) <= word.n) parts[n++] = text(part(word, from, at)), from = at + by.n;
    parts[n++] = text(part(word, from, word.n));
    return list((Values){parts, n});
  }
  if (!strcmp(kind, "Join")) {
    Buf b = {0};
    for (size_t i = 0; i < a[0].items.n; i++) {
      if (i) put(&b, a[1].text.s, a[1].text.n);
      put(&b, a[0].items.at[i].text.s, a[0].items.at[i].text.n);
    }
    return text(built(&b));
  }
  if (!strcmp(kind, "Show")) return text(shown(a[0]));
  if (!strcmp(kind, "Parse")) return parse(site->data.text, a[0].text, &r) ? opt(SOME, r) : opt(NONE, nil);
  if (!strcmp(kind, "Length")) return integer((i64)chars(a[0].text).n);
  if (!strcmp(kind, "Contains")) return boolean(find(a[0].text, a[1].text, 0) <= a[0].text.n);
  if (!strcmp(kind, "Slice")) {
    Values all = chars(a[0].text);
    i64 size = (i64)all.n, start = a[1].n < 0 ? 0 : a[1].n > size ? size : a[1].n;
    i64 end = a[2].n < start ? start : a[2].n > size ? size : a[2].n;
    Buf b = {0};
    for (i64 i = start; i < end; i++) put(&b, all.at[i].text.s, all.at[i].text.n);
    return text(built(&b));
  }
  if (!strcmp(kind, "DateOf")) return date(floorDiv(a[0].moment.millis + a[0].moment.offset * 60000, day));
  if (!strcmp(kind, "Weekday")) return integer(floorMod(a[0].n + 3, 7) + 1);
  if (!strcmp(kind, "Year") || !strcmp(kind, "Month") || !strcmp(kind, "Day")) {
    i64 year, month, d;
    fromDays(a[0].n, &year, &month, &d);
    return integer(kind[0] == 'Y' ? year : kind[0] == 'M' ? month : d);
  }
  if (!strcmp(kind, "Round")) {
    const char *mode = site->data.round.mode;
    if (a[0].tag == MONEY) return money(decRound(a[0].money.amount, site->data.round.places, mode), a[0].money.currency);
    return decimal(decRound(a[0].dec, site->data.round.places, mode));
  }
  if (!strcmp(kind, "Equal")) return boolean(equal(a[0], a[1]));
  different(site, a[0], a[1]);
  if (!strcmp(kind, "Less")) return boolean(less(a[0], a[1]));
  if (!strcmp(kind, "Div") && ((a[1].tag == INT && a[1].n == 0) || (a[1].tag == DEC && a[1].dec.units == 0))) {
    fail(site, "division by zero");
  }
  bool fits;
  i64 days;
  if (!strcmp(kind, "Div")) fits = divValue(a[0], a[1], site->data, &r);
  else if (!strcmp(kind, "Mul")) fits = mul(a[0], a[1], &r);
  else if (!strcmp(kind, "AddMonths")) fits = plusMonths(a[0].n, a[1].n, &days) && (r = date(days), true);
  else fits = add(a[0], a[1], !strcmp(kind, "Sub"), &r);
  if (!fits) fail(site, "the result does not fit in its type");
  return r;
}

// Read the arguments by the types of the parameters, run, give the text.
static Text run(Values params, Code program, Values args) {
  calls = 0;  // a fault jumps out of calls without counting them down
  Value *all = grab((params.n + 1) * sizeof(Value));
  for (size_t i = 0; i < params.n; i++) all[i] = readArg(params.at[i], args.at[i]);
  Value value = program(NULL);
  if (value.tag == FN) value = call(value, (Values){all, params.n});
  return shown(value);
}

static void start(Values params, Code program, int argc, char **argv) {
  jmp_buf here;
  Value *args = grab((size_t)argc * sizeof(Value));
  for (int i = 1; i < argc; i++) args[i - 1] = txt(argv[i]);
  catcher = &here;
  if (setjmp(here)) fprintf(stderr, "%s\n", faultText), exit(1);
  Text out = run(params, program, (Values){args, (size_t)argc - 1});
  fwrite(out.s, 1, out.n, stdout), puts("");
}

// The test kit: one line for each case, a result or an error, with a
// back slash and a new line written as two characters.
static void check(Values params, Code program, Values args) {
  jmp_buf here;
  Text line;
  catcher = &here;
  if (setjmp(here)) line = cstr(join("error: ", faultText, NULL));
  else line = run(params, program, args);
  for (size_t i = 0; i < line.n; i++) {
    char c = line.s[i];
    if (c == '\\') fputs("\\\\", stdout);
    else if (c == '\n') fputs("\\n", stdout);
    else putchar(c);
  }
  putchar('\n');
}

typedef struct {
  Value method, path;
  Values keys;
  bool body;
  Code handler;
  Values params;
} Route;

static Route routes[256];
static size_t routeCount;

static void route(Value method, Value path, Values keys, bool body, Code handler, Values params) {
  routes[routeCount++] = (Route){method, path, keys, body, handler, params};
}

// The parts of a text between `by`.
static Values split(Text t, char by) {
  Value *all = grab((t.n + 1) * sizeof(Value));
  size_t n = 0, from = 0;
  for (size_t i = 0; i <= t.n; i++) {
    if (i == t.n || t.s[i] == by) all[n++] = text(part(t, from, i)), from = i + 1;
  }
  return (Values){all, n};
}

typedef struct {
  Text key, value;
} Pair;

// Answer one web request: the status and the text.
static int respond(Text method, Text path, Pair *query, size_t queries, Text body, Text *answer) {
  for (size_t r = 0; r < routeCount; r++) {
    Route *route = &routes[r];
    Values parts = split(route->path.text, '/'), got = split(path, '/');
    bool fits = parts.n == got.n;
    for (size_t i = 0; fits && i < parts.n; i++) {
      bool hole = !strcmp(parts.at[i].text.s, "{}");
      fits = (hole && got.at[i].text.n > 0) || same(parts.at[i].text, got.at[i].text);
    }
    if (!same(route->method.text, method) || !fits) continue;
    Value *args = grab((parts.n + route->keys.n + 2) * sizeof(Value));
    size_t n = 0;
    for (size_t i = 0; i < parts.n; i++) {
      if (!strcmp(parts.at[i].text.s, "{}")) args[n++] = got.at[i];
    }
    for (size_t k = 0; k < route->keys.n; k++) {
      size_t q = 0;
      while (q < queries && !same(query[q].key, route->keys.at[k].text)) q++;
      if (q == queries) {
        *answer = cstr(join("the query value \"", route->keys.at[k].text.s, "\" is missing", NULL));
        return 400;
      }
      args[n++] = text(query[q].value);
    }
    if (route->body) args[n++] = text(body);
    // A value that cannot be read is a 400; a program error is a 500.
    volatile int status = 400;
    jmp_buf here;
    catcher = &here;
    if (setjmp(here)) return *answer = cstr(faultText), status;
    calls = 0;
    for (size_t i = 0; i < n; i++) args[i] = readArg(route->params.at[i], args[i]);
    status = 500;
    Value value = call(route->handler(NULL), (Values){args, n});
    status = 200;
    // Nothing is a 404; an error value is a 400.
    if (value.tag == NONE) return *answer = cstr("not found"), 404;
    if (value.tag == ERR) status = 400;
    if (value.tag == SOME || value.tag == OK || value.tag == ERR) value = *value.inner;
    *answer = shown(value);
    return status;
  }
  *answer = cstr(join("no route for ", method.s, " ", path.s, NULL));
  return 404;
}

static int hex(char c) { return c <= '9' ? c - '0' : (c | 32) - 'a' + 10; }

static Text unescape(Text t, bool plus) {
  Buf b = {0};
  for (size_t i = 0; i < t.n; i++) {
    char c = t.s[i];
    if (c == '%' && i + 2 < t.n && strchr("0123456789abcdefABCDEF", t.s[i + 1]) && t.s[i + 1] &&
        strchr("0123456789abcdefABCDEF", t.s[i + 2]) && t.s[i + 2]) {
      c = (char)(hex(t.s[i + 1]) * 16 + hex(t.s[i + 2]));
      i += 2;
    } else if (plus && c == '+') {
      c = ' ';
    }
    put(&b, &c, 1);
  }
  return built(&b);
}

// A small HTTP/1.1 server for this machine only.
static void serve(const char *port) {
  int server = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
  setsockopt(server, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
  struct sockaddr_in address = {0};
  address.sin_family = AF_INET;
  address.sin_port = htons((uint16_t)atoi(port));
  address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  socklen_t size = sizeof address;
  if (bind(server, (struct sockaddr *)&address, size) != 0 || listen(server, 16) != 0) {
    perror("listen");
    exit(1);
  }
  getsockname(server, (struct sockaddr *)&address, &size);
  printf("listening on http://127.0.0.1:%d\n", ntohs(address.sin_port));
  fflush(stdout);
  for (;;) {
    int client = accept(server, NULL, NULL);
    if (client < 0) continue;
    Buf request = {0};
    char buffer[4096];
    ssize_t got = 1;
    char *end = NULL;
    while (!(request.s && (end = strstr(request.s, "\r\n\r\n"))) && (got = recv(client, buffer, sizeof buffer, 0)) > 0) {
      put(&request, buffer, (size_t)got);
    }
    if (!end) {
      close(client);
      continue;
    }
    size_t head = (size_t)(end - request.s), length = 0;
    char *header = strstr(request.s, "\r\nContent-Length:");
    if (!header) header = strstr(request.s, "\r\ncontent-length:");
    if (header && header < end) length = strtoul(header + 17, NULL, 10);
    while (request.n < head + 4 + length && (got = recv(client, buffer, sizeof buffer, 0)) > 0) {
      put(&request, buffer, (size_t)got);
    }
    Text all = built(&request);
    Values line = split(part(all, 0, (size_t)(strstr(all.s, "\r\n") - all.s)), ' ');
    Text target = line.n > 1 ? line.at[1].text : cstr("/");
    const char *mark = memchr(target.s, '?', target.n);
    size_t pathEnd = mark ? (size_t)(mark - target.s) : target.n;
    Pair query[64];
    size_t queries = 0;
    if (mark) {
      Values pairs = split(part(target, pathEnd + 1, target.n), '&');
      for (size_t i = 0; i < pairs.n && queries < 64; i++) {
        Text pair = pairs.at[i].text;
        const char *equals = memchr(pair.s, '=', pair.n);
        size_t cut = equals ? (size_t)(equals - pair.s) : pair.n;
        Text key = unescape(part(pair, 0, cut), true);
        size_t q = 0;
        while (q < queries && !same(query[q].key, key)) q++;
        if (q < queries) continue;
        query[queries++] = (Pair){key, equals ? unescape(part(pair, cut + 1, pair.n), true) : cstr("")};
      }
    }
    Text body = all.n >= head + 4 ? part(all, head + 4, all.n < head + 4 + length ? all.n : head + 4 + length) : cstr("");
    Text answer;
    int status = respond(line.at[0].text, unescape(part(target, 0, pathEnd), false), query, queries, body, &answer);
    char top[200];
    int n = snprintf(top, sizeof top,
                     "HTTP/1.1 %d Devon\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: %zu\r\n"
                     "Connection: close\r\n\r\n",
                     status, answer.n);
    send(client, top, (size_t)n, 0);
    send(client, answer.s, answer.n, 0);
    close(client);
  }
}
