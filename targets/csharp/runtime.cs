// The Devon runtime for C#. Devon puts the code of a program below it.
// It has the same rules as devon-core and the Go runtime.
using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Reflection;
using System.Text;
using System.Text.RegularExpressions;

static class Devon
{
    const long DAY = 86_400_000;

    // Numbers are written the same way in every culture.
    static Devon() => CultureInfo.DefaultThreadCurrentCulture = CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;

    // A fault of the program: its text is the error.
    sealed class Fault(string message) : Exception(message);

    // Some, None, Ok and Err values.
    sealed record Opt(string Tag, object? Value);

    sealed record Money(Dec Amount, string Currency);

    sealed record Date(long Days);

    // A moment in milliseconds from 1970 UTC, shown at an offset in minutes.
    sealed record DateTime(long Millis, long Offset);

    sealed record Duration(long Millis);

    sealed record Tuple(List<object> Items);

    // A value of an Enum type: its case, by place, and the value.
    sealed record Choice(int Index, object Value);

    // Pairs of a key and a value, with the keys in order.
    sealed record Dict(List<object> Keys, List<object> Values)
    {
        // The first place whose key is not less than this key.
        public int Place(object key)
        {
            int at = 0;
            while (at < Keys.Count && Less(Keys[at], key)) at++;
            return at;
        }

        public bool Has(int at, object key) => at < Keys.Count && !Less(key, Keys[at]);

        public Dict Put(object key, object value)
        {
            int at = Place(key);
            List<object> keys = [.. Keys], values = [.. Values];
            if (Has(at, key)) values[at] = value;
            else
            {
                keys.Insert(at, key);
                values.Insert(at, value);
            }
            return new Dict(keys, values);
        }
    }

    // The data of Round and Div.
    sealed record Round(int Places, string Mode);

    // The data of Param.
    sealed record At(int Depth, int Index);

    delegate object Code(Frame? e);

    static readonly Opt NONE = new("None", null);

    static string h(string hex) => Encoding.UTF8.GetString(Convert.FromHexString(hex));

    // The name of a type with the types inside it, like "Option<Int>".
    static string ty(string name, params string[] inner) =>
        name == "Tuple" ? "(" + string.Join(", ", inner) + ")"
        : inner.Length == 0 ? name : name + "<" + string.Join(", ", inner) + ">";

    static long FloorDiv(long a, long b)
    {
        long q = a / b;
        return a % b != 0 && (a < 0) != (b < 0) ? q - 1 : q;
    }

    static long FloorMod(long a, long b) => ((a % b) + b) % b;

    static Int128 Ten(int power)
    {
        Int128 out_ = 1;
        for (int i = 0; i < power; i++) out_ = checked(out_ * 10);
        return out_;
    }

    // n / d as a whole number, rounded with mode.
    static Int128 Divide(Int128 n, Int128 d, string mode)
    {
        Int128 whole = checked(n / d), rest = Int128.Abs(n % d);
        UInt128 r = (UInt128)rest, all = d < 0 ? (UInt128)0 - (UInt128)d : (UInt128)d;
        int half = r.CompareTo(all - r);
        bool up = true;
        if (mode == "down" || half < 0) up = false;
        else if (mode == "half_even" && half == 0) up = (whole & 1) != 0;
        if (up && (n < 0) == (d < 0)) return checked(whole + 1);
        if (up) return checked(whole - 1);
        return whole;
    }

    // The number units / 10^scale, with no zeros at the end of the fraction.
    sealed record Dec(Int128 Units, int Scale)
    {
        public static Dec Normal(Int128 units, int scale)
        {
            while (scale > 0 && units % 10 == 0) (units, scale) = (units / 10, scale - 1);
            return new Dec(units, scale);
        }

        // The number, or null if it does not fit.
        public static Dec? Make(Int128 units, int scale)
        {
            var number = Normal(units, scale);
            return number.Scale <= 38 ? number : null;
        }

        public Int128? Raised(int to)
        {
            if (to < Scale || to - Scale > 38) return null;
            try { return checked(Units * Ten(to - Scale)); } catch (OverflowException) { return null; }
        }

        public Dec? Add(Dec other, bool sub)
        {
            int to = Math.Max(Scale, other.Scale);
            Int128? a = Raised(to), b = other.Raised(to);
            if (a is null || b is null) return null;
            try { return Make(sub ? checked(a.Value - b.Value) : checked(a.Value + b.Value), to); }
            catch (OverflowException) { return null; }
        }

        public Dec? Mul(Dec other)
        {
            try { return Make(checked(Units * other.Units), Scale + other.Scale); }
            catch (OverflowException) { return null; }
        }

        public int Cmp(Dec other)
        {
            int to = Math.Max(Scale, other.Scale);
            Int128? a = Raised(to), b = other.Raised(to);
            // A number that does not fit is further from zero than the other.
            if (a is null) return Units.CompareTo((Int128)0);
            if (b is null) return ((Int128)0).CompareTo(other.Units);
            return a.Value.CompareTo(b.Value);
        }

        public Dec Rounded(int places, string mode) =>
            Scale <= places ? this : Normal(Divide(Units, Ten(Scale - places), mode), places);

        // Both sides are made whole numbers first; null if one does not fit.
        public Dec? Div(Dec other, int places, string mode)
        {
            int shift = places + other.Scale - Scale;
            if (shift > 38 || shift < -38) return null;
            try
            {
                Int128 n = checked(Units * Ten(Math.Max(shift, 0)));
                Int128 m = checked(other.Units * Ten(Math.Max(-shift, 0)));
                return Make(Divide(n, m, mode), places);
            }
            catch (OverflowException) { return null; }
        }

        public override string ToString()
        {
            UInt128 abs = Units < 0 ? (UInt128)0 - (UInt128)Units : (UInt128)Units;
            string text = abs.ToString().PadLeft(Scale + 1, '0');
            string sign = Units < 0 ? "-" : "";
            if (Scale == 0) return sign + text;
            return sign + text[..^Scale] + "." + text[^Scale..];
        }
    }

    static Dec dec(string units, int scale) => new(Int128.Parse(units), scale);

    static bool OnlyDigits(string text, bool many) =>
        !(many && text.Length == 0) && text.All(c => c >= '0' && c <= '9');

    static Dec? ParseDec(string text)
    {
        string number = text.StartsWith('-') ? text[1..] : text;
        int point = number.IndexOf('.');
        string whole = point < 0 ? number : number[..point];
        string fraction = point < 0 ? "" : number[(point + 1)..];
        if (!OnlyDigits(whole, true) || !OnlyDigits(fraction, false) || (point >= 0 && fraction.Length == 0)
            || fraction.Length > 255)
        {
            return null;
        }
        if (!UInt128.TryParse(whole + fraction, out var units) || units >= (UInt128)1 << 127) return null;
        Int128 value = (Int128)units;
        return Dec.Make(number == text ? value : -value, fraction.Length);
    }

    static long ToDays(long year, long month, long day)
    {
        if (month <= 2) year--;
        long era = FloorDiv(year, 400), inEra = FloorMod(year, 400);
        long shifted = month > 2 ? month - 3 : month + 9;
        long inYear = (153 * shifted + 2) / 5 + day - 1;
        return era * 146_097 + inEra * 365 + inEra / 4 - inEra / 100 + inYear - 719_468;
    }

    static (long, long, long) FromDays(long days)
    {
        days += 719_468;
        long era = FloorDiv(days, 146_097), inEra = FloorMod(days, 146_097);
        long year = (inEra - inEra / 1460 + inEra / 36_524 - inEra / 146_096) / 365;
        long inYear = inEra - (365 * year + year / 4 - year / 100);
        long part = (5 * inYear + 2) / 153;
        long month = part < 10 ? part + 3 : part - 9;
        if (month <= 2) year++;
        return (year + era * 400, month, inYear - (153 * part + 2) / 5 + 1);
    }

    static bool GoodDate(long days) => ToDays(1, 1, 1) <= days && days <= ToDays(9999, 12, 31);

    // A day the month does not have becomes its last day.
    static Date? PlusMonths(Date date, long months)
    {
        var (year, month, day) = FromDays(date.Days);
        long all;
        try { all = checked(year * 12 + month - 1 + months); } catch (OverflowException) { return null; }
        long y = FloorDiv(all, 12), m = FloorMod(all, 12) + 1;
        if (y < 1 || y > 9999) return null;
        long next = m == 12 ? ToDays(y + 1, 1, 1) : ToDays(y, m + 1, 1);
        long days = ToDays(y, m, Math.Min(day, next - ToDays(y, m, 1)));
        return GoodDate(days) ? new Date(days) : null;
    }

    static string ShowDate(long days)
    {
        var (year, month, day) = FromDays(days);
        return $"{year:D4}-{month:D2}-{day:D2}";
    }

    static DateTime? Moment(long millis, long offset)
    {
        long local;
        try { local = checked(millis + offset * 60_000); } catch (OverflowException) { return null; }
        if (offset <= -24 * 60 || offset >= 24 * 60 || !GoodDate(FloorDiv(local, DAY))) return null;
        return new DateTime(millis, offset);
    }

    static string ShowDateTime(DateTime d)
    {
        long local = d.Millis + d.Offset * 60_000;
        long inDay = FloorMod(local, DAY), seconds = inDay / 1000, millis = inDay % 1000;
        string text = $"{ShowDate(FloorDiv(local, DAY))}T{seconds / 3600:D2}:{seconds / 60 % 60:D2}:{seconds % 60:D2}";
        if (millis != 0) text += $".{millis:D3}";
        long offset = Math.Abs(d.Offset);
        return text + $"{(d.Offset < 0 ? "-" : "+")}{offset / 60:D2}:{offset % 60:D2}";
    }

    // A whole number written with exactly these characters, or -1.
    static long Digits(string text, int start, int end) =>
        end > text.Length || !OnlyDigits(text[start..end], true) ? -1 : long.Parse(text[start..end]);

    static Date? ParseDate(string text)
    {
        long year = Digits(text, 0, 4), month = Digits(text, 5, 7), day = Digits(text, 8, 10);
        if (year < 0 || month < 0 || day < 0 || text.Length != 10 || text[4] != '-' || text[7] != '-') return null;
        long days = ToDays(year, month, day);
        if (FromDays(days) != (year, month, day) || !GoodDate(days)) return null;
        return new Date(days);
    }

    static DateTime? ParseDateTime(string text)
    {
        if (text.Length < 20) return null;
        var date = ParseDate(text[..10]);
        long hour = Digits(text, 11, 13), minute = Digits(text, 14, 16), second = Digits(text, 17, 19);
        if (date is null || hour < 0 || minute < 0 || second < 0) return null;
        bool marks = text[10] == 'T' && text[13] == ':' && text[16] == ':';
        long millis = 0;
        string zone = text[19..];
        if (text[19] == '.')
        {
            millis = Digits(text, 20, 23);
            if (millis < 0) return null;
            zone = text[23..];
        }
        long offset = 0;
        if (zone.Length == 0) return null;
        if (zone != "Z")
        {
            long hours = Digits(zone, 1, 3), minutes = Digits(zone, 4, 6);
            bool good = zone.Length == 6 && zone[3] == ':' && (zone[0] == '+' || zone[0] == '-');
            if (hours < 0 || minutes < 0 || !good || minutes >= 60) return null;
            offset = hours * 60 + minutes;
            if (zone[0] == '-') offset = -offset;
        }
        if (!marks || hour >= 24 || minute >= 60 || second >= 60) return null;
        long local = date.Days * DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis;
        return Moment(local - offset * 60_000, offset);
    }

    static Duration? ParseDuration(string text)
    {
        if (!text.EndsWith('s')) return null;
        var millis = ParseDec(text[..^1])?.Raised(3);
        if (millis is null || millis > long.MaxValue || millis < long.MinValue) return null;
        return new Duration((long)millis.Value);
    }

    // The arguments of one call, the frame of the function around it, and
    // the function that made it, for Self.
    sealed class Frame(object[] args, Frame? outer, Fn me)
    {
        public readonly object[] Args = args;
        public readonly Frame? Outer = outer;
        public readonly Fn Me = me;
        public readonly Dictionary<Site, object> Cache = new(ReferenceEqualityComparer.Instance);
    }

    static Frame? At_(Frame? env, int depth)
    {
        for (; depth > 0; depth--) env = env!.Outer;
        return env;
    }

    sealed class Fn(Site site, Code code, Frame? env)
    {
        public readonly Site Site = site;
        public readonly Frame? Env = env;
        public object Call(params object[] args)
        {
            if (calls >= Deep) throw Site.Fail("the calls go too deep");
            calls++;
            try
            {
                return code(new Frame(args, Env, this));
            }
            finally
            {
                calls--;
            }
        }
    }

    // How many calls can be inside each other, as in the interpreter.
    const int Deep = 1000;
    static int calls = 0;

    // The text form of a value, the same as in the interpreter.
    static string Text(object value) => value switch
    {
        Fn fn => "fn " + fn.Site.Hash,
        Opt o => o.Tag == "None" ? "None" : o.Tag + "(" + Inner(o.Value!) + ")",
        Money m => m.Amount + " " + m.Currency,
        Date d => ShowDate(d.Days),
        DateTime d => ShowDateTime(d),
        Duration d => Dec.Normal(d.Millis, 3) + "s",
        List<object> list => "[" + Texts(list) + "]",
        Tuple t => "(" + Texts(t.Items) + ")",
        Choice c => c.Index + "(" + Inner(c.Value) + ")",
        Dict d => "{" + string.Join(", ", d.Keys.Zip(d.Values).Select(p => Inner(p.First) + ": " + Inner(p.Second))) + "}",
        bool b => b ? "true" : "false",
        long n => n.ToString(CultureInfo.InvariantCulture),
        _ => value.ToString()!,
    };

    static string Texts(IEnumerable<object> items) => string.Join(", ", items.Select(Inner));

    // A value inside another one: text is quoted, so it can be read back.
    static string Inner(object value) =>
        value is string s ? "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"" : Text(value);

    static bool Equal(object a, object b) => (a, b) switch
    {
        (Opt x, Opt y) => x.Tag == y.Tag && (x.Tag == "None" || Equal(x.Value!, y.Value!)),
        (Fn x, Fn y) => x.Site == y.Site && x.Env == y.Env,
        (Tuple x, Tuple y) => Equal(x.Items, y.Items),
        (Choice x, Choice y) => x.Index == y.Index && Equal(x.Value, y.Value),
        (Dict x, Dict y) => Equal(x.Keys, y.Keys) && Equal(x.Values, y.Values),
        (List<object> x, List<object> y) => x.Count == y.Count && x.Zip(y).All(pair => Equal(pair.First, pair.Second)),
        _ => a.Equals(b),
    };

    // Texts are compared by code points, as UTF-8 bytes are.
    static int CompareText(string a, string b)
    {
        var x = a.EnumerateRunes().Select(r => r.Value).ToArray();
        var y = b.EnumerateRunes().Select(r => r.Value).ToArray();
        for (int at = 0; at < Math.Min(x.Length, y.Length); at++) if (x[at] != y[at]) return x[at].CompareTo(y[at]);
        return x.Length.CompareTo(y.Length);
    }

    static bool Less(object a, object b) => a switch
    {
        Money x => x.Amount.Cmp(((Money)b).Amount) < 0,
        Dec x => x.Cmp((Dec)b) < 0,
        Date x => x.Days < ((Date)b).Days,
        DateTime x => x.Millis < ((DateTime)b).Millis,
        Duration x => x.Millis < ((Duration)b).Millis,
        string x => CompareText(x, (string)b) < 0,
        _ => (long)a < (long)b,
    };

    // The result, or null if it does not fit in its type. a + b, or a - b.
    static object? Add(object a, object b, bool sub)
    {
        long Plus(long x, long y) => sub ? checked(x - y) : checked(x + y);
        try
        {
            return a switch
            {
                Money x => x.Amount.Add(((Money)b).Amount, sub) is Dec amount ? new Money(amount, x.Currency) : null,
                Date x when b is Date y => x.Days - y.Days,
                Date x => Plus(x.Days, (long)b) is var days && GoodDate(days) ? new Date(days) : null,
                DateTime x when b is DateTime y => new Duration(x.Millis - y.Millis),
                DateTime x => Moment(Plus(x.Millis, ((Duration)b).Millis), x.Offset),
                Duration x => new Duration(Plus(x.Millis, ((Duration)b).Millis)),
                Dec x => x.Add((Dec)b, sub),
                string x => x + (string)b,
                _ => Plus((long)a, (long)b),
            };
        }
        catch (OverflowException) { return null; }
    }

    static object? Div(object a, object b, Round r)
    {
        if (a is Money x) return x.Amount.Div((Dec)b, r.Places, r.Mode) is Dec amount ? new Money(amount, x.Currency) : null;
        if (a is Dec d) return d.Div((Dec)b, r.Places, r.Mode);
        Int128 whole = Divide((long)a, (long)b, r.Mode);
        return whole > long.MaxValue || whole < long.MinValue ? null : (long)whole;
    }

    static object? Mul(object a, object b)
    {
        if (a is Money x) return x.Amount.Mul((Dec)b) is Dec amount ? new Money(amount, x.Currency) : null;
        if (a is Dec d) return d.Mul((Dec)b);
        try { return checked((long)a * (long)b); } catch (OverflowException) { return null; }
    }

    // A value of a type from its text form, or null.
    static object? Parse(object type, string value)
    {
        switch ((string)type)
        {
            case "Text": return value;
            case "Bool": return value == "true" ? true : value == "false" ? false : null;
            case "Int":
                string digits = value.StartsWith('-') || value.StartsWith('+') ? value[1..] : value;
                return OnlyDigits(digits, true) && long.TryParse(value, out long n) ? n : null;
            case "Decimal": return ParseDec(value);
            case "Money":
                int space = value.IndexOf(' ');
                if (space < 0) return null;
                string currency = value[(space + 1)..];
                bool code = currency.Length == 3 && currency.All(c => c >= 'A' && c <= 'Z');
                return ParseDec(value[..space]) is Dec amount && code ? new Money(amount, currency) : null;
            case "Date": return ParseDate(value);
            case "DateTime": return ParseDateTime(value);
            case "Duration": return ParseDuration(value);
            default:
                string name = (string)type;
                if (name.IndexOfAny(['<', '(']) < 0) return null;
                return Inside(name, value, 0) is (object got, int at) && at == value.Length ? got : null;
        }
    }

    static bool Has(string s, int at, string part) =>
        at <= s.Length && s.AsSpan(at).StartsWith(part, StringComparison.Ordinal);

    // The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
    static List<string> TypeArgs(string type)
    {
        int open = type.IndexOfAny(['<', '(']);
        string inner = type[(open + 1)..^1];
        var output = new List<string>();
        int depth = 0, start = 0;
        for (int i = 0; i <= inner.Length; i++)
        {
            char c = i < inner.Length ? inner[i] : ',';
            if (c == '<' || c == '(') depth++;
            if (c == '>' || c == ')') depth--;
            if (c == ',' && depth == 0)
            {
                if (i > start) output.Add(inner[start..i]);
                start = i + 2;
            }
        }
        return output;
    }

    // `tag(value)`, as in Some(5).
    static (object, int)? Wrapped(string tag, string type, string s, int at)
    {
        if (!Has(s, at, tag + "(")) return null;
        return Inside(type, s, at + tag.Length + 1) is (object got, int end) && Has(s, end, ")")
            ? (new Opt(tag, got), end + 1) : null;
    }

    // Values between `open` and `close`, with ", " between them.
    static (List<object>, int)? ItemsIn(string s, int at, char open, char close, List<string> types, bool list)
    {
        if (at >= s.Length || s[at] != open) return null;
        var values = new List<object>();
        for (at++; !(at < s.Length && s[at] == close);)
        {
            if (values.Count > 0)
            {
                if (!Has(s, at, ", ")) return null;
                at += 2;
            }
            int n = list ? 0 : values.Count;
            if (n >= types.Count || Inside(types[n], s, at) is not (object got, int end)) return null;
            values.Add(got);
            at = end;
        }
        return (values, at + 1);
    }

    // A value inside a compound text form and where it ends. Text is
    // quoted. Other simple values end before ",", ")", "]", "}" or, but
    // for DateTime, ":".
    static (object, int)? Inside(string type, string s, int at)
    {
        if (type == "Text")
        {
            if (at >= s.Length || s[at] != '"') return null;
            var word = new StringBuilder();
            for (at++; at < s.Length; at++)
            {
                char c = s[at];
                if (c == '"') return (word.ToString(), at + 1);
                if (c == '\\')
                {
                    if (++at == s.Length || (s[at] != '"' && s[at] != '\\')) return null;
                    c = s[at];
                }
                word.Append(c);
            }
            return null;
        }
        if (type.IndexOfAny(['<', '(']) < 0)
        {
            int found = s.IndexOfAny(type == "DateTime" ? [',', ')', ']', '}'] : [',', ')', ']', '}', ':'], at);
            int end = found < 0 ? s.Length : found;
            return Parse(type, s[at..end]) is object got ? (got, end) : null;
        }
        var types = TypeArgs(type);
        if (type.StartsWith('('))
            return ItemsIn(s, at, '(', ')', types, false) is (List<object> items, int end) && items.Count == types.Count
                ? (new Tuple(items), end) : null;
        if (type.StartsWith("Option<", StringComparison.Ordinal))
            return Has(s, at, "None") ? (NONE, at + 4) : Wrapped("Some", types[0], s, at);
        if (type.StartsWith("Result<", StringComparison.Ordinal))
            return Wrapped("Ok", types[0], s, at) ?? Wrapped("Err", types[1], s, at);
        if (type.StartsWith("Map<", StringComparison.Ordinal)) return Pairs(types[0], types[1], s, at);
        if (type.StartsWith("Enum<", StringComparison.Ordinal))
        {
            // A case: its place, then its value in brackets: 1("a").
            int end = s.IndexOf('(', at);
            string number = end < 0 ? "" : s[at..end];
            if (!Regex.IsMatch(number, "^(0|[1-9][0-9]{0,8})$") || int.Parse(number) >= types.Count) return null;
            int index = int.Parse(number);
            return Wrapped("", types[index], s, end) is (Opt got, int after) ? (new Choice(index, got.Value!), after) : null;
        }
        return ItemsIn(s, at, '[', ']', types, true) is (List<object> list, int stop) ? (list, stop) : null;
    }

    // `{key: value, ...}`, with each key once and in order.
    static (object, int)? Pairs(string keyType, string valueType, string s, int at)
    {
        if (at >= s.Length || s[at] != '{') return null;
        var d = new Dict([], []);
        for (at++; !(at < s.Length && s[at] == '}');)
        {
            if (d.Keys.Count > 0)
            {
                if (!Has(s, at, ", ")) return null;
                at += 2;
            }
            if (Inside(keyType, s, at) is not (object key, int afterKey) || !Has(s, afterKey, ": ")) return null;
            if (Inside(valueType, s, afterKey + 2) is not (object value, int end)) return null;
            if (d.Keys.Count > 0 && !Less(d.Keys[^1], key)) return null;
            d.Keys.Add(key);
            d.Values.Add(value);
            at = end;
        }
        return (d, at + 1);
    }

    static object Read(object type, string value) =>
        Parse(type, value) ?? throw new Fault($"argument \"{value}\" is not a value of type {type}");

    // The Unicode code points of a text, each as its own text.
    static List<object> Chars(string text) => text.EnumerateRunes().Select(r => (object)r.ToString()).ToList();

    // A node inside the code.
    sealed class Site(string kind, string hash, object? data)
    {
        public readonly string Kind = kind, Hash = hash;
        readonly object? data = data;
        object? kept;
        bool done;

        public Fault Fail(string message) => new($"{Kind} {Hash}: {message}");

        public object Strict(object[] inputs)
        {
            switch (Kind)
            {
                case "Int" or "Bool" or "Text" or "Decimal" or "Date" or "DateTime" or "Duration": return data!;
                case "None": return NONE;
                case "Some" or "Ok" or "Err": return new Opt(Kind, inputs[0]);
                case "Money": return new Money((Dec)inputs[0], (string)data!);
                case "Not": return !(bool)inputs[0];
                case "List": return inputs.ToList();
                case "Tuple": return new Tuple(inputs.ToList());
                case "Case": return new Choice((int)data!, inputs[0]);
                case "ToDecimal": return new Dec((long)inputs[0], 0);
                case "ToInt":
                    var number = (Dec)inputs[0];
                    if (number.Scale > 0) throw Fail("the number is not whole");
                    if (number.Units > long.MaxValue || number.Units < long.MinValue) throw Fail("the result does not fit in its type");
                    return (long)number.Units;
                case "Amount": return ((Money)inputs[0]).Amount;
                case "Currency": return ((Money)inputs[0]).Currency;
                case "Field": return ((Tuple)inputs[0]).Items[(int)data!];
                case "Size": return (long)((List<object>)inputs[0]).Count;
                case "Map": return new Dict([], []);
                case "Put": return ((Dict)inputs[0]).Put(inputs[1], inputs[2]);
                case "Lookup":
                    var map = (Dict)inputs[0];
                    int place = map.Place(inputs[1]);
                    return map.Has(place, inputs[1]) ? new Opt("Some", map.Values[place]) : NONE;
                case "Keys": return new List<object>(((Dict)inputs[0]).Keys);
                case "Sort":
                    var list = (List<object>)inputs[0];
                    if (list.OfType<Money>().Select(m => m.Currency).Distinct().Count() > 1)
                        throw Fail("the two amounts have different currencies");
                    // OrderBy keeps equal items in order; List.Sort does not.
                    return list.OrderBy(x => x, Comparer<object>.Create((a, b) => Less(a, b) ? -1 : Less(b, a) ? 1 : 0)).ToList();
                case "Get":
                    var items = (List<object>)inputs[0];
                    long at = (long)inputs[1];
                    return at < 0 || at >= items.Count ? NONE : new Opt("Some", items[(int)at]);
                case "Append": return new List<object>((List<object>)inputs[0]) { inputs[1] };
                case "Split":
                    string word = (string)inputs[0], by = (string)inputs[1];
                    if (by.Length == 0) return Chars(word);
                    return word.Split(by).Select(part => (object)part).ToList();
                case "Join": return string.Join((string)inputs[1], ((List<object>)inputs[0]).Cast<string>());
                case "Show": return Text(inputs[0]);
                case "Parse": return Parse(data!, (string)inputs[0]) is object got ? new Opt("Some", got) : NONE;
                case "Length": return (long)((string)inputs[0]).EnumerateRunes().Count();
                case "Contains": return ((string)inputs[0]).Contains((string)inputs[1], StringComparison.Ordinal);
                case "Slice":
                    var all = Chars((string)inputs[0]);
                    long size = all.Count;
                    long start = Math.Min(Math.Max((long)inputs[1], 0), size);
                    long end = Math.Min(Math.Max((long)inputs[2], start), size);
                    return string.Concat(all.Skip((int)start).Take((int)(end - start)));
                case "DateOf":
                    var m = (DateTime)inputs[0];
                    return new Date(FloorDiv(m.Millis + m.Offset * 60_000, DAY));
                case "Weekday": return FloorMod(((Date)inputs[0]).Days + 3, 7) + 1;
                case "Year": return FromDays(((Date)inputs[0]).Days).Item1;
                case "Month": return FromDays(((Date)inputs[0]).Days).Item2;
                case "Day": return FromDays(((Date)inputs[0]).Days).Item3;
                case "Round":
                    var round = (Round)data!;
                    if (inputs[0] is Money money) return new Money(money.Amount.Rounded(round.Places, round.Mode), money.Currency);
                    return ((Dec)inputs[0]).Rounded(round.Places, round.Mode);
            }
            object a = inputs[0], b = inputs[1];
            if (Kind == "Equal") return Equal(a, b);
            if (b is Money y && ((Money)a).Currency != y.Currency) throw Fail("the two amounts have different currencies");
            if (Kind == "Less") return Less(a, b);
            if (Kind == "Div" && (b is long and 0 || b is Dec { Units: var u } && u == 0)) throw Fail("division by zero");
            object? result = Kind switch
            {
                "Div" => Div(a, b, (Round)data!),
                "Mul" => Mul(a, b),
                "AddMonths" => PlusMonths((Date)a, (long)b),
                _ => Add(a, b, Kind == "Sub"),
            };
            return result ?? throw Fail("the result does not fit in its type");
        }

        public bool Truth(object value) => (bool)value;

        public object Param(Frame? env)
        {
            var at = (At)data!;
            return At_(env, at.Depth)!.Args[at.Index];
        }

        // Self: the function value that made the frame at this depth.
        public object Me(Frame? env) => At_(env, ((At)data!).Depth)!.Me;

        public object Function(Code code, Frame? env) => new Fn(this, code, env);

        public object Call(object function, object[] args) => ((Fn)function).Call(args);

        // Match: only the branch of the case that happened runs.
        public object Pick(object value, Func<object> first, Func<object> second)
        {
            var option = (Opt)value;
            if (option.Tag == "None") return second();
            bool yes = option.Tag == "Some" || option.Tag == "Ok";
            return ((Fn)(yes ? first() : second())).Call(option.Value!);
        }

        // Switch: only the function of the case runs.
        public object Choose(object value, Code[] branches, Frame? e)
        {
            var c = (Choice)value;
            return ((Fn)branches[c.Index](e)).Call(c.Value);
        }

        // Loop: the body gets the value so far and the step, from 0.
        public object Repeat(object count, object value, object body)
        {
            for (long step = 0; step < (long)count; step++) value = ((Fn)body).Call(value, step);
            return value;
        }

        // Fold: the body gets the value so far and each item.
        public object Fold(object items, object value, object body)
        {
            foreach (var item in (List<object>)items) value = ((Fn)body).Call(value, item);
            return value;
        }

        // Keep one result for each frame at this depth.
        public object Framed(Frame? env, int depth, Func<object> run)
        {
            var cache = At_(env, depth)!.Cache;
            if (cache.TryGetValue(this, out var value)) return value;
            return cache[this] = run();
        }

        // Keep one result for the whole run.
        public object Once(Func<object> run)
        {
            if (!done) (kept, done) = (run(), true);
            return kept!;
        }

        public object Unbound() => throw Fail("an external node needs a binding to run");

        // An external node bound to a public static method `Type:Name`.
        // .NET values are changed and checked on every call, as in Python.
        public object Bound(string function, string result)
        {
            int mark = Math.Max(function.LastIndexOf(':'), function.LastIndexOf('.'));
            string owner = function[..Math.Max(mark, 0)], name = function[(mark + 1)..];
            var type = Type.GetType(owner) ?? Type.GetType("System." + owner);
            var methods = type?.GetMethods(BindingFlags.Public | BindingFlags.Static).Where(m => m.Name == name).ToList();
            if (methods is null || methods.Count == 0) throw Fail("C# has no function " + function);
            return new Fn(this, e =>
            {
                foreach (var method in methods)
                {
                    var args = Take(method, e!.Args);
                    if (args is null) continue;
                    try
                    {
                        return Give(method.Invoke(null, args), result);
                    }
                    catch (TargetInvocationException error)
                    {
                        string message = error.InnerException!.Message;
                        if (result.StartsWith("Result<") && result.EndsWith(", Text>")) return new Opt("Err", message);
                        throw Fail("the bound function failed: " + message);
                    }
                }
                throw Fail("the bound function takes other values than " + Texts(e!.Args));
            }, null);
        }

        // The arguments as values of the method, or null if they do not fit.
        static object?[]? Take(MethodInfo method, object[] args)
        {
            var types = method.GetParameters();
            if (types.Length != args.Length) return null;
            var out_ = new object?[args.Length];
            for (int i = 0; i < args.Length; i++)
            {
                object? value = args[i] is Opt o ? o.Value : args[i];
                var type = types[i].ParameterType;
                if (value is null && !type.IsValueType) out_[i] = null;
                else if (value is long n && type == typeof(long)) out_[i] = n;
                else if (value is long k && type == typeof(int) && k == (int)k) out_[i] = (int)k;
                else if (value is bool b && type == typeof(bool)) out_[i] = b;
                else if (value is string s && type == typeof(string)) out_[i] = s;
                else return null;
            }
            return out_;
        }

        // A .NET value as a value of type `type`. null is None.
        object Give(object? value, string type)
        {
            if (type.StartsWith("Result<")) return new Opt("Ok", Give(value, type[7..type.LastIndexOf(", ")]));
            if (type.StartsWith("Option<")) return value is null ? NONE : new Opt("Some", Give(value, type[7..^1]));
            return (type, value) switch
            {
                ("Int", long or int or short or byte) => Convert.ToInt64(value),
                ("Text", string) or ("Bool", bool) => value!,
                _ => throw Fail($"the bound function gave {(value is string ? $"\"{value}\"" : value)}, which is not a value of type {type}"),
            };
        }
    }

    // Read the arguments by the types of the parameters, run, give the text.
    static string Run(object[] parameters, Code program, string[] args)
    {
        var values = parameters.Select((type, i) => Read(type, args[i])).ToArray();
        object value = program(null);
        if (value is Fn fn) value = fn.Call(values);
        return Text(value);
    }

    static readonly Stream OUT = Console.OpenStandardOutput();

    static void Print(Stream stream, string line)
    {
        var bytes = Encoding.UTF8.GetBytes(line + "\n");
        stream.Write(bytes);
        stream.Flush();
    }

    static void Start(object[] parameters, Code program, string[] args)
    {
        try
        {
            Print(OUT, Run(parameters, program, args));
        }
        catch (Fault error)
        {
            Print(Console.OpenStandardError(), error.Message);
            Environment.Exit(1);
        }
    }

    // The test kit: one line for each case, a result or an error, with a
    // back slash and a new line written as two characters.
    static void Check((object[] Parameters, Code Program, object[] Args)[] cases)
    {
        var out_ = new StringBuilder();
        foreach (var (parameters, program, args) in cases)
        {
            string line;
            try
            {
                line = Run(parameters, program, args.Cast<string>().ToArray());
            }
            catch (Fault error)
            {
                line = "error: " + error.Message;
            }
            out_.Append(line.Replace("\\", "\\\\").Replace("\n", "\\n")).Append('\n');
        }
        OUT.Write(Encoding.UTF8.GetBytes(out_.ToString()));
    }

    static (string Method, string Path, object[] Keys, bool Body, Code Handler, object[] Parameters)[] ROUTES = [];

    // Answer one web request: the status and the text.
    static (int, string) Respond(string method, string path, Dictionary<string, string> query, string body)
    {
        foreach (var route in ROUTES)
        {
            string[] parts = route.Path.Split('/'), got = path.Split('/');
            bool fits = parts.Length == got.Length;
            for (int i = 0; fits && i < parts.Length; i++) fits = (parts[i] == "{}" && got[i] != "") || parts[i] == got[i];
            if (route.Method != method || !fits) continue;
            var values = new List<string>();
            for (int i = 0; i < parts.Length; i++) if (parts[i] == "{}") values.Add(got[i]);
            foreach (string key in route.Keys)
            {
                if (!query.TryGetValue(key, out var found)) return (400, $"the query value \"{key}\" is missing");
                values.Add(found);
            }
            if (route.Body) values.Add(body);
            // A value that cannot be read is a 400; a program error is a 500.
            int status = 400;
            try
            {
                var args = values.Select((value, i) => Read(route.Parameters[i], value)).ToArray();
                status = 500;
                object value = ((Fn)route.Handler(null)).Call(args);
                status = 200;
                // Nothing is a 404; an error value is a 400.
                if (value is Opt option)
                {
                    if (option.Tag == "None") return (404, "not found");
                    if (option.Tag == "Err") status = 400;
                    value = option.Value!;
                }
                return (status, Text(value));
            }
            catch (Fault error)
            {
                return (status, error.Message);
            }
        }
        return (404, $"no route for {method} {path}");
    }

    // A small HTTP/1.1 server for this machine only.
    static void Serve(string port)
    {
        var server = new TcpListener(IPAddress.Loopback, int.Parse(port));
        server.Start();
        Print(OUT, $"listening on http://127.0.0.1:{((IPEndPoint)server.LocalEndpoint).Port}");
        while (true)
        {
            using var client = server.AcceptTcpClient();
            using var stream = client.GetStream();
            var request = new List<byte>();
            var buffer = new byte[4096];
            int end, got;
            while ((end = Find(request)) < 0 && (got = stream.Read(buffer)) > 0) request.AddRange(buffer[..got]);
            if (end < 0) continue;
            string head = Encoding.UTF8.GetString(request.ToArray(), 0, end);
            int length = 0;
            foreach (var line in head.Split("\r\n"))
            {
                if (line.StartsWith("content-length:", StringComparison.OrdinalIgnoreCase)) length = int.Parse(line[15..].Trim());
            }
            while (request.Count < end + 4 + length && (got = stream.Read(buffer)) > 0) request.AddRange(buffer[..got]);
            string body = Encoding.UTF8.GetString(request.ToArray(), end + 4, Math.Min(length, request.Count - end - 4));
            var words = head.Split("\r\n")[0].Split(' ');
            string target = words.Length > 1 ? words[1] : "/";
            int mark = target.IndexOf('?');
            var query = new Dictionary<string, string>();
            if (mark >= 0)
            {
                foreach (var pair in target[(mark + 1)..].Split('&'))
                {
                    var parts = pair.Split('=', 2);
                    query.TryAdd(WebUtility.UrlDecode(parts[0]), parts.Length > 1 ? WebUtility.UrlDecode(parts[1]) : "");
                }
            }
            string path = Uri.UnescapeDataString(mark >= 0 ? target[..mark] : target);
            var (status, answer) = Respond(words[0], path, query, body);
            var bytes = Encoding.UTF8.GetBytes(answer);
            var reply = $"HTTP/1.1 {status} Devon\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {bytes.Length}\r\nConnection: close\r\n\r\n";
            stream.Write(Encoding.UTF8.GetBytes(reply));
            stream.Write(bytes);
        }
    }

    // Where the head of a request ends, or -1.
    static int Find(List<byte> request)
    {
        for (int i = 0; i + 3 < request.Count; i++)
        {
            if (request[i] == '\r' && request[i + 1] == '\n' && request[i + 2] == '\r' && request[i + 3] == '\n') return i;
        }
        return -1;
    }
