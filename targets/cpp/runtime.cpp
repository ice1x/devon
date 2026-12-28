// The Devon runtime for C++. Devon puts the code of a program below it.
// It has the same rules as devon-core and the Go runtime.
#include <algorithm>
#include <arpa/inet.h>
#include <cctype>
#include <cstdint>
#include <cstdio>
#include <functional>
#include <iostream>
#include <map>
#include <memory>
#include <netinet/in.h>
#include <optional>
#include <stdexcept>
#include <string>
#include <sys/socket.h>
#include <unistd.h>
#include <variant>
#include <vector>

// The headers of bound functions: {imports}

using std::string;
using i64 = int64_t;
using i128 = __int128;
using u128 = unsigned __int128;

const i64 day = 86'400'000;

// A fault of the program: its text is the error.
struct Fault : std::runtime_error {
  using std::runtime_error::runtime_error;
};

string h(const char *hex) {
  string out;
  for (; hex[0] && hex[1]; hex += 2) {
    out += char(std::stoi(string(hex, 2), nullptr, 16));
  }
  return out;
}

// Division and rest that round down, as in Python.
i64 floorDiv(i64 a, i64 b) {
  i64 q = a / b;
  if (a % b != 0 && ((a < 0) != (b < 0))) q--;
  return q;
}

i64 floorMod(i64 a, i64 b) { return a - floorDiv(a, b) * b; }

// a + b, or a - b; false if it does not fit.
bool plus(i64 a, i64 b, bool sub, i64 &out) {
  return !(sub ? __builtin_sub_overflow(a, b, &out) : __builtin_add_overflow(a, b, &out));
}

// 10^power, if it fits in 128 bits.
std::optional<i128> ten(int power) {
  i128 out = 1;
  for (int i = 0; i < power; i++) {
    if (__builtin_mul_overflow(out, i128(10), &out)) return {};
  }
  return out;
}

string show128(i128 number) {
  u128 rest = number < 0 ? u128(0) - u128(number) : u128(number);
  string out;
  do {
    out += char('0' + int(rest % 10));
    rest /= 10;
  } while (rest);
  std::reverse(out.begin(), out.end());
  return out;
}

// n / d as a whole number, rounded with mode; none if it does not fit.
std::optional<i128> divide(i128 n, i128 d, const string &mode) {
  if (n == i128(u128(1) << 127) && d == -1) return {};
  i128 whole = n / d, rest = n % d;
  u128 r = rest < 0 ? u128(0) - u128(rest) : u128(rest);
  u128 abs = d < 0 ? u128(0) - u128(d) : u128(d);
  u128 other = abs - r;
  int half = r < other ? -1 : r > other ? 1 : 0;
  bool up = true;
  if (mode == "down" || half < 0) {
    up = false;
  } else if (mode == "half_even" && half == 0) {
    up = (whole & 1) != 0;
  }
  if (up && (n < 0) == (d < 0)) whole += 1;
  else if (up) whole -= 1;
  return whole;
}

// The number units / 10^scale, with no zeros at the end of the fraction.
struct Dec {
  i128 units = 0;
  int scale = 0;

  static Dec normal(i128 units, int scale) {
    while (scale > 0 && units % 10 == 0) units /= 10, scale--;
    return {units, scale};
  }

  static std::optional<Dec> make(i128 units, int scale) {
    Dec number = normal(units, scale);
    if (number.scale > 38) return {};
    return number;
  }

  std::optional<i128> raised(int to) const {
    if (to < scale || to - scale > 38) return {};
    i128 out;
    if (__builtin_mul_overflow(units, *ten(to - scale), &out)) return {};
    return out;
  }

  std::optional<Dec> add(const Dec &other, bool sub) const {
    int to = std::max(scale, other.scale);
    auto a = raised(to), b = other.raised(to);
    i128 sum;
    if (!a || !b) return {};
    if (sub ? __builtin_sub_overflow(*a, *b, &sum) : __builtin_add_overflow(*a, *b, &sum)) return {};
    return make(sum, to);
  }

  std::optional<Dec> mul(const Dec &other) const {
    i128 out;
    if (__builtin_mul_overflow(units, other.units, &out)) return {};
    return make(out, scale + other.scale);
  }

  int cmp(const Dec &other) const {
    int to = std::max(scale, other.scale);
    auto a = raised(to), b = other.raised(to);
    // A number that does not fit is further from zero than the other.
    i128 x = a ? *a : units, y = b ? *b : other.units;
    if (!a) y = 0;
    else if (!b) x = 0;
    return x < y ? -1 : x > y ? 1 : 0;
  }

  Dec round(int places, const string &mode) const {
    if (scale <= places) return *this;
    return normal(*divide(units, *ten(scale - places), mode), places);
  }

  // Both sides are made whole numbers first; none if one does not fit.
  std::optional<Dec> div(const Dec &other, int places, const string &mode) const {
    int shift = places + other.scale - scale;
    if (shift > 38 || shift < -38) return {};
    i128 n, m;
    if (__builtin_mul_overflow(units, *ten(std::max(shift, 0)), &n)) return {};
    if (__builtin_mul_overflow(other.units, *ten(std::max(-shift, 0)), &m)) return {};
    auto whole = divide(n, m, mode);
    if (!whole) return {};
    return make(*whole, places);
  }

  bool operator==(const Dec &other) const { return scale == other.scale && units == other.units; }

  string str() const {
    string text = show128(units);
    if (int(text.size()) < scale + 1) text = string(scale + 1 - text.size(), '0') + text;
    string sign = units < 0 ? "-" : "";
    if (scale == 0) return sign + text;
    return sign + text.substr(0, text.size() - scale) + "." + text.substr(text.size() - scale);
  }
};

Dec dec(const char *units, int scale) {
  string text = units;
  bool minus = text[0] == '-';
  u128 out = 0;
  for (size_t i = minus; i < text.size(); i++) out = out * 10 + (text[i] - '0');
  return {i128(minus ? u128(0) - out : out), scale};
}

i64 num(const char *text) { return std::stoll(text); }

bool onlyDigits(const string &text, bool many) {
  if (many && text.empty()) return false;
  return std::all_of(text.begin(), text.end(), [](char c) { return c >= '0' && c <= '9'; });
}

std::optional<Dec> parseDec(const string &text) {
  bool minus = text.size() > 0 && text[0] == '-';
  string number = minus ? text.substr(1) : text;
  size_t point = number.find('.');
  string whole = number.substr(0, point);
  string fraction = point == string::npos ? "" : number.substr(point + 1);
  if (!onlyDigits(whole, true) || !onlyDigits(fraction, false) ||
      (point != string::npos && fraction.empty()) || fraction.size() > 255) {
    return {};
  }
  u128 units = 0, limit = u128(1) << 127;
  for (char c : whole + fraction) {
    if (units > (limit - (c - '0')) / 10) return {};
    units = units * 10 + (c - '0');
  }
  if (units >= limit) return {};
  return Dec::make(minus ? -i128(units) : i128(units), int(fraction.size()));
}

i64 toDays(i64 year, i64 month, i64 day) {
  if (month <= 2) year--;
  i64 era = floorDiv(year, 400), inEra = floorMod(year, 400);
  i64 shifted = month > 2 ? month - 3 : month + 9;
  i64 inYear = (153 * shifted + 2) / 5 + day - 1;
  return era * 146'097 + inEra * 365 + inEra / 4 - inEra / 100 + inYear - 719'468;
}

void fromDays(i64 days, i64 &year, i64 &month, i64 &d) {
  days += 719'468;
  i64 era = floorDiv(days, 146'097), inEra = floorMod(days, 146'097);
  year = (inEra - inEra / 1460 + inEra / 36'524 - inEra / 146'096) / 365;
  i64 inYear = inEra - (365 * year + year / 4 - year / 100);
  i64 part = (5 * inYear + 2) / 153;
  month = part < 10 ? part + 3 : part - 9;
  if (month <= 2) year++;
  year += era * 400;
  d = inYear - (153 * part + 2) / 5 + 1;
}

struct Date {
  i64 days;
};

struct DateTime {
  i64 millis, offset;
};

struct Duration {
  i64 millis;
};

bool goodDate(i64 days) { return toDays(1, 1, 1) <= days && days <= toDays(9999, 12, 31); }

// A day the month does not have becomes its last day.
std::optional<Date> plusMonths(Date date, i64 months) {
  i64 year, month, d, all;
  fromDays(date.days, year, month, d);
  if (!plus(year * 12 + month - 1, months, false, all)) return {};
  i64 y = floorDiv(all, 12), m = floorMod(all, 12) + 1;
  if (y < 1 || y > 9999) return {};
  i64 next = m == 12 ? toDays(y + 1, 1, 1) : toDays(y, m + 1, 1);
  i64 days = toDays(y, m, std::min(d, next - toDays(y, m, 1)));
  if (!goodDate(days)) return {};
  return Date{days};
}

string pad(i64 number, int width) {
  string text = std::to_string(number);
  return string(std::max(0, width - int(text.size())), '0') + text;
}

string showDate(Date date) {
  i64 year, month, d;
  fromDays(date.days, year, month, d);
  return pad(year, 4) + "-" + pad(month, 2) + "-" + pad(d, 2);
}

std::optional<DateTime> moment(i64 millis, i64 offset) {
  i64 local;
  if (!plus(millis, offset * 60'000, false, local) || offset <= -24 * 60 || offset >= 24 * 60) return {};
  if (!goodDate(floorDiv(local, day))) return {};
  return DateTime{millis, offset};
}

string showDateTime(DateTime d) {
  i64 local = d.millis + d.offset * 60'000;
  i64 inDay = floorMod(local, day), seconds = inDay / 1000, millis = inDay % 1000;
  string text = showDate({floorDiv(local, day)}) + "T" + pad(seconds / 3600, 2) + ":" +
                pad(seconds / 60 % 60, 2) + ":" + pad(seconds % 60, 2);
  if (millis != 0) text += "." + pad(millis, 3);
  i64 offset = d.offset < 0 ? -d.offset : d.offset;
  return text + (d.offset < 0 ? "-" : "+") + pad(offset / 60, 2) + ":" + pad(offset % 60, 2);
}

// A whole number written with exactly these characters.
std::optional<i64> digits(const string &text, size_t start, size_t end) {
  if (end > text.size() || !onlyDigits(text.substr(start, end - start), true)) return {};
  return std::stoll(text.substr(start, end - start));
}

std::optional<Date> parseDate(const string &text) {
  auto year = digits(text, 0, 4), month = digits(text, 5, 7), d = digits(text, 8, 10);
  if (!year || !month || !d || text.size() != 10 || text[4] != '-' || text[7] != '-') return {};
  i64 days = toDays(*year, *month, *d), y, m, dd;
  fromDays(days, y, m, dd);
  if (y != *year || m != *month || dd != *d || !goodDate(days)) return {};
  return Date{days};
}

std::optional<DateTime> parseDateTime(const string &text) {
  if (text.size() < 20) return {};
  auto date = parseDate(text.substr(0, 10));
  auto hour = digits(text, 11, 13), minute = digits(text, 14, 16), second = digits(text, 17, 19);
  if (!date || !hour || !minute || !second) return {};
  bool marks = text[10] == 'T' && text[13] == ':' && text[16] == ':';
  i64 millis = 0;
  string zone = text.substr(19);
  if (text[19] == '.') {
    auto got = digits(text, 20, 23);
    if (!got) return {};
    millis = *got;
    zone = text.substr(23);
  }
  i64 offset = 0;
  if (zone.empty()) return {};
  if (zone != "Z") {
    auto hours = digits(zone, 1, 3), minutes = digits(zone, 4, 6);
    bool good = zone.size() == 6 && zone[3] == ':' && (zone[0] == '+' || zone[0] == '-');
    if (!hours || !minutes || !good || *minutes >= 60) return {};
    offset = *hours * 60 + *minutes;
    if (zone[0] == '-') offset = -offset;
  }
  if (!marks || *hour >= 24 || *minute >= 60 || *second >= 60) return {};
  i64 local = date->days * day + ((*hour * 60 + *minute) * 60 + *second) * 1000 + millis;
  return moment(local - offset * 60'000, offset);
}

string showDuration(Duration d) { return Dec::normal(d.millis, 3).str() + "s"; }

std::optional<Duration> parseDuration(const string &text) {
  if (text.empty() || text.back() != 's') return {};
  auto seconds = parseDec(text.substr(0, text.size() - 1));
  if (!seconds) return {};
  auto millis = seconds->raised(3);
  if (!millis || *millis > INT64_MAX || *millis < INT64_MIN) return {};
  return Duration{i64(*millis)};
}

struct Site;
struct Frame;
struct Value;
using F = std::shared_ptr<Frame>;
using Code = std::function<Value(const F &)>;
using Values = std::vector<Value>;

struct Money {
  Dec amount;
  string currency;
};

// Some, None, Ok and Err values.
struct Opt {
  string tag;
  std::shared_ptr<Value> value;
};

struct List {
  std::shared_ptr<Values> items;
};

struct Tuple {
  std::shared_ptr<Values> items;
};

// A value of an Enum type: its case, by place, and the value.
struct Choice {
  int index;
  std::shared_ptr<Value> value;
};

// Pairs of a key and a value, with the keys in order.
struct Dict {
  std::shared_ptr<Values> keys, values;
};

struct Fn {
  Site *site;
  Code code;
  F env;
};

// The data of Round and Div.
struct Round {
  int places;
  string mode;
};

// The data of Param.
struct At {
  int depth, index;
};

using Variant = std::variant<std::monostate, i64, bool, string, Dec, Money, Date, DateTime,
                             Duration, Opt, List, Tuple, Choice, Dict, std::shared_ptr<Fn>, Round, At>;

struct Value : Variant {
  Value() = default;
  Value(i64 n) : Variant(n) {}
  Value(int n) : Variant(i64(n)) {}
  Value(bool b) : Variant(b) {}
  Value(const char *text) : Variant(string(text)) {}
  Value(string text) : Variant(std::move(text)) {}
  Value(Dec d) : Variant(d) {}
  Value(Money m) : Variant(std::move(m)) {}
  Value(Date d) : Variant(d) {}
  Value(DateTime d) : Variant(d) {}
  Value(Duration d) : Variant(d) {}
  Value(Opt o) : Variant(std::move(o)) {}
  Value(List l) : Variant(std::move(l)) {}
  Value(Tuple t) : Variant(std::move(t)) {}
  Value(Choice c) : Variant(std::move(c)) {}
  Value(Dict d) : Variant(std::move(d)) {}
  Value(std::shared_ptr<Fn> f) : Variant(std::move(f)) {}
  Value(Round r) : Variant(std::move(r)) {}
  Value(At a) : Variant(a) {}

  template <class T> const T &as() const { return std::get<T>(*this); }
  template <class T> bool is() const { return std::holds_alternative<T>(*this); }
};

Value opt(const string &tag, Value value = {}) {
  return Opt{tag, tag == "None" ? nullptr : std::make_shared<Value>(std::move(value))};
}

Value items(Values values) { return List{std::make_shared<Values>(std::move(values))}; }

// The name of a type with the types inside it, like "Option<Int>".
Value ty(const string &name, const Values &inner = {}) {
  if (name == "Tuple") {
    string text = "(";
    for (size_t i = 0; i < inner.size(); i++) text += (i ? ", " : "") + inner[i].as<string>();
    return text + ")";
  }
  string text = name;
  for (size_t i = 0; i < inner.size(); i++) text += (i ? ", " : "<") + inner[i].as<string>();
  return inner.empty() ? text : text + ">";
}

// The arguments of one call, the frame of the function around it, and
// the function that made it, for Self.
struct Frame {
  Values args;
  F outer;
  std::map<const Site *, Value> cache;
  Value me;
};

const F &frame(const F &env, int depth) {
  const F *at = &env;
  for (; depth > 0; depth--) at = &(*at)->outer;
  return *at;
}

// How many calls can be inside each other, as in the interpreter.
const int deep = 1000;
int calls = 0;

Value call(const Value &function, Values args);

struct Site {
  string kind, hash;
  Value data;
  Value kept;
  bool done = false;

  Fault fail(const string &message) const { return Fault(kind + " " + hash + ": " + message); }

  Value strict(const Values &inputs);
  bool truth(const Value &value) const { return value.as<bool>(); }
  Value param(const F &env) const {
    const At &at = data.as<At>();
    return frame(env, at.depth)->args[at.index];
  }
  // Self: the function value that made the frame at this depth.
  Value me(const F &env) const { return frame(env, data.as<At>().depth)->me; }
  Value function(Code code, const F &env) { return std::make_shared<Fn>(Fn{this, std::move(code), env}); }
  Value call(const Value &function, Values args) const { return ::call(function, std::move(args)); }

  // Match: only the branch of the case that happened runs.
  Value pick(const Value &value, const std::function<Value()> &first, const std::function<Value()> &second) const {
    const Opt &option = value.as<Opt>();
    if (option.tag == "None") return second();
    bool yes = option.tag == "Some" || option.tag == "Ok";
    return ::call(yes ? first() : second(), {*option.value});
  }

  // Switch: only the function of the case runs.
  Value choose(const Value &value, const std::vector<Code> &branches, const F &env) const {
    const Choice &c = value.as<Choice>();
    return ::call(branches[c.index](env), {*c.value});
  }

  // Loop: the body gets the value so far and the step, from 0.
  Value repeat(const Value &count, Value value, const Value &body) const {
    for (i64 step = 0; step < count.as<i64>(); step++) value = ::call(body, {value, step});
    return value;
  }

  // Fold: the body gets the value so far and each item.
  Value fold(const Value &list, Value value, const Value &body) const {
    for (const Value &item : *list.as<List>().items) value = ::call(body, {value, item});
    return value;
  }

  // Keep one result for each frame at this depth.
  Value framed(const F &env, int depth, const std::function<Value()> &run) const {
    auto &cache = frame(env, depth)->cache;
    auto found = cache.find(this);
    if (found != cache.end()) return found->second;
    Value value = run();
    frame(env, depth)->cache[this] = value;
    return value;
  }

  // Keep one result for the whole run.
  Value once(const std::function<Value()> &run) {
    if (!done) kept = run(), done = true;
    return kept;
  }

  Value unbound() const { throw fail("an external node needs a binding to run"); }

  // An external node bound to a C++ function. The C++ compiler checks
  // the types; an exception is an Err for Result<T, Text>, else a fault.
  Value bound(std::function<Value(const F &)> code, const Value &result) {
    bool error = result.as<string>().starts_with("Result<") && result.as<string>().ends_with(", Text>");
    return function(
        [this, code, error](const F &e) -> Value {
          try {
            return code(e);
          } catch (const Fault &) {
            throw;
          } catch (const std::exception &caught) {
            if (error) return opt("Err", string(caught.what()));
            throw fail(string("the bound function failed: ") + caught.what());
          }
        },
        nullptr);
  }
};

Value call(const Value &function, Values args) {
  const Fn &fn = *function.as<std::shared_ptr<Fn>>();
  if (calls >= deep) throw fn.site->fail("the calls go too deep");
  calls++;
  struct Back {
    ~Back() { calls--; }
  } back;
  return fn.code(std::make_shared<Frame>(Frame{std::move(args), fn.env, {}, function}));
}

// Code to take an argument of a bound function and to give its result.
#define DEVON_CALL(f, ...) f(__VA_ARGS__)
const auto asInt = [](const Value &v) { return v.as<i64>(); };
const auto asBool = [](const Value &v) { return v.as<bool>(); };
const auto asText = [](const Value &v) { return v.as<string>(); };
auto asOption(auto inner) {
  return [=](const Value &v) {
    const Opt &o = v.as<Opt>();
    return o.tag == "None" ? std::nullopt : std::optional(inner(*o.value));
  };
}
const auto toInt = [](auto x) -> Value {
  if constexpr (std::is_unsigned_v<decltype(x)>) {
    if (x > uint64_t(INT64_MAX)) throw std::range_error(std::to_string(x) + " is too big for Int");
  }
  return i64(x);
};
const auto toBool = [](bool x) -> Value { return x; };
const auto toText = [](string x) -> Value { return x; };
auto toOption(auto inner) {
  return [=](const auto &x) -> Value { return x ? opt("Some", inner(*x)) : opt("None"); };
}
auto toResult(auto inner, auto) {
  return [=](const auto &x) -> Value { return opt("Ok", inner(x)); };
}

string text(const Value &value);

// A value inside another one: text is quoted, so it can be read back.
string inner(const Value &value) {
  if (!value.is<string>()) return text(value);
  string out = "\"";
  for (char c : value.as<string>()) {
    if (c == '"' || c == '\\') out += '\\';
    out += c;
  }
  return out + "\"";
}

string texts(const Values &values) {
  string out;
  for (size_t i = 0; i < values.size(); i++) out += (i ? ", " : "") + inner(values[i]);
  return out;
}

// The text form of a value, the same as in the interpreter.
string text(const Value &value) {
  if (value.is<i64>()) return std::to_string(value.as<i64>());
  if (value.is<bool>()) return value.as<bool>() ? "true" : "false";
  if (value.is<string>()) return value.as<string>();
  if (value.is<Dec>()) return value.as<Dec>().str();
  if (value.is<Money>()) return value.as<Money>().amount.str() + " " + value.as<Money>().currency;
  if (value.is<Date>()) return showDate(value.as<Date>());
  if (value.is<DateTime>()) return showDateTime(value.as<DateTime>());
  if (value.is<Duration>()) return showDuration(value.as<Duration>());
  if (value.is<List>()) return "[" + texts(*value.as<List>().items) + "]";
  if (value.is<Tuple>()) return "(" + texts(*value.as<Tuple>().items) + ")";
  if (value.is<Choice>()) return std::to_string(value.as<Choice>().index) + "(" + inner(*value.as<Choice>().value) + ")";
  if (value.is<Dict>()) {
    const Dict &d = value.as<Dict>();
    string out;
    for (size_t i = 0; i < d.keys->size(); i++)
      out += (i ? ", " : "") + inner((*d.keys)[i]) + ": " + inner((*d.values)[i]);
    return "{" + out + "}";
  }
  if (value.is<Opt>()) {
    const Opt &o = value.as<Opt>();
    return o.tag == "None" ? "None" : o.tag + "(" + inner(*o.value) + ")";
  }
  return "fn " + value.as<std::shared_ptr<Fn>>()->site->hash;
}

bool equal(const Value &a, const Value &b) {
  if (a.is<Opt>()) {
    const Opt &x = a.as<Opt>(), &y = b.as<Opt>();
    return x.tag == y.tag && (x.tag == "None" || equal(*x.value, *y.value));
  }
  if (a.is<Money>()) {
    return a.as<Money>().currency == b.as<Money>().currency && a.as<Money>().amount == b.as<Money>().amount;
  }
  if (a.is<List>() || a.is<Tuple>()) {
    const Values &x = a.is<List>() ? *a.as<List>().items : *a.as<Tuple>().items;
    const Values &y = b.is<List>() ? *b.as<List>().items : *b.as<Tuple>().items;
    return std::equal(x.begin(), x.end(), y.begin(), y.end(), equal);
  }
  if (a.is<Choice>()) {
    const Choice &x = a.as<Choice>(), &y = b.as<Choice>();
    return x.index == y.index && equal(*x.value, *y.value);
  }
  if (a.is<Dict>()) {
    const Dict &x = a.as<Dict>(), &y = b.as<Dict>();
    return equal(List{x.keys}, List{y.keys}) && equal(List{x.values}, List{y.values});
  }
  if (a.is<std::shared_ptr<Fn>>()) {
    const Fn &x = *a.as<std::shared_ptr<Fn>>(), &y = *b.as<std::shared_ptr<Fn>>();
    return x.site == y.site && x.env == y.env;
  }
  if (a.is<Date>()) return a.as<Date>().days == b.as<Date>().days;
  if (a.is<DateTime>()) return a.as<DateTime>().millis == b.as<DateTime>().millis;
  if (a.is<Duration>()) return a.as<Duration>().millis == b.as<Duration>().millis;
  if (a.is<Dec>()) return a.as<Dec>() == b.as<Dec>();
  if (a.is<string>()) return a.as<string>() == b.as<string>();
  if (a.is<bool>()) return a.as<bool>() == b.as<bool>();
  return a.as<i64>() == b.as<i64>();
}

bool less(const Value &a, const Value &b) {
  if (a.is<Money>()) return a.as<Money>().amount.cmp(b.as<Money>().amount) < 0;
  if (a.is<Dec>()) return a.as<Dec>().cmp(b.as<Dec>()) < 0;
  if (a.is<Date>()) return a.as<Date>().days < b.as<Date>().days;
  if (a.is<DateTime>()) return a.as<DateTime>().millis < b.as<DateTime>().millis;
  if (a.is<Duration>()) return a.as<Duration>().millis < b.as<Duration>().millis;
  if (a.is<string>()) return a.as<string>() < b.as<string>();
  return a.as<i64>() < b.as<i64>();
}

template <class T> std::optional<Value> some(const std::optional<T> &got) {
  if (!got) return {};
  return Value(*got);
}

std::optional<Value> money(const std::optional<Dec> &amount, const string &currency) {
  if (!amount) return {};
  return Value(Money{*amount, currency});
}

// The result, or none if it does not fit in its type. a + b, or a - b.
std::optional<Value> add(const Value &a, const Value &b, bool sub) {
  i64 out;
  if (a.is<Money>()) return money(a.as<Money>().amount.add(b.as<Money>().amount, sub), a.as<Money>().currency);
  if (a.is<Date>()) {
    if (b.is<Date>()) return Value(a.as<Date>().days - b.as<Date>().days);
    if (!plus(a.as<Date>().days, b.as<i64>(), sub, out) || !goodDate(out)) return {};
    return Value(Date{out});
  }
  if (a.is<DateTime>()) {
    const DateTime &x = a.as<DateTime>();
    if (b.is<DateTime>()) return Value(Duration{x.millis - b.as<DateTime>().millis});
    if (!plus(x.millis, b.as<Duration>().millis, sub, out)) return {};
    return some(moment(out, x.offset));
  }
  if (a.is<Duration>()) {
    if (!plus(a.as<Duration>().millis, b.as<Duration>().millis, sub, out)) return {};
    return Value(Duration{out});
  }
  if (a.is<Dec>()) return some(a.as<Dec>().add(b.as<Dec>(), sub));
  if (a.is<string>()) return Value(a.as<string>() + b.as<string>());
  if (!plus(a.as<i64>(), b.as<i64>(), sub, out)) return {};
  return Value(out);
}

std::optional<Value> div(const Value &a, const Value &b, const Round &r) {
  if (a.is<Money>()) return money(a.as<Money>().amount.div(b.as<Dec>(), r.places, r.mode), a.as<Money>().currency);
  if (a.is<Dec>()) return some(a.as<Dec>().div(b.as<Dec>(), r.places, r.mode));
  auto whole = divide(a.as<i64>(), b.as<i64>(), r.mode);
  if (!whole || *whole > INT64_MAX || *whole < INT64_MIN) return {};
  return Value(i64(*whole));
}

std::optional<Value> mul(const Value &a, const Value &b) {
  if (a.is<Money>()) return money(a.as<Money>().amount.mul(b.as<Dec>()), a.as<Money>().currency);
  if (a.is<Dec>()) return some(a.as<Dec>().mul(b.as<Dec>()));
  i64 out;
  if (__builtin_mul_overflow(a.as<i64>(), b.as<i64>(), &out)) return {};
  return Value(out);
}

using Got = std::optional<std::pair<Value, size_t>>;
Got inside(const string &type, const string &s, size_t at);
Got pairs(const string &keyType, const string &valueType, const string &s, size_t at);

// The first place whose key is not less than this key, and whether it is this key.
std::pair<size_t, bool> place(const Dict &d, const Value &key) {
  const Values &keys = *d.keys;
  size_t at = 0;
  while (at < keys.size() && less(keys[at], key)) at++;
  return {at, at < keys.size() && !less(key, keys[at])};
}

// A value of a type from its text form, or none.
std::optional<Value> parse(const Value &type, const string &value) {
  const string &name = type.as<string>();
  if (name == "Text") return Value(value);
  if (name == "Bool") {
    if (value != "true" && value != "false") return {};
    return Value(value == "true");
  }
  if (name == "Int") {
    bool minus = !value.empty() && (value[0] == '-' || value[0] == '+');
    if (!onlyDigits(minus ? value.substr(1) : value, true)) return {};
    try {
      size_t used;
      i64 number = std::stoll(value, &used);
      return Value(number);
    } catch (const std::out_of_range &) {
      return {};
    }
  }
  if (name == "Decimal") return some(parseDec(value));
  if (name == "Money") {
    size_t space = value.find(' ');
    if (space == string::npos) return {};
    string currency = value.substr(space + 1);
    bool code = currency.size() == 3 &&
                std::all_of(currency.begin(), currency.end(), [](char c) { return c >= 'A' && c <= 'Z'; });
    return code ? money(parseDec(value.substr(0, space)), currency) : std::nullopt;
  }
  if (name == "Date") return some(parseDate(value));
  if (name == "DateTime") return some(parseDateTime(value));
  if (name == "Duration") return some(parseDuration(value));
  if (name.find_first_of("<(") != string::npos) {
    Got got = inside(name, value, 0);
    if (got && got->second == value.size()) return got->first;
  }
  return {};
}

// The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
std::vector<string> typeArgs(const string &type) {
  size_t open = type.find_first_of("<(");
  string inner = type.substr(open + 1, type.size() - open - 2);
  std::vector<string> out;
  int depth = 0;
  size_t start = 0;
  for (size_t i = 0; i <= inner.size(); i++) {
    char c = i < inner.size() ? inner[i] : ',';
    if (c == '<' || c == '(') depth++;
    if (c == '>' || c == ')') depth--;
    if (c == ',' && depth == 0) {
      if (i > start) out.push_back(inner.substr(start, i - start));
      start = i + 2;
    }
  }
  return out;
}

// `tag(value)`, as in Some(5).
Got wrapped(const string &tag, const string &type, const string &s, size_t at) {
  if (s.compare(at, tag.size() + 1, tag + "(") != 0) return {};
  Got got = inside(type, s, at + tag.size() + 1);
  if (!got || s.compare(got->second, 1, ")") != 0) return {};
  return std::pair{opt(tag, got->first), got->second + 1};
}

// Values between `open` and `close`, with ", " between them.
std::optional<std::pair<Values, size_t>> itemsIn(const string &s, size_t at, char open, char close,
                                                 const std::vector<string> &types, bool list) {
  if (at >= s.size() || s[at] != open) return {};
  Values values;
  for (at++; !(at < s.size() && s[at] == close);) {
    if (!values.empty()) {
      if (s.compare(at, 2, ", ") != 0) return {};
      at += 2;
    }
    size_t n = list ? 0 : values.size();
    if (n >= types.size()) return {};
    Got got = inside(types[n], s, at);
    if (!got) return {};
    values.push_back(got->first);
    at = got->second;
  }
  return std::pair{values, at + 1};
}

// A value inside a compound text form and where it ends. Text is
// quoted. Other simple values end before ",", ")", "]", "}" or, but for
// DateTime, ":".
Got inside(const string &type, const string &s, size_t at) {
  if (type == "Text") {
    if (at >= s.size() || s[at] != '"') return {};
    string word;
    for (at++; at < s.size(); at++) {
      char c = s[at];
      if (c == '"') return std::pair{Value(word), at + 1};
      if (c == '\\') {
        if (++at == s.size() || (s[at] != '"' && s[at] != '\\')) return {};
        c = s[at];
      }
      word += c;
    }
    return {};
  }
  if (type.find_first_of("<(") == string::npos) {
    size_t end = std::min(s.find_first_of(type == "DateTime" ? ",)]}" : ",)]}:", at), s.size());
    auto got = parse(type, s.substr(at, end - at));
    if (!got) return {};
    return std::pair{*got, end};
  }
  std::vector<string> types = typeArgs(type);
  if (type[0] == '(') {
    auto got = itemsIn(s, at, '(', ')', types, false);
    if (!got || got->first.size() != types.size()) return {};
    return std::pair{Value(Tuple{std::make_shared<Values>(got->first)}), got->second};
  }
  if (type.starts_with("Option<")) {
    if (s.compare(at, 4, "None") == 0) return std::pair{opt("None"), at + 4};
    return wrapped("Some", types[0], s, at);
  }
  if (type.starts_with("Result<")) {
    Got got = wrapped("Ok", types[0], s, at);
    return got ? got : wrapped("Err", types[1], s, at);
  }
  if (type.starts_with("Map<")) return pairs(types[0], types[1], s, at);
  if (type.starts_with("Enum<")) {
    // A case: its place, then its value in brackets: 1("a").
    size_t end = s.find('(', at);
    string number = s.substr(at, end == string::npos ? 0 : end - at);
    bool digits = !number.empty() && number.size() < 10 && number.find_first_not_of("0123456789") == string::npos;
    if (!digits || (number.size() > 1 && number[0] == '0') || std::stoul(number) >= types.size()) return {};
    int index = std::stoi(number);
    Got got = wrapped("", types[index], s, end);
    if (!got) return {};
    return std::pair{Value(Choice{index, got->first.as<Opt>().value}), got->second};
  }
  auto got = itemsIn(s, at, '[', ']', types, true);
  if (!got) return {};
  return std::pair{items(got->first), got->second};
}

// `{key: value, ...}`, with each key once and in order.
Got pairs(const string &keyType, const string &valueType, const string &s, size_t at) {
  if (at >= s.size() || s[at] != '{') return {};
  Dict d{std::make_shared<Values>(), std::make_shared<Values>()};
  for (at++; !(at < s.size() && s[at] == '}');) {
    if (!d.keys->empty()) {
      if (s.compare(at, 2, ", ") != 0) return {};
      at += 2;
    }
    Got key = inside(keyType, s, at);
    if (!key || s.compare(key->second, 2, ": ") != 0) return {};
    Got value = inside(valueType, s, key->second + 2);
    if (!value || (!d.keys->empty() && !less(d.keys->back(), key->first))) return {};
    d.keys->push_back(key->first);
    d.values->push_back(value->first);
    at = value->second;
  }
  return std::pair{Value(d), at + 1};
}

Value read(const Value &type, const string &value) {
  auto got = parse(type, value);
  if (!got) throw Fault("argument \"" + value + "\" is not a value of type " + type.as<string>());
  return *got;
}

// The Unicode code points of a text, each as its own UTF-8 text.
std::vector<string> chars(const string &text) {
  std::vector<string> out;
  for (size_t at = 0; at < text.size();) {
    size_t size = 1;
    while (at + size < text.size() && (text[at + size] & 0xC0) == 0x80) size++;
    out.push_back(text.substr(at, size));
    at += size;
  }
  return out;
}

Value Site::strict(const Values &inputs) {
  if (kind == "Int" || kind == "Bool" || kind == "Text" || kind == "Decimal" || kind == "Date" || kind == "DateTime" ||
      kind == "Duration") {
    return data;
  }
  if (kind == "None") return opt("None");
  if (kind == "Some" || kind == "Ok" || kind == "Err") return opt(kind, inputs[0]);
  if (kind == "Money") return Money{inputs[0].as<Dec>(), data.as<string>()};
  if (kind == "Not") return !inputs[0].as<bool>();
  if (kind == "List") return items(inputs);
  if (kind == "Tuple") return Tuple{std::make_shared<Values>(inputs)};
  if (kind == "Case") return Choice{int(data.as<i64>()), std::make_shared<Value>(inputs[0])};
  if (kind == "ToDecimal") return Dec{inputs[0].as<i64>(), 0};
  if (kind == "ToInt") {
    const Dec &number = inputs[0].as<Dec>();
    if (number.scale > 0) throw fail("the number is not whole");
    if (number.units > INT64_MAX || number.units < INT64_MIN) throw fail("the result does not fit in its type");
    return i64(number.units);
  }
  if (kind == "Amount") return inputs[0].as<Money>().amount;
  if (kind == "Currency") return inputs[0].as<Money>().currency;
  if (kind == "Field") return (*inputs[0].as<Tuple>().items)[data.as<i64>()];
  if (kind == "Size") return i64(inputs[0].as<List>().items->size());
  if (kind == "Map") return Dict{std::make_shared<Values>(), std::make_shared<Values>()};
  if (kind == "Put") {
    const Dict &d = inputs[0].as<Dict>();
    auto [at, found] = place(d, inputs[1]);
    Dict out{std::make_shared<Values>(*d.keys), std::make_shared<Values>(*d.values)};
    if (found) {
      (*out.values)[at] = inputs[2];
    } else {
      out.keys->insert(out.keys->begin() + at, inputs[1]);
      out.values->insert(out.values->begin() + at, inputs[2]);
    }
    return out;
  }
  if (kind == "Lookup") {
    const Dict &d = inputs[0].as<Dict>();
    auto [at, found] = place(d, inputs[1]);
    return found ? opt("Some", (*d.values)[at]) : opt("None");
  }
  if (kind == "Keys") return items(*inputs[0].as<Dict>().keys);
  if (kind == "Sort") {
    Values sorted = *inputs[0].as<List>().items;
    for (const Value &item : sorted)
      if (item.is<Money>() && item.as<Money>().currency != sorted[0].as<Money>().currency)
        throw fail("the two amounts have different currencies");
    std::stable_sort(sorted.begin(), sorted.end(), [](const Value &a, const Value &b) { return less(a, b); });
    return items(std::move(sorted));
  }
  if (kind == "Get") {
    const Values &list = *inputs[0].as<List>().items;
    i64 at = inputs[1].as<i64>();
    if (at < 0 || at >= i64(list.size())) return opt("None");
    return opt("Some", list[at]);
  }
  if (kind == "Append") {
    Values list = *inputs[0].as<List>().items;
    list.push_back(inputs[1]);
    return items(std::move(list));
  }
  if (kind == "Split") {
    const string &word = inputs[0].as<string>(), &by = inputs[1].as<string>();
    Values parts;
    if (by.empty()) {
      for (string &part : chars(word)) parts.push_back(part);
      return items(std::move(parts));
    }
    size_t from = 0, at;
    while ((at = word.find(by, from)) != string::npos) {
      parts.push_back(word.substr(from, at - from));
      from = at + by.size();
    }
    parts.push_back(word.substr(from));
    return items(std::move(parts));
  }
  if (kind == "Join") {
    string out;
    const Values &parts = *inputs[0].as<List>().items;
    for (size_t i = 0; i < parts.size(); i++) out += (i ? inputs[1].as<string>() : "") + parts[i].as<string>();
    return out;
  }
  if (kind == "Show") return text(inputs[0]);
  if (kind == "Parse") {
    auto got = parse(data, inputs[0].as<string>());
    return got ? opt("Some", *got) : opt("None");
  }
  if (kind == "Length") return i64(chars(inputs[0].as<string>()).size());
  if (kind == "Contains") return inputs[0].as<string>().find(inputs[1].as<string>()) != string::npos;
  if (kind == "Slice") {
    auto all = chars(inputs[0].as<string>());
    i64 size = i64(all.size());
    i64 start = std::min(std::max(inputs[1].as<i64>(), i64(0)), size);
    i64 end = std::min(std::max(inputs[2].as<i64>(), start), size);
    string out;
    for (i64 i = start; i < end; i++) out += all[i];
    return out;
  }
  if (kind == "DateOf") {
    const DateTime &m = inputs[0].as<DateTime>();
    return Date{floorDiv(m.millis + m.offset * 60'000, day)};
  }
  if (kind == "Weekday") return floorMod(inputs[0].as<Date>().days + 3, 7) + 1;
  if (kind == "Year" || kind == "Month" || kind == "Day") {
    i64 year, month, d;
    fromDays(inputs[0].as<Date>().days, year, month, d);
    return kind == "Year" ? year : kind == "Month" ? month : d;
  }
  if (kind == "Round") {
    const Round &round = data.as<Round>();
    if (inputs[0].is<Money>()) {
      const Money &m = inputs[0].as<Money>();
      return Money{m.amount.round(round.places, round.mode), m.currency};
    }
    return inputs[0].as<Dec>().round(round.places, round.mode);
  }
  const Value &a = inputs[0], &b = inputs[1];
  if (kind == "Equal") return equal(a, b);
  if (b.is<Money>() && a.as<Money>().currency != b.as<Money>().currency) {
    throw fail("the two amounts have different currencies");
  }
  if (kind == "Less") return less(a, b);
  if (kind == "Div" && ((b.is<i64>() && b.as<i64>() == 0) || (b.is<Dec>() && b.as<Dec>().units == 0))) {
    throw fail("division by zero");
  }
  std::optional<Value> result;
  if (kind == "Div") result = div(a, b, data.as<Round>());
  else if (kind == "Mul") result = mul(a, b);
  else if (kind == "AddMonths") result = some(plusMonths(a.as<Date>(), b.as<i64>()));
  else result = add(a, b, kind == "Sub");
  if (!result) throw fail("the result does not fit in its type");
  return *result;
}

// Read the arguments by the types of the parameters, run, give the text.
string run(const Values &params, const Code &program, const std::vector<string> &args) {
  Values values;
  for (size_t i = 0; i < params.size(); i++) values.push_back(read(params[i], args.at(i)));
  Value value = program(nullptr);
  if (value.is<std::shared_ptr<Fn>>()) value = call(value, std::move(values));
  return text(value);
}

void start(const Values &params, const Code &program, int argc, char **argv) {
  try {
    std::cout << run(params, program, std::vector<string>(argv + 1, argv + argc)) << "\n";
  } catch (const Fault &error) {
    std::cerr << error.what() << "\n";
    std::exit(1);
  }
}

struct Case {
  Values params;
  Code program;
  Values args;
};

// The test kit: one line for each case, a result or an error, with a
// back slash and a new line written as two characters.
void check(const std::vector<Case> &cases) {
  for (const Case &c : cases) {
    std::vector<string> args;
    for (const Value &arg : c.args) args.push_back(arg.as<string>());
    string line;
    try {
      line = run(c.params, c.program, args);
    } catch (const Fault &error) {
      line = string("error: ") + error.what();
    }
    string out;
    for (char ch : line) out += ch == '\\' ? "\\\\" : ch == '\n' ? "\\n" : string(1, ch);
    std::cout << out << "\n";
  }
}

struct Route {
  string method, path;
  Values keys;
  bool body;
  Code handler;
  Values params;
};

std::vector<Route> ROUTES;

std::vector<string> split(const string &text, char by) {
  std::vector<string> parts{""};
  for (char c : text) c == by ? parts.push_back("") : void(parts.back() += c);
  return parts;
}

// Answer one web request: the status and the text.
std::pair<int, string> respond(const string &method, const string &path,
                               const std::map<string, string> &query, const string &body) {
  for (const Route &route : ROUTES) {
    auto parts = split(route.path, '/'), got = split(path, '/');
    bool fits = parts.size() == got.size();
    for (size_t i = 0; fits && i < parts.size(); i++) {
      fits = (parts[i] == "{}" && !got[i].empty()) || parts[i] == got[i];
    }
    if (route.method != method || !fits) continue;
    std::vector<string> values;
    for (size_t i = 0; i < parts.size(); i++) {
      if (parts[i] == "{}") values.push_back(got[i]);
    }
    for (const Value &key : route.keys) {
      auto found = query.find(key.as<string>());
      if (found == query.end()) return {400, "the query value \"" + key.as<string>() + "\" is missing"};
      values.push_back(found->second);
    }
    if (route.body) values.push_back(body);
    // A value that cannot be read is a 400; a program error is a 500.
    int status = 400;
    try {
      Values args;
      for (size_t i = 0; i < values.size(); i++) args.push_back(read(route.params[i], values[i]));
      status = 500;
      Value value = call(route.handler(nullptr), std::move(args));
      status = 200;
      // Nothing is a 404; an error value is a 400.
      if (value.is<Opt>()) {
        const Opt &option = value.as<Opt>();
        if (option.tag == "None") return {404, "not found"};
        if (option.tag == "Err") status = 400;
        value = *option.value;
      }
      return {status, text(value)};
    } catch (const Fault &error) {
      return {status, error.what()};
    }
  }
  return {404, "no route for " + method + " " + path};
}

string unescape(const string &text, bool plus) {
  string out;
  for (size_t i = 0; i < text.size(); i++) {
    if (text[i] == '%' && i + 2 < text.size() && isxdigit(text[i + 1]) && isxdigit(text[i + 2])) {
      out += char(std::stoi(text.substr(i + 1, 2), nullptr, 16));
      i += 2;
    } else {
      out += plus && text[i] == '+' ? ' ' : text[i];
    }
  }
  return out;
}

// A small HTTP/1.1 server for this machine only.
void serve(const char *port) {
  int server = socket(AF_INET, SOCK_STREAM, 0), yes = 1;
  setsockopt(server, SOL_SOCKET, SO_REUSEADDR, &yes, sizeof yes);
  sockaddr_in address{};
  address.sin_family = AF_INET;
  address.sin_port = htons(uint16_t(std::stoi(port)));
  address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  socklen_t size = sizeof address;
  if (bind(server, (sockaddr *)&address, size) != 0 || listen(server, 16) != 0) {
    perror("listen");
    std::exit(1);
  }
  getsockname(server, (sockaddr *)&address, &size);
  std::cout << "listening on http://127.0.0.1:" << ntohs(address.sin_port) << std::endl;
  for (;;) {
    int client = accept(server, nullptr, nullptr);
    if (client < 0) continue;
    string request;
    char buffer[4096];
    size_t end;
    ssize_t got;
    while ((end = request.find("\r\n\r\n")) == string::npos && (got = recv(client, buffer, sizeof buffer, 0)) > 0) {
      request.append(buffer, got);
    }
    if (end == string::npos) {
      close(client);
      continue;
    }
    size_t length = 0, header = request.find("\r\nContent-Length:");
    if (header == string::npos) header = request.find("\r\ncontent-length:");
    if (header != string::npos && header < end) length = std::stoul(request.substr(header + 17));
    while (request.size() < end + 4 + length && (got = recv(client, buffer, sizeof buffer, 0)) > 0) {
      request.append(buffer, got);
    }
    auto line = split(request.substr(0, request.find("\r\n")), ' ');
    string target = line.size() > 1 ? line[1] : "/";
    size_t mark = target.find('?');
    std::map<string, string> query;
    if (mark != string::npos) {
      for (const string &pair : split(target.substr(mark + 1), '&')) {
        size_t equals = pair.find('=');
        string key = unescape(pair.substr(0, equals), true);
        if (!query.count(key)) query[key] = equals == string::npos ? "" : unescape(pair.substr(equals + 1), true);
      }
    }
    auto [status, answer] = respond(line[0], unescape(target.substr(0, mark), false), query,
                                    request.substr(end + 4, length));
    string reply = "HTTP/1.1 " + std::to_string(status) +
                   " Devon\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: " +
                   std::to_string(answer.size()) + "\r\nConnection: close\r\n\r\n" + answer;
    send(client, reply.data(), reply.size(), 0);
    close(client);
  }
}
