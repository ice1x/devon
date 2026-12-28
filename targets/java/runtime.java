// The Devon runtime for Java. Devon puts the code of a program below it.
// It has the same rules as devon-core and the Go runtime.
import com.sun.net.httpserver.HttpServer;
import java.io.FileDescriptor;
import java.io.FileOutputStream;
import java.io.PrintStream;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.math.BigInteger;
import java.net.InetSocketAddress;
import java.net.URLDecoder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.function.Supplier;

final class Main {
  static final long DAY = 86_400_000;
  static final PrintStream OUT = new PrintStream(new FileOutputStream(FileDescriptor.out), true, StandardCharsets.UTF_8);
  static final PrintStream ERR = new PrintStream(new FileOutputStream(FileDescriptor.err), true, StandardCharsets.UTF_8);

  // A fault of the program: its text is the error.
  static final class Fault extends RuntimeException {
    Fault(String message) {
      super(message);
    }
  }

  // Some, None, Ok and Err values.
  record Opt(String tag, Object value) {}

  record Money(Dec amount, String currency) {}

  record Date(long days) {}

  // A moment in milliseconds from 1970 UTC, shown at an offset in minutes.
  record DateTime(long millis, long offset) {}

  record Duration(long millis) {}

  record Tuple(List<Object> items) {}

  // A value of an Enum type: its case, by place, and the value.
  record Choice(int index, Object value) {}

  // Pairs of a key and a value, with the keys in order.
  record Dict(List<Object> keys, List<Object> values) {
    // The first place whose key is not less than this key.
    int place(Object key) {
      int at = 0;
      while (at < keys.size() && less(keys.get(at), key)) at++;
      return at;
    }

    boolean has(int at, Object key) {
      return at < keys.size() && !less(key, keys.get(at));
    }

    Dict put(Object key, Object value) {
      int at = place(key);
      List<Object> k = new ArrayList<>(keys), v = new ArrayList<>(values);
      if (has(at, key)) {
        v.set(at, value);
      } else {
        k.add(at, key);
        v.add(at, value);
      }
      return new Dict(k, v);
    }
  }

  // The data of Round and Div.
  record Round(int places, String mode) {}

  // The data of Param.
  record At(int depth, int index) {}

  interface Code {
    Object run(Frame e);
  }

  static String h(String hex) {
    byte[] bytes = new byte[hex.length() / 2];
    for (int i = 0; i < bytes.length; i++) bytes[i] = (byte) Integer.parseInt(hex.substring(2 * i, 2 * i + 2), 16);
    return new String(bytes, StandardCharsets.UTF_8);
  }

  // The name of a type with the types inside it, like "Option<Int>".
  static String ty(String name, String... inner) {
    if (name.equals("Tuple")) return "(" + String.join(", ", inner) + ")";
    return inner.length == 0 ? name : name + "<" + String.join(", ", inner) + ">";
  }

  static Opt opt(String tag, Object value) {
    return new Opt(tag, value);
  }

  static final Opt NONE = new Opt("None", null);

  static final BigInteger LIMIT = BigInteger.ONE.shiftLeft(127);

  static boolean fits128(BigInteger x) {
    return x.compareTo(LIMIT) < 0 && x.compareTo(LIMIT.negate()) >= 0;
  }

  static BigInteger ten(int power) {
    return BigInteger.TEN.pow(power);
  }

  // n / d as a whole number, rounded with mode.
  static BigInteger divide(BigInteger n, BigInteger d, String mode) {
    BigInteger[] parts = n.divideAndRemainder(d);
    BigInteger whole = parts[0], rest = parts[1].abs();
    int half = rest.compareTo(d.abs().subtract(rest));
    boolean up = true;
    if (mode.equals("down") || half < 0) up = false;
    else if (mode.equals("half_even") && half == 0) up = whole.testBit(0);
    if (up && (n.signum() < 0) == (d.signum() < 0)) return whole.add(BigInteger.ONE);
    if (up) return whole.subtract(BigInteger.ONE);
    return whole;
  }

  // The number units / 10^scale, with no zeros at the end of the fraction.
  record Dec(BigInteger units, int scale) {
    static Dec normal(BigInteger units, int scale) {
      while (scale > 0) {
        BigInteger[] parts = units.divideAndRemainder(BigInteger.TEN);
        if (parts[1].signum() != 0) break;
        units = parts[0];
        scale--;
      }
      return new Dec(units, scale);
    }

    // The number, or null if it does not fit.
    static Dec make(BigInteger units, int scale) {
      Dec number = normal(units, scale);
      return fits128(units) && number.scale <= 38 ? number : null;
    }

    BigInteger raised(int to) {
      if (to < scale || to - scale > 38) return null;
      BigInteger out = units.multiply(ten(to - scale));
      return fits128(out) ? out : null;
    }

    Dec add(Dec other, boolean sub) {
      int to = Math.max(scale, other.scale);
      BigInteger a = raised(to), b = other.raised(to);
      if (a == null || b == null) return null;
      BigInteger sum = sub ? a.subtract(b) : a.add(b);
      return fits128(sum) ? make(sum, to) : null;
    }

    Dec mul(Dec other) {
      BigInteger out = units.multiply(other.units);
      return fits128(out) ? make(out, scale + other.scale) : null;
    }

    int cmp(Dec other) {
      int to = Math.max(scale, other.scale);
      BigInteger a = raised(to), b = other.raised(to);
      // A number that does not fit is further from zero than the other.
      if (a == null) {
        a = units;
        b = BigInteger.ZERO;
      } else if (b == null) {
        a = BigInteger.ZERO;
        b = other.units;
      }
      return a.compareTo(b);
    }

    Dec round(int places, String mode) {
      if (scale <= places) return this;
      return normal(divide(units, ten(scale - places), mode), places);
    }

    // Both sides are made whole numbers first; null if one does not fit.
    Dec div(Dec other, int places, String mode) {
      int shift = places + other.scale - scale;
      if (shift > 38 || shift < -38) return null;
      BigInteger n = units.multiply(ten(Math.max(shift, 0)));
      BigInteger m = other.units.multiply(ten(Math.max(-shift, 0)));
      if (!fits128(n) || !fits128(m)) return null;
      return make(divide(n, m, mode), places);
    }

    @Override
    public String toString() {
      String text = units.abs().toString();
      if (text.length() < scale + 1) text = "0".repeat(scale + 1 - text.length()) + text;
      String sign = units.signum() < 0 ? "-" : "";
      if (scale == 0) return sign + text;
      return sign + text.substring(0, text.length() - scale) + "." + text.substring(text.length() - scale);
    }
  }

  static Dec dec(String units, int scale) {
    return new Dec(new BigInteger(units), scale);
  }

  static boolean onlyDigits(String text, boolean many) {
    if (many && text.isEmpty()) return false;
    return text.chars().allMatch(c -> c >= '0' && c <= '9');
  }

  static Dec parseDec(String text) {
    String number = text.startsWith("-") ? text.substring(1) : text;
    int point = number.indexOf('.');
    String whole = point < 0 ? number : number.substring(0, point);
    String fraction = point < 0 ? "" : number.substring(point + 1);
    if (!onlyDigits(whole, true) || !onlyDigits(fraction, false) || (point >= 0 && fraction.isEmpty())
        || fraction.length() > 255) {
      return null;
    }
    BigInteger units = new BigInteger(whole + fraction);
    if (units.compareTo(LIMIT) >= 0) return null;
    return Dec.make(number.equals(text) ? units : units.negate(), fraction.length());
  }

  static long toDays(long year, long month, long day) {
    if (month <= 2) year--;
    long era = Math.floorDiv(year, 400), inEra = Math.floorMod(year, 400);
    long shifted = month > 2 ? month - 3 : month + 9;
    long inYear = (153 * shifted + 2) / 5 + day - 1;
    return era * 146_097 + inEra * 365 + inEra / 4 - inEra / 100 + inYear - 719_468;
  }

  // The year, month and day.
  static long[] fromDays(long days) {
    days += 719_468;
    long era = Math.floorDiv(days, 146_097), inEra = Math.floorMod(days, 146_097);
    long year = (inEra - inEra / 1460 + inEra / 36_524 - inEra / 146_096) / 365;
    long inYear = inEra - (365 * year + year / 4 - year / 100);
    long part = (5 * inYear + 2) / 153;
    long month = part < 10 ? part + 3 : part - 9;
    if (month <= 2) year++;
    return new long[] {year + era * 400, month, inYear - (153 * part + 2) / 5 + 1};
  }

  static boolean goodDate(long days) {
    return toDays(1, 1, 1) <= days && days <= toDays(9999, 12, 31);
  }

  // A day the month does not have becomes its last day.
  static Date plusMonths(Date date, long months) {
    long[] parts = fromDays(date.days);
    long all;
    try {
      all = Math.addExact(parts[0] * 12 + parts[1] - 1, months);
    } catch (ArithmeticException error) {
      return null;
    }
    long y = Math.floorDiv(all, 12), m = Math.floorMod(all, 12) + 1;
    if (y < 1 || y > 9999) return null;
    long next = m == 12 ? toDays(y + 1, 1, 1) : toDays(y, m + 1, 1);
    long days = toDays(y, m, Math.min(parts[2], next - toDays(y, m, 1)));
    return goodDate(days) ? new Date(days) : null;
  }

  static String showDate(long days) {
    long[] parts = fromDays(days);
    return String.format("%04d-%02d-%02d", parts[0], parts[1], parts[2]);
  }

  static DateTime moment(long millis, long offset) {
    long local;
    try {
      local = Math.addExact(millis, offset * 60_000);
    } catch (ArithmeticException error) {
      return null;
    }
    if (offset <= -24 * 60 || offset >= 24 * 60 || !goodDate(Math.floorDiv(local, DAY))) return null;
    return new DateTime(millis, offset);
  }

  static String showDateTime(DateTime d) {
    long local = d.millis + d.offset * 60_000;
    long inDay = Math.floorMod(local, DAY), seconds = inDay / 1000, millis = inDay % 1000;
    String text = String.format("%sT%02d:%02d:%02d", showDate(Math.floorDiv(local, DAY)), seconds / 3600,
        seconds / 60 % 60, seconds % 60);
    if (millis != 0) text += String.format(".%03d", millis);
    long offset = Math.abs(d.offset);
    return text + String.format("%s%02d:%02d", d.offset < 0 ? "-" : "+", offset / 60, offset % 60);
  }

  // A whole number written with exactly these characters, or -1.
  static long digits(String text, int start, int end) {
    if (end > text.length() || !onlyDigits(text.substring(start, end), true)) return -1;
    return Long.parseLong(text.substring(start, end));
  }

  static Date parseDate(String text) {
    long year = digits(text, 0, 4), month = digits(text, 5, 7), day = digits(text, 8, 10);
    if (year < 0 || month < 0 || day < 0 || text.length() != 10 || text.charAt(4) != '-' || text.charAt(7) != '-') {
      return null;
    }
    long days = toDays(year, month, day);
    long[] parts = fromDays(days);
    if (parts[0] != year || parts[1] != month || parts[2] != day || !goodDate(days)) return null;
    return new Date(days);
  }

  static DateTime parseDateTime(String text) {
    if (text.length() < 20) return null;
    Date date = parseDate(text.substring(0, 10));
    long hour = digits(text, 11, 13), minute = digits(text, 14, 16), second = digits(text, 17, 19);
    if (date == null || hour < 0 || minute < 0 || second < 0) return null;
    boolean marks = text.charAt(10) == 'T' && text.charAt(13) == ':' && text.charAt(16) == ':';
    long millis = 0;
    String zone = text.substring(19);
    if (text.charAt(19) == '.') {
      millis = digits(text, 20, 23);
      if (millis < 0) return null;
      zone = text.substring(23);
    }
    long offset = 0;
    if (zone.isEmpty()) return null;
    if (!zone.equals("Z")) {
      long hours = digits(zone, 1, 3), minutes = digits(zone, 4, 6);
      boolean good = zone.length() == 6 && zone.charAt(3) == ':' && (zone.charAt(0) == '+' || zone.charAt(0) == '-');
      if (hours < 0 || minutes < 0 || !good || minutes >= 60) return null;
      offset = hours * 60 + minutes;
      if (zone.charAt(0) == '-') offset = -offset;
    }
    if (!marks || hour >= 24 || minute >= 60 || second >= 60) return null;
    long local = date.days * DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis;
    return moment(local - offset * 60_000, offset);
  }

  static Duration parseDuration(String text) {
    if (!text.endsWith("s")) return null;
    Dec seconds = parseDec(text.substring(0, text.length() - 1));
    if (seconds == null) return null;
    BigInteger millis = seconds.raised(3);
    if (millis == null || millis.bitLength() > 63) return null;
    return new Duration(millis.longValue());
  }

  // The arguments of one call, the frame of the function around it, and
  // the function that made it, for Self.
  static final class Frame {
    final Object[] args;
    final Frame outer;
    final Map<Site, Object> cache = new HashMap<>();
    final Fn me;

    Frame(Object[] args, Frame outer, Fn me) {
      this.args = args;
      this.outer = outer;
      this.me = me;
    }
  }

  // How many calls can be inside each other, as in the interpreter.
  static final int DEEP = 1000;
  static int calls = 0;

  static Frame frame(Frame env, int depth) {
    for (; depth > 0; depth--) env = env.outer;
    return env;
  }

  static final class Fn {
    final Site site;
    final Code code;
    final Frame env;

    Fn(Site site, Code code, Frame env) {
      this.site = site;
      this.code = code;
      this.env = env;
    }

    Object call(Object... args) {
      if (calls >= DEEP) throw site.fail("the calls go too deep");
      calls++;
      try {
        return code.run(new Frame(args, env, this));
      } finally {
        calls--;
      }
    }
  }

  // The text form of a value, the same as in the interpreter.
  static String text(Object value) {
    if (value instanceof Fn fn) return "fn " + fn.site.hash;
    if (value instanceof Opt o) return o.tag.equals("None") ? "None" : o.tag + "(" + inner(o.value) + ")";
    if (value instanceof Money m) return m.amount + " " + m.currency;
    if (value instanceof Date d) return showDate(d.days);
    if (value instanceof DateTime d) return showDateTime(d);
    if (value instanceof Duration d) return Dec.normal(BigInteger.valueOf(d.millis), 3) + "s";
    if (value instanceof List<?> list) return "[" + texts(list) + "]";
    if (value instanceof Tuple t) return "(" + texts(t.items) + ")";
    if (value instanceof Choice c) return c.index + "(" + inner(c.value) + ")";
    if (value instanceof Dict d) {
      List<String> parts = new ArrayList<>();
      for (int at = 0; at < d.keys.size(); at++) parts.add(inner(d.keys.get(at)) + ": " + inner(d.values.get(at)));
      return "{" + String.join(", ", parts) + "}";
    }
    return String.valueOf(value);
  }

  static String texts(List<?> items) {
    List<String> parts = new ArrayList<>();
    for (Object item : items) parts.add(inner(item));
    return String.join(", ", parts);
  }

  // A value inside another one: text is quoted, so it can be read back.
  static String inner(Object value) {
    if (!(value instanceof String s)) return text(value);
    return "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\"";
  }

  static boolean equal(Object a, Object b) {
    if (a instanceof Opt x) {
      Opt y = (Opt) b;
      return x.tag.equals(y.tag) && (x.tag.equals("None") || equal(x.value, y.value));
    }
    if (a instanceof Fn x) return x.site == ((Fn) b).site && x.env == ((Fn) b).env;
    if (a instanceof Money x) return x.currency.equals(((Money) b).currency) && equal(x.amount, ((Money) b).amount);
    if (a instanceof Tuple x) return equal(x.items, ((Tuple) b).items);
    if (a instanceof Choice x) return x.index == ((Choice) b).index && equal(x.value, ((Choice) b).value);
    if (a instanceof Dict x) return equal(x.keys, ((Dict) b).keys) && equal(x.values, ((Dict) b).values);
    if (a instanceof List<?> x) {
      List<?> y = (List<?>) b;
      if (x.size() != y.size()) return false;
      for (int at = 0; at < x.size(); at++) if (!equal(x.get(at), y.get(at))) return false;
      return true;
    }
    return a.equals(b);
  }

  // Texts are compared by code points, as UTF-8 bytes are.
  static int compareText(String a, String b) {
    int[] x = a.codePoints().toArray(), y = b.codePoints().toArray();
    for (int at = 0; at < Math.min(x.length, y.length); at++) if (x[at] != y[at]) return Integer.compare(x[at], y[at]);
    return Integer.compare(x.length, y.length);
  }

  static boolean less(Object a, Object b) {
    if (a instanceof Money x) return x.amount.cmp(((Money) b).amount) < 0;
    if (a instanceof Dec x) return x.cmp((Dec) b) < 0;
    if (a instanceof Date x) return x.days < ((Date) b).days;
    if (a instanceof DateTime x) return x.millis < ((DateTime) b).millis;
    if (a instanceof Duration x) return x.millis < ((Duration) b).millis;
    if (a instanceof String x) return compareText(x, (String) b) < 0;
    return (Long) a < (Long) b;
  }

  // The result, or null if it does not fit in its type. a + b, or a - b.
  static Object add(Object a, Object b, boolean sub) {
    try {
      if (a instanceof Money x) {
        Dec amount = x.amount.add(((Money) b).amount, sub);
        return amount == null ? null : new Money(amount, x.currency);
      }
      if (a instanceof Date x) {
        if (b instanceof Date y) return x.days - y.days;
        long days = sub ? Math.subtractExact(x.days, (Long) b) : Math.addExact(x.days, (Long) b);
        return goodDate(days) ? new Date(days) : null;
      }
      if (a instanceof DateTime x) {
        if (b instanceof DateTime y) return new Duration(x.millis - y.millis);
        long by = ((Duration) b).millis;
        return moment(sub ? Math.subtractExact(x.millis, by) : Math.addExact(x.millis, by), x.offset);
      }
      if (a instanceof Duration x) {
        long by = ((Duration) b).millis;
        return new Duration(sub ? Math.subtractExact(x.millis, by) : Math.addExact(x.millis, by));
      }
      if (a instanceof Dec x) return x.add((Dec) b, sub);
      if (a instanceof String x) return x + b;
      return sub ? Math.subtractExact((Long) a, (Long) b) : Math.addExact((Long) a, (Long) b);
    } catch (ArithmeticException error) {
      return null;
    }
  }

  static Object div(Object a, Object b, Round r) {
    if (a instanceof Money x) {
      Dec amount = x.amount.div((Dec) b, r.places, r.mode);
      return amount == null ? null : new Money(amount, x.currency);
    }
    if (a instanceof Dec x) return x.div((Dec) b, r.places, r.mode);
    BigInteger whole = divide(BigInteger.valueOf((Long) a), BigInteger.valueOf((Long) b), r.mode);
    return whole.bitLength() > 63 ? null : whole.longValue();
  }

  static Object mul(Object a, Object b) {
    if (a instanceof Money x) {
      Dec amount = x.amount.mul((Dec) b);
      return amount == null ? null : new Money(amount, x.currency);
    }
    if (a instanceof Dec x) return x.mul((Dec) b);
    try {
      return Math.multiplyExact((Long) a, (Long) b);
    } catch (ArithmeticException error) {
      return null;
    }
  }

  // A value of a type from its text form, or null.
  static Object parse(Object type, String value) {
    switch ((String) type) {
      case "Text":
        return value;
      case "Bool":
        return value.equals("true") ? Boolean.TRUE : value.equals("false") ? Boolean.FALSE : null;
      case "Int":
        String digits = value.startsWith("-") || value.startsWith("+") ? value.substring(1) : value;
        if (!onlyDigits(digits, true)) return null;
        try {
          return Long.parseLong(value);
        } catch (NumberFormatException error) {
          return null;
        }
      case "Decimal":
        return parseDec(value);
      case "Money":
        int space = value.indexOf(' ');
        if (space < 0) return null;
        String currency = value.substring(space + 1);
        Dec amount = parseDec(value.substring(0, space));
        boolean code = currency.length() == 3 && currency.chars().allMatch(c -> c >= 'A' && c <= 'Z');
        return amount != null && code ? new Money(amount, currency) : null;
      case "Date":
        return parseDate(value);
      case "DateTime":
        return parseDateTime(value);
      case "Duration":
        return parseDuration(value);
      default:
        String name = (String) type;
        if (name.indexOf('<') < 0 && name.indexOf('(') < 0) return null;
        Got got = inside(name, value, 0);
        return got != null && got.at == value.length() ? got.value : null;
    }
  }

  record Got(Object value, int at) {}

  record Items(List<Object> values, int at) {}

  // The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
  static List<String> typeArgs(String type) {
    int open = Math.min(type.indexOf('<') < 0 ? type.length() : type.indexOf('<'), type.indexOf('(') < 0 ? type.length() : type.indexOf('('));
    String inner = type.substring(open + 1, type.length() - 1);
    List<String> out = new ArrayList<>();
    int depth = 0, start = 0;
    for (int i = 0; i <= inner.length(); i++) {
      char c = i < inner.length() ? inner.charAt(i) : ',';
      if (c == '<' || c == '(') depth++;
      if (c == '>' || c == ')') depth--;
      if (c == ',' && depth == 0) {
        if (i > start) out.add(inner.substring(start, i));
        start = i + 2;
      }
    }
    return out;
  }

  // `tag(value)`, as in Some(5).
  static Got wrapped(String tag, String type, String s, int at) {
    if (!s.startsWith(tag + "(", at)) return null;
    Got got = inside(type, s, at + tag.length() + 1);
    if (got == null || !s.startsWith(")", got.at)) return null;
    return new Got(opt(tag, got.value), got.at + 1);
  }

  // Values between `open` and `close`, with ", " between them.
  static Items itemsIn(String s, int at, char open, char close, List<String> types, boolean list) {
    if (at >= s.length() || s.charAt(at) != open) return null;
    List<Object> values = new ArrayList<>();
    for (at++; !(at < s.length() && s.charAt(at) == close); ) {
      if (!values.isEmpty()) {
        if (!s.startsWith(", ", at)) return null;
        at += 2;
      }
      int n = list ? 0 : values.size();
      if (n >= types.size()) return null;
      Got got = inside(types.get(n), s, at);
      if (got == null) return null;
      values.add(got.value);
      at = got.at;
    }
    return new Items(values, at + 1);
  }

  // A value inside a compound text form and where it ends. Text is
  // quoted. Other simple values end before ",", ")", "]", "}" or, but
  // for DateTime, ":".
  static Got inside(String type, String s, int at) {
    if (type.equals("Text")) {
      if (at >= s.length() || s.charAt(at) != '"') return null;
      StringBuilder word = new StringBuilder();
      for (at++; at < s.length(); at++) {
        char c = s.charAt(at);
        if (c == '"') return new Got(word.toString(), at + 1);
        if (c == '\\') {
          if (++at == s.length() || (s.charAt(at) != '"' && s.charAt(at) != '\\')) return null;
          c = s.charAt(at);
        }
        word.append(c);
      }
      return null;
    }
    if (type.indexOf('<') < 0 && type.indexOf('(') < 0) {
      int end = at;
      String stops = type.equals("DateTime") ? ",)]}" : ",)]}:";
      while (end < s.length() && stops.indexOf(s.charAt(end)) < 0) end++;
      Object got = parse(type, s.substring(at, end));
      return got == null ? null : new Got(got, end);
    }
    List<String> types = typeArgs(type);
    if (type.startsWith("(")) {
      Items got = itemsIn(s, at, '(', ')', types, false);
      if (got == null || got.values.size() != types.size()) return null;
      return new Got(new Tuple(got.values), got.at);
    }
    if (type.startsWith("Option<")) {
      if (s.startsWith("None", at)) return new Got(NONE, at + 4);
      return wrapped("Some", types.get(0), s, at);
    }
    if (type.startsWith("Result<")) {
      Got got = wrapped("Ok", types.get(0), s, at);
      return got != null ? got : wrapped("Err", types.get(1), s, at);
    }
    if (type.startsWith("Map<")) return pairs(types.get(0), types.get(1), s, at);
    if (type.startsWith("Enum<")) {
      // A case: its place, then its value in brackets: 1("a").
      int end = s.indexOf('(', at);
      String number = end < 0 ? "" : s.substring(at, end);
      if (!number.matches("0|[1-9][0-9]{0,8}") || Integer.parseInt(number) >= types.size()) return null;
      int index = Integer.parseInt(number);
      Got got = wrapped("", types.get(index), s, end);
      return got == null ? null : new Got(new Choice(index, ((Opt) got.value).value), got.at);
    }
    Items got = itemsIn(s, at, '[', ']', types, true);
    return got == null ? null : new Got(got.values, got.at);
  }

  // `{key: value, ...}`, with each key once and in order.
  static Got pairs(String keyType, String valueType, String s, int at) {
    if (at >= s.length() || s.charAt(at) != '{') return null;
    Dict d = new Dict(new ArrayList<>(), new ArrayList<>());
    for (at++; !(at < s.length() && s.charAt(at) == '}'); ) {
      if (!d.keys.isEmpty()) {
        if (!s.startsWith(", ", at)) return null;
        at += 2;
      }
      Got key = inside(keyType, s, at);
      if (key == null || !s.startsWith(": ", key.at)) return null;
      Got value = inside(valueType, s, key.at + 2);
      if (value == null || (!d.keys.isEmpty() && !less(d.keys.get(d.keys.size() - 1), key.value))) return null;
      d.keys.add(key.value);
      d.values.add(value.value);
      at = value.at;
    }
    return new Got(d, at + 1);
  }

  static Object read(Object type, String value) {
    Object got = parse(type, value);
    if (got == null) throw new Fault("argument \"" + value + "\" is not a value of type " + type);
    return got;
  }

  // The Unicode code points of a text, each as its own text.
  static List<Object> chars(String text) {
    List<Object> out = new ArrayList<>();
    text.codePoints().forEach(c -> out.add(new String(Character.toChars(c))));
    return out;
  }

  // A node inside the code.
  static final class Site {
    final String kind, hash;
    final Object data;
    Object kept;
    boolean done;

    Site(String kind, String hash, Object data) {
      this.kind = kind;
      this.hash = hash;
      this.data = data;
    }

    Fault fail(String message) {
      return new Fault(kind + " " + hash + ": " + message);
    }

    Object strict(Object[] inputs) {
      switch (kind) {
        case "Int":
        case "Bool":
        case "Text":
        case "Decimal":
        case "Date":
        case "DateTime":
        case "Duration":
          return data;
        case "None":
          return NONE;
        case "Some":
        case "Ok":
        case "Err":
          return opt(kind, inputs[0]);
        case "Money":
          return new Money((Dec) inputs[0], (String) data);
        case "Not":
          return !(Boolean) inputs[0];
        case "List":
          return List.of(inputs);
        case "Tuple":
          return new Tuple(List.of(inputs));
        case "Case":
          return new Choice((Integer) data, inputs[0]);
        case "ToDecimal":
          return new Dec(BigInteger.valueOf((Long) inputs[0]), 0);
        case "ToInt":
          Dec number = (Dec) inputs[0];
          if (number.scale > 0) throw fail("the number is not whole");
          if (number.units.bitLength() > 63) throw fail("the result does not fit in its type");
          return number.units.longValue();
        case "Amount":
          return ((Money) inputs[0]).amount;
        case "Currency":
          return ((Money) inputs[0]).currency;
        case "Field":
          return ((Tuple) inputs[0]).items.get((Integer) data);
        case "Map":
          return new Dict(List.of(), List.of());
        case "Put":
          return ((Dict) inputs[0]).put(inputs[1], inputs[2]);
        case "Lookup": {
          Dict d = (Dict) inputs[0];
          int at = d.place(inputs[1]);
          return d.has(at, inputs[1]) ? opt("Some", d.values.get(at)) : NONE;
        }
        case "Keys":
          return new ArrayList<>(((Dict) inputs[0]).keys);
        case "Sort":
          List<Object> sorted = new ArrayList<>((List<?>) inputs[0]);
          for (Object item : sorted)
            if (item instanceof Money m && !m.currency.equals(((Money) sorted.get(0)).currency))
              throw fail("the two amounts have different currencies");
          sorted.sort((a, b) -> less(a, b) ? -1 : less(b, a) ? 1 : 0);
          return sorted;
        case "Size":
          return (long) ((List<?>) inputs[0]).size();
        case "Get":
          List<?> items = (List<?>) inputs[0];
          long at = (Long) inputs[1];
          return at < 0 || at >= items.size() ? NONE : opt("Some", items.get((int) at));
        case "Append":
          List<Object> longer = new ArrayList<>((List<?>) inputs[0]);
          longer.add(inputs[1]);
          return longer;
        case "Split":
          String word = (String) inputs[0], by = (String) inputs[1];
          if (by.isEmpty()) return chars(word);
          List<Object> parts = new ArrayList<>();
          int from = 0;
          for (int found; (found = word.indexOf(by, from)) >= 0; from = found + by.length()) {
            parts.add(word.substring(from, found));
          }
          parts.add(word.substring(from));
          return parts;
        case "Join":
          List<String> texts = new ArrayList<>();
          for (Object part : (List<?>) inputs[0]) texts.add((String) part);
          return String.join((String) inputs[1], texts);
        case "Show":
          return text(inputs[0]);
        case "Parse":
          Object got = parse(data, (String) inputs[0]);
          return got == null ? NONE : opt("Some", got);
        case "Length":
          return (long) ((String) inputs[0]).codePointCount(0, ((String) inputs[0]).length());
        case "Contains":
          return ((String) inputs[0]).contains((String) inputs[1]);
        case "Slice":
          List<Object> all = chars((String) inputs[0]);
          long size = all.size();
          long start = Math.min(Math.max((Long) inputs[1], 0), size);
          long end = Math.min(Math.max((Long) inputs[2], start), size);
          StringBuilder out = new StringBuilder();
          for (long i = start; i < end; i++) out.append(all.get((int) i));
          return out.toString();
        case "DateOf":
          DateTime m = (DateTime) inputs[0];
          return new Date(Math.floorDiv(m.millis + m.offset * 60_000, DAY));
        case "Weekday":
          return Math.floorMod(((Date) inputs[0]).days + 3, 7L) + 1;
        case "Year":
          return fromDays(((Date) inputs[0]).days)[0];
        case "Month":
          return fromDays(((Date) inputs[0]).days)[1];
        case "Day":
          return fromDays(((Date) inputs[0]).days)[2];
        case "Round":
          Round round = (Round) data;
          if (inputs[0] instanceof Money money) {
            return new Money(money.amount.round(round.places, round.mode), money.currency);
          }
          return ((Dec) inputs[0]).round(round.places, round.mode);
        default:
          break;
      }
      Object a = inputs[0], b = inputs[1];
      if (kind.equals("Equal")) return equal(a, b);
      if (b instanceof Money y && !((Money) a).currency.equals(y.currency)) {
        throw fail("the two amounts have different currencies");
      }
      if (kind.equals("Less")) return less(a, b);
      boolean zero = b instanceof Long n && n == 0 || b instanceof Dec d && d.units.signum() == 0;
      if (kind.equals("Div") && zero) throw fail("division by zero");
      Object result;
      if (kind.equals("Div")) result = div(a, b, (Round) data);
      else if (kind.equals("Mul")) result = mul(a, b);
      else if (kind.equals("AddMonths")) result = plusMonths((Date) a, (Long) b);
      else result = add(a, b, kind.equals("Sub"));
      if (result == null) throw fail("the result does not fit in its type");
      return result;
    }

    boolean truth(Object value) {
      return (Boolean) value;
    }

    Object param(Frame env) {
      At at = (At) data;
      return frame(env, at.depth).args[at.index];
    }

    // Self: the function value that made the frame at this depth.
    Object me(Frame env) {
      return frame(env, ((At) data).depth).me;
    }

    Object function(Code code, Frame env) {
      return new Fn(this, code, env);
    }

    Object call(Object function, Object[] args) {
      return ((Fn) function).call(args);
    }

    // Match: only the branch of the case that happened runs.
    Object pick(Object value, Supplier<Object> first, Supplier<Object> second) {
      Opt option = (Opt) value;
      if (option.tag.equals("None")) return second.get();
      boolean yes = option.tag.equals("Some") || option.tag.equals("Ok");
      return ((Fn) (yes ? first : second).get()).call(option.value);
    }

    // Switch: only the function of the case runs.
    Object choose(Object value, Code[] branches, Frame e) {
      Choice c = (Choice) value;
      return ((Fn) branches[c.index].run(e)).call(c.value);
    }

    // Loop: the body gets the value so far and the step, from 0.
    Object repeat(Object count, Object value, Object body) {
      for (long step = 0; step < (Long) count; step++) value = ((Fn) body).call(value, step);
      return value;
    }

    // Fold: the body gets the value so far and each item.
    Object fold(Object items, Object value, Object body) {
      for (Object item : (List<?>) items) value = ((Fn) body).call(value, item);
      return value;
    }

    // Keep one result for each frame at this depth.
    Object framed(Frame env, int depth, Supplier<Object> run) {
      Map<Site, Object> cache = frame(env, depth).cache;
      if (cache.containsKey(this)) return cache.get(this);
      Object value = run.get();
      cache.put(this, value);
      return value;
    }

    // Keep one result for the whole run.
    Object once(Supplier<Object> run) {
      if (!done) {
        kept = run.get();
        done = true;
      }
      return kept;
    }

    Object unbound() {
      throw fail("an external node needs a binding to run");
    }

    // An external node bound to a public static Java method `Class:name`.
    // Java values are changed and checked on every call, as in Python.
    Object bound(String function, Object result) {
      int mark = Math.max(function.lastIndexOf(':'), function.lastIndexOf('.'));
      String owner = function.substring(0, Math.max(mark, 0)), name = function.substring(mark + 1);
      List<Method> methods = new ArrayList<>();
      for (String path : new String[] {owner, "java.lang." + owner}) {
        try {
          for (Method method : Class.forName(path).getMethods()) {
            if (method.getName().equals(name) && Modifier.isStatic(method.getModifiers())) methods.add(method);
          }
          break;
        } catch (ClassNotFoundException error) {
          continue;
        }
      }
      if (methods.isEmpty()) throw fail("java has no function " + function);
      return new Fn(this, e -> {
        for (Method method : methods) {
          Object[] args = take(method, e.args);
          if (args == null) continue;
          try {
            return give(method.invoke(null, args), result);
          } catch (InvocationTargetException error) {
            String message = String.valueOf(error.getCause().getMessage());
            if (((String) result).startsWith("Result<") && ((String) result).endsWith(", Text>")) {
              return opt("Err", message);
            }
            throw fail("the bound function failed: " + message);
          } catch (IllegalAccessException error) {
            throw fail("the bound function failed: " + error.getMessage());
          }
        }
        throw fail("the bound function takes other values than " + texts(List.of(e.args)));
      }, null);
    }

    // The arguments as values of the method, or null if they do not fit.
    Object[] take(Method method, Object[] args) {
      Class<?>[] types = method.getParameterTypes();
      if (types.length != args.length) return null;
      Object[] out = new Object[args.length];
      for (int i = 0; i < args.length; i++) {
        Object value = args[i] instanceof Opt o ? o.value : args[i];
        Class<?> type = types[i];
        if (value == null && !type.isPrimitive()) out[i] = null;
        else if (value instanceof Long n && (type == long.class || type == Long.class)) out[i] = n;
        else if (value instanceof Long n && (type == int.class || type == Integer.class) && n == n.intValue()) {
          out[i] = n.intValue();
        } else if (value instanceof Boolean b && (type == boolean.class || type == Boolean.class)) out[i] = b;
        else if (value instanceof String s && type.isAssignableFrom(String.class)) out[i] = s;
        else return null;
      }
      return out;
    }

    // A Java value as a value of type `type`. null and an empty Optional
    // are None.
    Object give(Object value, Object type) {
      String name = (String) type;
      if (name.startsWith("Result<")) return opt("Ok", give(value, name.substring(7, name.lastIndexOf(", "))));
      if (name.startsWith("Option<")) {
        if (value instanceof Optional<?> o) value = o.orElse(null);
        return value == null ? NONE : opt("Some", give(value, name.substring(7, name.length() - 1)));
      }
      if (name.equals("Int") && (value instanceof Long || value instanceof Integer || value instanceof Short
          || value instanceof Byte)) {
        return ((Number) value).longValue();
      }
      if (name.equals("Text") && value instanceof String) return value;
      if (name.equals("Bool") && value instanceof Boolean) return value;
      String shown = value instanceof String ? "\"" + value + "\"" : String.valueOf(value);
      throw fail("the bound function gave " + shown + ", which is not a value of type " + name);
    }
  }

  // Read the arguments by the types of the parameters, run, give the text.
  static String run(Object[] params, Code program, String[] args) {
    Object[] values = new Object[params.length];
    for (int i = 0; i < params.length; i++) values[i] = read(params[i], args[i]);
    Object value = program.run(null);
    if (value instanceof Fn fn) value = fn.call(values);
    return text(value);
  }

  static void start(Object[] params, Code program, String[] args) {
    try {
      OUT.println(run(params, program, args));
    } catch (Fault error) {
      ERR.println(error.getMessage());
      System.exit(1);
    }
  }

  // One case of the test kit. Each is its own class, so no method of
  // the kit is too big for Java.
  abstract static class Case {
    Object[] params, args;
    Code program;

    abstract void define();

    void set(Object[] params, Code program, Object[] args) {
      this.params = params;
      this.program = program;
      this.args = args;
    }
  }

  // The test kit: one line for each case, a result or an error, with a
  // back slash and a new line written as two characters.
  static void check(Case[] cases) {
    for (Case c : cases) {
      c.define();
      String[] args = new String[c.args.length];
      for (int i = 0; i < args.length; i++) args[i] = (String) c.args[i];
      String line;
      try {
        line = run(c.params, c.program, args);
      } catch (Fault error) {
        line = "error: " + error.getMessage();
      }
      OUT.println(line.replace("\\", "\\\\").replace("\n", "\\n"));
    }
  }

  record Route(String method, String path, Object[] keys, boolean body, Code handler, Object[] params) {}

  static Route[] ROUTES;

  // Answer one web request: the status and the text.
  static Object[] respond(String method, String path, Map<String, String> query, String body) {
    for (Route route : ROUTES) {
      String[] parts = route.path.split("/", -1), got = path.split("/", -1);
      boolean fits = parts.length == got.length;
      for (int i = 0; fits && i < parts.length; i++) {
        fits = (parts[i].equals("{}") && !got[i].isEmpty()) || parts[i].equals(got[i]);
      }
      if (!route.method.equals(method) || !fits) continue;
      List<String> values = new ArrayList<>();
      for (int i = 0; i < parts.length; i++) if (parts[i].equals("{}")) values.add(got[i]);
      for (Object key : route.keys) {
        if (!query.containsKey(key)) return new Object[] {400, "the query value \"" + key + "\" is missing"};
        values.add(query.get(key));
      }
      if (route.body) values.add(body);
      // A value that cannot be read is a 400; a program error is a 500.
      int status = 400;
      try {
        Object[] args = new Object[values.size()];
        for (int i = 0; i < args.length; i++) args[i] = read(route.params[i], values.get(i));
        status = 500;
        Object value = ((Fn) route.handler.run(null)).call(args);
        status = 200;
        // Nothing is a 404; an error value is a 400.
        if (value instanceof Opt option) {
          if (option.tag.equals("None")) return new Object[] {404, "not found"};
          if (option.tag.equals("Err")) status = 400;
          value = option.value;
        }
        return new Object[] {status, text(value)};
      } catch (Fault error) {
        return new Object[] {status, error.getMessage()};
      }
    }
    return new Object[] {404, "no route for " + method + " " + path};
  }

  // A small server for this machine only.
  static void serve(String port) throws Exception {
    HttpServer server = HttpServer.create(new InetSocketAddress("127.0.0.1", Integer.parseInt(port)), 0);
    server.createContext("/", exchange -> {
      Map<String, String> query = new HashMap<>();
      String raw = exchange.getRequestURI().getRawQuery();
      for (String pair : raw == null ? new String[0] : raw.split("&")) {
        String[] parts = pair.split("=", 2);
        String key = URLDecoder.decode(parts[0], StandardCharsets.UTF_8);
        query.putIfAbsent(key, parts.length > 1 ? URLDecoder.decode(parts[1], StandardCharsets.UTF_8) : "");
      }
      String body = new String(exchange.getRequestBody().readAllBytes(), StandardCharsets.UTF_8);
      Object[] answer = respond(exchange.getRequestMethod(), exchange.getRequestURI().getPath(), query, body);
      byte[] bytes = ((String) answer[1]).getBytes(StandardCharsets.UTF_8);
      exchange.getResponseHeaders().set("Content-Type", "text/plain; charset=utf-8");
      exchange.sendResponseHeaders((Integer) answer[0], bytes.length == 0 ? -1 : bytes.length);
      exchange.getResponseBody().write(bytes);
      exchange.close();
    });
    server.start();
    OUT.println("listening on http://127.0.0.1:" + server.getAddress().getPort());
  }
