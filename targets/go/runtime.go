// The Devon runtime for Go. Devon puts the code of a program below it.
// It has the same rules as devon-core and the Python runtime.
package main

import (
	"encoding/hex"
	"fmt"
	"io"
	"math/big"
	"net"
	"net/http"
	"os"
	"reflect"
	"sort"
	"strconv"
	"strings"
)

// The packages of bound functions: {imports}

const day = 86_400_000

type Value = any

// Some, None, Ok and Err values.
type Opt struct {
	tag   string
	value Value
}

type Money struct {
	amount   Dec
	currency string
}

type Date struct{ days int64 }

// A moment in milliseconds from 1970 UTC, shown at an offset in minutes.
type DateTime struct{ millis, offset int64 }

type Duration struct{ millis int64 }

type List []Value

type Tuple []Value

// A value of an Enum type: its case, by place, and the value.
type Variant struct {
	index int
	value Value
}

// Pairs of a key and a value, with the keys in order.
type Map struct{ keys, values List }

// The first place whose key is not less than this key, and whether it
// is this key.
func (m Map) place(key Value) (int, bool) {
	at := sort.Search(len(m.keys), func(i int) bool { return !less(m.keys[i], key) })
	return at, at < len(m.keys) && !less(key, m.keys[at])
}

func (m Map) put(key, value Value) Map {
	at, found := m.place(key)
	keys, values := append(List{}, m.keys...), append(List{}, m.values...)
	if found {
		values[at] = value
		return Map{keys, values}
	}
	keys = append(keys[:at], append(List{key}, keys[at:]...)...)
	values = append(values[:at], append(List{value}, values[at:]...)...)
	return Map{keys, values}
}

// The data of Round and Div.
type Round struct {
	places int
	mode   string
}

type fault string

func h(text string) string {
	bytes, _ := hex.DecodeString(text)
	return string(bytes)
}

// Division and rest that round down, as in Python.
func floorDiv(a, b int64) int64 {
	q := a / b
	if (a%b != 0) && ((a < 0) != (b < 0)) {
		q--
	}
	return q
}

func floorMod(a, b int64) int64 { return a - floorDiv(a, b)*b }

// The sum, if it fits in 64 bits.
// a + b, or a - b; false if it does not fit.
func plus(a, b int64, sub bool) (int64, bool) {
	if sub {
		rest := a - b
		return rest, (rest < a) == (b > 0)
	}
	sum := a + b
	return sum, (sum > a) == (b > 0)
}

var limit128 = new(big.Int).Lsh(big.NewInt(1), 127)

func fits128(x *big.Int) bool {
	return x.Cmp(limit128) < 0 && x.Cmp(new(big.Int).Neg(limit128)) >= 0
}

func ten(power int) *big.Int {
	return new(big.Int).Exp(big.NewInt(10), big.NewInt(int64(power)), nil)
}

// The number units / 10^scale, with no zeros at the end of the fraction.
type Dec struct {
	units *big.Int
	scale int
}

func dec(units string, scale int) Dec {
	number, _ := new(big.Int).SetString(units, 10)
	return normal(number, scale)
}

func normal(units *big.Int, scale int) Dec {
	units = new(big.Int).Set(units)
	rest, tenBig := new(big.Int), big.NewInt(10)
	for scale > 0 {
		quotient, _ := new(big.Int).QuoRem(units, tenBig, rest)
		if rest.Sign() != 0 {
			break
		}
		units, scale = quotient, scale-1
	}
	return Dec{units, scale}
}

func newDec(units *big.Int, scale int) (Dec, bool) {
	number := normal(units, scale)
	return number, fits128(units) && number.scale <= 38
}

func (d Dec) raised(scale int) (*big.Int, bool) {
	if scale < d.scale || scale-d.scale > 38 {
		return nil, false
	}
	units := new(big.Int).Mul(d.units, ten(scale-d.scale))
	return units, fits128(units)
}

func (d Dec) add(other Dec, sub bool) (Dec, bool) {
	scale := max(d.scale, other.scale)
	a, okA := d.raised(scale)
	b, okB := other.raised(scale)
	if !okA || !okB {
		return Dec{}, false
	}
	sum := new(big.Int).Add(a, b)
	if sub {
		sum.Sub(a, b)
	}
	if !fits128(sum) {
		return Dec{}, false
	}
	return newDec(sum, scale)
}

func (d Dec) mul(other Dec) (Dec, bool) {
	units := new(big.Int).Mul(d.units, other.units)
	if !fits128(units) {
		return Dec{}, false
	}
	return newDec(units, d.scale+other.scale)
}

func (d Dec) cmp(other Dec) int {
	scale := max(d.scale, other.scale)
	a, okA := d.raised(scale)
	b, okB := other.raised(scale)
	// A number that does not fit is further from zero than the other.
	if !okA {
		a, b = d.units, new(big.Int)
	} else if !okB {
		a, b = new(big.Int), other.units
	}
	return a.Cmp(b)
}

func (d Dec) round(places int, mode string) Dec {
	if d.scale <= places {
		return d
	}
	return normal(divide(d.units, ten(d.scale-places), mode), places)
}

// Both sides are made whole numbers first; false if one does not fit.
func (d Dec) div(other Dec, places int, mode string) (Dec, bool) {
	shift := places + other.scale - d.scale
	n := new(big.Int).Mul(d.units, ten(max(shift, 0)))
	m := new(big.Int).Mul(other.units, ten(max(-shift, 0)))
	if shift > 38 || shift < -38 || !fits128(n) || !fits128(m) {
		return Dec{}, false
	}
	return newDec(divide(n, m, mode), places)
}

// n / d as a whole number, rounded with mode.
func divide(n, d *big.Int, mode string) *big.Int {
	whole, rest := new(big.Int).QuoRem(n, d, new(big.Int))
	rest.Abs(rest)
	half := rest.Cmp(new(big.Int).Sub(new(big.Int).Abs(d), rest))
	up := true
	if mode == "down" || half < 0 {
		up = false
	} else if mode == "half_even" && half == 0 {
		up = whole.Bit(0) == 1
	}
	if up && (n.Sign() < 0) == (d.Sign() < 0) {
		whole.Add(whole, big.NewInt(1))
	} else if up {
		whole.Sub(whole, big.NewInt(1))
	}
	return whole
}

func (d Dec) equal(other Dec) bool {
	return d.scale == other.scale && d.units.Cmp(other.units) == 0
}

func (d Dec) String() string {
	text := new(big.Int).Abs(d.units).String()
	if len(text) < d.scale+1 {
		text = strings.Repeat("0", d.scale+1-len(text)) + text
	}
	sign := ""
	if d.units.Sign() < 0 {
		sign = "-"
	}
	if d.scale == 0 {
		return sign + text
	}
	return sign + text[:len(text)-d.scale] + "." + text[len(text)-d.scale:]
}

func onlyDigits(text string, many bool) bool {
	if many && text == "" {
		return false
	}
	for i := 0; i < len(text); i++ {
		if text[i] < '0' || text[i] > '9' {
			return false
		}
	}
	return true
}

func parseDec(text string) (Dec, bool) {
	number := strings.TrimPrefix(text, "-")
	whole, fraction, point := strings.Cut(number, ".")
	if !onlyDigits(whole, true) || !onlyDigits(fraction, false) || (point && fraction == "") || len(fraction) > 255 {
		return Dec{}, false
	}
	units, _ := new(big.Int).SetString(whole+fraction, 10)
	if units.Cmp(limit128) >= 0 {
		return Dec{}, false
	}
	if number != text {
		units.Neg(units)
	}
	return newDec(units, len(fraction))
}

func toDays(year, month, day int64) int64 {
	if month <= 2 {
		year--
	}
	era, inEra := floorDiv(year, 400), floorMod(year, 400)
	shifted := month + 9
	if month > 2 {
		shifted = month - 3
	}
	inYear := (153*shifted+2)/5 + day - 1
	return era*146_097 + inEra*365 + inEra/4 - inEra/100 + inYear - 719_468
}

func fromDays(days int64) (int64, int64, int64) {
	days += 719_468
	era, inEra := floorDiv(days, 146_097), floorMod(days, 146_097)
	year := (inEra - inEra/1460 + inEra/36_524 - inEra/146_096) / 365
	inYear := inEra - (365*year + year/4 - year/100)
	part := (5*inYear + 2) / 153
	month := part - 9
	if part < 10 {
		month = part + 3
	}
	if month <= 2 {
		year++
	}
	return year + era*400, month, inYear - (153*part+2)/5 + 1
}

func newDate(days int64) (Date, bool) {
	return Date{days}, toDays(1, 1, 1) <= days && days <= toDays(9999, 12, 31)
}

// A day the month does not have becomes its last day.
func (d Date) plusMonths(months int64) (Date, bool) {
	year, month, day := fromDays(d.days)
	all, ok := plus(year*12+month-1, months, false)
	y, m := floorDiv(all, 12), floorMod(all, 12)+1
	if !ok || y < 1 || y > 9999 {
		return Date{}, false
	}
	next := toDays(y, m+1, 1)
	if m == 12 {
		next = toDays(y+1, 1, 1)
	}
	return newDate(toDays(y, m, min(day, next-toDays(y, m, 1))))
}

func (d Date) String() string {
	year, month, day := fromDays(d.days)
	return fmt.Sprintf("%04d-%02d-%02d", year, month, day)
}

// A whole number written with exactly these characters.
func digits(text string, start, end int) (int64, bool) {
	if end > len(text) || !onlyDigits(text[start:end], true) {
		return 0, false
	}
	number, err := strconv.ParseInt(text[start:end], 10, 64)
	return number, err == nil
}

func parseDate(text string) (Date, bool) {
	year, okY := digits(text, 0, 4)
	month, okM := digits(text, 5, 7)
	day, okD := digits(text, 8, 10)
	if !okY || !okM || !okD || len(text) != 10 || text[4] != '-' || text[7] != '-' {
		return Date{}, false
	}
	days := toDays(year, month, day)
	y, m, d := fromDays(days)
	if y != year || m != month || d != day {
		return Date{}, false
	}
	return newDate(days)
}

func newDateTime(millis, offset int64) (DateTime, bool) {
	local, ok := plus(millis, offset*60_000, false)
	if !ok || offset <= -24*60 || offset >= 24*60 {
		return DateTime{}, false
	}
	_, ok = newDate(floorDiv(local, day))
	return DateTime{millis, offset}, ok
}

func (d DateTime) plus(duration Duration, sub bool) (DateTime, bool) {
	millis, ok := plus(d.millis, duration.millis, sub)
	if !ok {
		return DateTime{}, false
	}
	return newDateTime(millis, d.offset)
}

func (d DateTime) String() string {
	local := d.millis + d.offset*60_000
	inDay := floorMod(local, day)
	seconds, millis := inDay/1000, inDay%1000
	text := fmt.Sprintf("%vT%02d:%02d:%02d", Date{floorDiv(local, day)}, seconds/3600, seconds/60%60, seconds%60)
	if millis != 0 {
		text += fmt.Sprintf(".%03d", millis)
	}
	sign, offset := "+", d.offset
	if offset < 0 {
		sign, offset = "-", -offset
	}
	return text + fmt.Sprintf("%s%02d:%02d", sign, offset/60, offset%60)
}

func parseDateTime(text string) (DateTime, bool) {
	if len(text) < 20 {
		return DateTime{}, false
	}
	date, ok := parseDate(text[:10])
	hour, okH := digits(text, 11, 13)
	minute, okM := digits(text, 14, 16)
	second, okS := digits(text, 17, 19)
	if !ok || !okH || !okM || !okS {
		return DateTime{}, false
	}
	marks := text[10] == 'T' && text[13] == ':' && text[16] == ':'
	millis, zone := int64(0), text[19:]
	if text[19] == '.' {
		millis, ok = digits(text, 20, 23)
		if !ok {
			return DateTime{}, false
		}
		zone = text[23:]
	}
	offset := int64(0)
	switch {
	case zone == "":
		return DateTime{}, false
	case zone == "Z":
	default:
		hours, okH := digits(zone, 1, 3)
		minutes, okM := digits(zone, 4, 6)
		good := len(zone) == 6 && zone[3] == ':' && (zone[0] == '+' || zone[0] == '-')
		if !okH || !okM || !good || minutes >= 60 {
			return DateTime{}, false
		}
		offset = hours*60 + minutes
		if zone[0] == '-' {
			offset = -offset
		}
	}
	if !marks || hour >= 24 || minute >= 60 || second >= 60 {
		return DateTime{}, false
	}
	local := date.days*day + ((hour*60+minute)*60+second)*1000 + millis
	return newDateTime(local-offset*60_000, offset)
}

func (d Duration) String() string {
	return normal(big.NewInt(d.millis), 3).String() + "s"
}

func parseDuration(text string) (Duration, bool) {
	seconds, ok := parseDec(strings.TrimSuffix(text, "s"))
	if !ok || !strings.HasSuffix(text, "s") {
		return Duration{}, false
	}
	millis, ok := seconds.raised(3)
	if !ok || !millis.IsInt64() {
		return Duration{}, false
	}
	return Duration{millis.Int64()}, true
}

// The arguments of one call, the frame of the function around it, and
// the function that made it, for Self.
type Frame struct {
	args  []Value
	outer *Frame
	cache map[*Site]Value
	me    *Fn
}

// How many calls can be inside each other, as in the interpreter.
const deep = 1000

var calls = 0

func frame(env *Frame, depth int) *Frame {
	for ; depth > 0; depth-- {
		env = env.outer
	}
	return env
}

type Fn struct {
	site *Site
	code func(*Frame) Value
	env  *Frame
}

func (f *Fn) call(args []Value) Value {
	if calls >= deep {
		panic(f.site.fail("the calls go too deep"))
	}
	calls++
	defer func() { calls-- }()
	return f.code(&Frame{args, f.env, map[*Site]Value{}, f})
}

// The text form of a value, the same as in the interpreter.
func text(value Value) string {
	switch v := value.(type) {
	case *Fn:
		return "fn " + v.site.hash
	case Opt:
		if v.tag == "None" {
			return "None"
		}
		return v.tag + "(" + inner(v.value) + ")"
	case Money:
		return v.amount.String() + " " + v.currency
	case List:
		return "[" + texts(v) + "]"
	case Tuple:
		return "(" + texts(v) + ")"
	case Variant:
		return strconv.Itoa(v.index) + "(" + inner(v.value) + ")"
	case Map:
		parts := make([]string, len(v.keys))
		for at := range v.keys {
			parts[at] = inner(v.keys[at]) + ": " + inner(v.values[at])
		}
		return "{" + strings.Join(parts, ", ") + "}"
	}
	return fmt.Sprint(value)
}

func texts(items []Value) string {
	parts := make([]string, len(items))
	for at, item := range items {
		parts[at] = inner(item)
	}
	return strings.Join(parts, ", ")
}

// A value inside another one: text is quoted, so it can be read back.
func inner(value Value) string {
	if word, ok := value.(string); ok {
		return `"` + strings.NewReplacer(`\`, `\\`, `"`, `\"`).Replace(word) + `"`
	}
	return text(value)
}

func equal(a, b Value) bool {
	switch x := a.(type) {
	case Dec:
		return x.equal(b.(Dec))
	case Money:
		y := b.(Money)
		return x.currency == y.currency && x.amount.equal(y.amount)
	case Opt:
		y := b.(Opt)
		return x.tag == y.tag && (x.tag == "None" || equal(x.value, y.value))
	case *Fn:
		y := b.(*Fn)
		return x.site == y.site && x.env == y.env
	case Tuple:
		return equal(List(x), List(b.(Tuple)))
	case Variant:
		y := b.(Variant)
		return x.index == y.index && equal(x.value, y.value)
	case Map:
		y := b.(Map)
		return equal(x.keys, y.keys) && equal(x.values, y.values)
	case List:
		y := b.(List)
		if len(x) != len(y) {
			return false
		}
		for at := range x {
			if !equal(x[at], y[at]) {
				return false
			}
		}
		return true
	}
	return a == b
}

func less(a, b Value) bool {
	switch x := a.(type) {
	case Money:
		return x.amount.cmp(b.(Money).amount) < 0
	case Dec:
		return x.cmp(b.(Dec)) < 0
	case Date:
		return x.days < b.(Date).days
	case DateTime:
		return x.millis < b.(DateTime).millis
	case Duration:
		return x.millis < b.(Duration).millis
	case string:
		return x < b.(string)
	}
	return a.(int64) < b.(int64)
}

// The result, or false if it does not fit in its type.
// a + b, or a - b.
func add(a, b Value, sub bool) (Value, bool) {
	switch x := a.(type) {
	case Money:
		amount, ok := x.amount.add(b.(Money).amount, sub)
		return Money{amount, x.currency}, ok
	case Date:
		if y, ok := b.(Date); ok {
			return x.days - y.days, true
		}
		days, ok := plus(x.days, b.(int64), sub)
		date, fine := newDate(days)
		return date, ok && fine
	case DateTime:
		if y, ok := b.(DateTime); ok {
			return Duration{x.millis - y.millis}, true
		}
		return x.plus(b.(Duration), sub)
	case Duration:
		millis, ok := plus(x.millis, b.(Duration).millis, sub)
		return Duration{millis}, ok
	case Dec:
		return x.add(b.(Dec), sub)
	case string:
		return x + b.(string), true
	}
	return plus(a.(int64), b.(int64), sub)
}

func div(a, b Value, r Round) (Value, bool) {
	switch x := a.(type) {
	case Money:
		amount, ok := x.amount.div(b.(Dec), r.places, r.mode)
		return Money{amount, x.currency}, ok
	case Dec:
		return x.div(b.(Dec), r.places, r.mode)
	}
	whole := divide(big.NewInt(a.(int64)), big.NewInt(b.(int64)), r.mode)
	return whole.Int64(), whole.IsInt64()
}

func mul(a, b Value) (Value, bool) {
	switch x := a.(type) {
	case Money:
		amount, ok := x.amount.mul(b.(Dec))
		return Money{amount, x.currency}, ok
	case Dec:
		return x.mul(b.(Dec))
	}
	product := new(big.Int).Mul(big.NewInt(a.(int64)), big.NewInt(b.(int64)))
	return product.Int64(), product.IsInt64()
}

// A value of a type from its text form.
func read(ty Value, value string) Value {
	got, ok := parse(ty, value)
	if !ok {
		panic(fault(fmt.Sprintf("argument \"%s\" is not a value of type %s", value, typeText(ty))))
	}
	return got
}

// A value of a type from its text form, and whether the text is one.
func parse(ty Value, value string) (got Value, ok bool) {
	switch ty {
	case "Text":
		got, ok = value, true
	case "Bool":
		got, ok = value == "true", value == "true" || value == "false"
	case "Int":
		number, err := strconv.ParseInt(value, 10, 64)
		got, ok = number, err == nil
	case "Decimal":
		got, ok = parseDec(value)
	case "Money":
		amount, currency, found := strings.Cut(value, " ")
		number, good := parseDec(amount)
		code := len(currency) == 3
		for i := 0; i < len(currency); i++ {
			code = code && currency[i] >= 'A' && currency[i] <= 'Z'
		}
		got, ok = Money{number, currency}, found && good && code
	case "Date":
		got, ok = parseDate(value)
	case "DateTime":
		got, ok = parseDateTime(value)
	case "Duration":
		got, ok = parseDuration(value)
	default:
		if _, compound := ty.([]Value); compound {
			var rest string
			got, rest, ok = inside(ty, value)
			ok = ok && rest == ""
		}
	}
	return got, ok
}

// A type as the interpreter prints it.
func typeText(ty Value) string {
	shape, ok := ty.([]Value)
	if !ok {
		return ty.(string)
	}
	parts := make([]string, len(shape)-1)
	for at, item := range shape[1:] {
		parts[at] = typeText(item)
	}
	if shape[0] == "Tuple" {
		return "(" + strings.Join(parts, ", ") + ")"
	}
	return fmt.Sprint(shape[0]) + "<" + strings.Join(parts, ", ") + ">"
}

// A value inside a compound text form, and the rest of the text. Text
// is quoted. Other simple values end before ",", ")", "]", "}" or, but
// for DateTime, ":".
func inside(ty Value, s string) (Value, string, bool) {
	shape, compound := ty.([]Value)
	switch {
	case ty == "Text":
		if !strings.HasPrefix(s, `"`) {
			return nil, "", false
		}
		var word strings.Builder
		for at := 1; at < len(s); at++ {
			switch c := s[at]; c {
			case '"':
				return word.String(), s[at+1:], true
			case '\\':
				at++
				if at == len(s) || (s[at] != '"' && s[at] != '\\') {
					return nil, "", false
				}
				word.WriteByte(s[at])
			default:
				word.WriteByte(c)
			}
		}
		return nil, "", false
	case !compound:
		stops := ",)]}:"
		if ty == "DateTime" {
			stops = ",)]}"
		}
		end := strings.IndexAny(s, stops)
		if end < 0 {
			end = len(s)
		}
		got, ok := parse(ty, s[:end])
		return got, s[end:], ok
	case shape[0] == "Option":
		if rest, ok := strings.CutPrefix(s, "None"); ok {
			return Opt{"None", nil}, rest, true
		}
		return wrapped("Some", shape[1], s)
	case shape[0] == "Result":
		if got, rest, ok := wrapped("Ok", shape[1], s); ok {
			return got, rest, true
		}
		return wrapped("Err", shape[2], s)
	case shape[0] == "Map":
		return pairs(shape[1], shape[2], s)
	case shape[0] == "Enum":
		// A case: its place, then its value in brackets: 1("a").
		end := strings.IndexByte(s, '(')
		index, err := strconv.Atoi(s[:max(end, 0)])
		if end < 0 || err != nil || strconv.Itoa(index) != s[:end] || index < 0 || index >= len(shape)-1 {
			return nil, "", false
		}
		got, rest, ok := wrapped("", shape[1+index], s[end:])
		if !ok {
			return nil, "", false
		}
		return Variant{index, got.(Opt).value}, rest, true
	case shape[0] == "List":
		values, rest, ok := items(s, "[", "]", func(int) Value { return shape[1] })
		return List(values), rest, ok
	}
	values, rest, ok := items(s, "(", ")", func(at int) Value {
		if at+1 < len(shape) {
			return shape[at+1]
		}
		return nil
	})
	return Tuple(values), rest, ok && len(values) == len(shape)-1
}

// `{key: value, ...}`, with each key once and in order.
func pairs(keyType, valueType Value, s string) (Value, string, bool) {
	rest, ok := strings.CutPrefix(s, "{")
	m := Map{List{}, List{}}
	for ok && !strings.HasPrefix(rest, "}") {
		if len(m.keys) > 0 {
			if rest, ok = strings.CutPrefix(rest, ", "); !ok {
				break
			}
		}
		var key, value Value
		if key, rest, ok = inside(keyType, rest); !ok {
			break
		}
		if rest, ok = strings.CutPrefix(rest, ": "); !ok {
			break
		}
		if value, rest, ok = inside(valueType, rest); !ok {
			break
		}
		ok = len(m.keys) == 0 || less(m.keys[len(m.keys)-1], key)
		m.keys, m.values = append(m.keys, key), append(m.values, value)
	}
	if !ok {
		return nil, "", false
	}
	return m, rest[1:], true
}

// `tag(value)`, as in Some(5).
func wrapped(tag string, ty Value, s string) (Value, string, bool) {
	rest, ok := strings.CutPrefix(s, tag+"(")
	if !ok {
		return nil, "", false
	}
	got, rest, ok := inside(ty, rest)
	rest, closed := strings.CutPrefix(rest, ")")
	return Opt{tag, got}, rest, ok && closed
}

// Values between `open` and `close`, with ", " between them.
func items(s, open, close string, ty func(int) Value) ([]Value, string, bool) {
	rest, ok := strings.CutPrefix(s, open)
	values := []Value{}
	for ok && !strings.HasPrefix(rest, close) {
		if len(values) > 0 {
			if rest, ok = strings.CutPrefix(rest, ", "); !ok {
				break
			}
		}
		var got Value
		got, rest, ok = inside(ty(len(values)), rest)
		values = append(values, got)
	}
	if !ok {
		return nil, "", false
	}
	return values, rest[len(close):], true
}

// A node inside the code.
type Site struct {
	kind, hash string
	data       Value
	kept       Value
	done       bool
}

func (s *Site) fail(message string) fault {
	return fault(s.kind + " " + s.hash + ": " + message)
}

func (s *Site) strict(inputs []Value) Value {
	switch s.kind {
	case "Int", "Bool", "Text", "Decimal", "Date", "DateTime", "Duration":
		return s.data
	case "None":
		return Opt{"None", nil}
	case "Some", "Ok", "Err":
		return Opt{s.kind, inputs[0]}
	case "Money":
		return Money{inputs[0].(Dec), s.data.(string)}
	case "Not":
		return !inputs[0].(bool)
	case "List":
		return List(inputs)
	case "Tuple":
		return Tuple(inputs)
	case "Case":
		return Variant{s.data.(int), inputs[0]}
	case "ToDecimal":
		return normal(big.NewInt(inputs[0].(int64)), 0)
	case "ToInt":
		number := inputs[0].(Dec)
		if number.scale > 0 {
			panic(s.fail("the number is not whole"))
		}
		if !number.units.IsInt64() {
			panic(s.fail("the result does not fit in its type"))
		}
		return number.units.Int64()
	case "Amount":
		return inputs[0].(Money).amount
	case "Currency":
		return inputs[0].(Money).currency
	case "Field":
		return inputs[0].(Tuple)[s.data.(int)]
	case "Map":
		return Map{List{}, List{}}
	case "Put":
		return inputs[0].(Map).put(inputs[1], inputs[2])
	case "Lookup":
		m := inputs[0].(Map)
		if at, found := m.place(inputs[1]); found {
			return Opt{"Some", m.values[at]}
		}
		return Opt{"None", nil}
	case "Keys":
		return append(List{}, inputs[0].(Map).keys...)
	case "Sort":
		items := append(List{}, inputs[0].(List)...)
		for _, item := range items {
			if m, ok := item.(Money); ok && m.currency != items[0].(Money).currency {
				panic(s.fail("the two amounts have different currencies"))
			}
		}
		sort.SliceStable(items, func(i, j int) bool { return less(items[i], items[j]) })
		return items
	case "Size":
		return int64(len(inputs[0].(List)))
	case "Get":
		items, at := inputs[0].(List), inputs[1].(int64)
		if at < 0 || at >= int64(len(items)) {
			return Opt{"None", nil}
		}
		return Opt{"Some", items[at]}
	case "Append":
		return append(append(List{}, inputs[0].(List)...), inputs[1])
	case "Split":
		parts := List{}
		for _, part := range strings.Split(inputs[0].(string), inputs[1].(string)) {
			parts = append(parts, part)
		}
		return parts
	case "Join":
		parts := []string{}
		for _, part := range inputs[0].(List) {
			parts = append(parts, part.(string))
		}
		return strings.Join(parts, inputs[1].(string))
	case "Show":
		return text(inputs[0])
	case "Parse":
		if got, ok := parse(s.data, inputs[0].(string)); ok {
			return Opt{"Some", got}
		}
		return Opt{"None", nil}
	case "Length":
		return int64(len([]rune(inputs[0].(string))))
	case "Contains":
		return strings.Contains(inputs[0].(string), inputs[1].(string))
	case "Slice":
		chars := []rune(inputs[0].(string))
		size := int64(len(chars))
		start := min(max(inputs[1].(int64), 0), size)
		end := min(max(inputs[2].(int64), start), size)
		return string(chars[start:end])
	case "DateOf":
		m := inputs[0].(DateTime)
		return Date{floorDiv(m.millis+m.offset*60_000, day)}
	case "Weekday":
		return floorMod(inputs[0].(Date).days+3, 7) + 1
	case "Year", "Month", "Day":
		year, month, day := fromDays(inputs[0].(Date).days)
		return map[string]int64{"Year": year, "Month": month, "Day": day}[s.kind]
	case "Round":
		round := s.data.(Round)
		if money, ok := inputs[0].(Money); ok {
			return Money{money.amount.round(round.places, round.mode), money.currency}
		}
		return inputs[0].(Dec).round(round.places, round.mode)
	}
	a, b := inputs[0], inputs[1]
	if s.kind == "Equal" {
		return equal(a, b)
	}
	if y, ok := b.(Money); ok && a.(Money).currency != y.currency {
		panic(s.fail("the two amounts have different currencies"))
	}
	if s.kind == "Less" {
		return less(a, b)
	}
	if x, ok := b.(Dec); s.kind == "Div" && (b == int64(0) || ok && x.units.Sign() == 0) {
		panic(s.fail("division by zero"))
	}
	result, ok := Value(nil), false
	if s.kind == "Div" {
		result, ok = div(a, b, s.data.(Round))
	} else if s.kind == "Mul" {
		result, ok = mul(a, b)
	} else if s.kind == "AddMonths" {
		result, ok = a.(Date).plusMonths(b.(int64))
	} else {
		result, ok = add(a, b, s.kind == "Sub")
	}
	if !ok {
		panic(s.fail("the result does not fit in its type"))
	}
	return result
}

func (s *Site) truth(value Value) bool { return value.(bool) }

func (s *Site) param(env *Frame) Value {
	at := s.data.([2]int)
	return frame(env, at[0]).args[at[1]]
}

// Self: the function value that made the frame at this depth.
func (s *Site) me(env *Frame) Value {
	return frame(env, s.data.(int)).me
}

func (s *Site) function(code func(*Frame) Value, env *Frame) Value {
	return &Fn{s, code, env}
}

func (s *Site) call(function Value, args []Value) Value {
	return function.(*Fn).call(args)
}

// Match: only the branch of the case that happened runs.
func (s *Site) pick(value Value, first, second func() Value) Value {
	option := value.(Opt)
	if option.tag == "None" {
		return second()
	}
	branch := second
	if option.tag == "Some" || option.tag == "Ok" {
		branch = first
	}
	return branch().(*Fn).call([]Value{option.value})
}

// Switch: only the function of the case runs.
func (s *Site) choose(value Value, branches []func(*Frame) Value, e *Frame) Value {
	c := value.(Variant)
	return branches[c.index](e).(*Fn).call([]Value{c.value})
}

// Loop: the body gets the value so far and the step, from 0.
func (s *Site) repeat(count, value, body Value) Value {
	for step := int64(0); step < count.(int64); step++ {
		value = body.(*Fn).call([]Value{value, step})
	}
	return value
}

// Fold: the body gets the value so far and each item.
func (s *Site) fold(items, value, body Value) Value {
	for _, item := range items.(List) {
		value = body.(*Fn).call([]Value{value, item})
	}
	return value
}

// Keep one result for each frame at this depth.
func (s *Site) framed(env *Frame, depth int, run func() Value) Value {
	cache := frame(env, depth).cache
	if value, ok := cache[s]; ok {
		return value
	}
	value := run()
	cache[s] = value
	return value
}

// Keep one result for the whole run.
func (s *Site) once(run func() Value) Value {
	if !s.done {
		s.kept, s.done = run(), true
	}
	return s.kept
}

func (s *Site) unbound() Value {
	panic(s.fail("an external node needs a binding to run"))
}

// An external node bound to a Go function. Go does not know Devon types,
// so the values are changed and checked on every call, as in Python.
func (s *Site) bound(function any, result Value) Value {
	fn := reflect.ValueOf(function)
	code := func(e *Frame) Value {
		kind := fn.Type()
		if kind.NumIn() != len(e.args) || kind.IsVariadic() {
			panic(s.fail(fmt.Sprintf("the bound function is %v", kind)))
		}
		in := make([]reflect.Value, len(e.args))
		for i, arg := range e.args {
			in[i] = s.toGo(arg, kind.In(i))
		}
		return s.fromGo(fn.Call(in), result)
	}
	return &Fn{s, code, nil}
}

func (s *Site) toGo(value Value, want reflect.Type) reflect.Value {
	if option, ok := value.(Opt); ok {
		if option.tag == "None" {
			return reflect.Zero(want)
		}
		value = option.value
	}
	got := reflect.ValueOf(value)
	switch {
	case got.CanInt() && want.Kind() >= reflect.Int && want.Kind() <= reflect.Int64 && !reflect.Zero(want).OverflowInt(got.Int()):
		return got.Convert(want)
	case got.Kind() == want.Kind() && (want.Kind() == reflect.String || want.Kind() == reflect.Bool):
		return got.Convert(want)
	}
	panic(s.fail(fmt.Sprintf("the bound function takes %v, not %v", want, text(value))))
}

// A result of a Go function as a value of type `ty`. A last result of
// type error is an Err for Result<T, Text>, else a fault. A last result
// of type bool says if an Option has a value.
func (s *Site) fromGo(out []reflect.Value, ty Value) Value {
	last := len(out) - 1
	if last >= 0 && out[last].Type() == reflect.TypeFor[error]() {
		if err, _ := out[last].Interface().(error); err != nil {
			if shape, ok := ty.([]Value); ok && shape[0] == "Result" && shape[2] == "Text" {
				return Opt{"Err", err.Error()}
			}
			panic(s.fail("the bound function failed: " + err.Error()))
		}
		out = out[:last]
	}
	if shape, ok := ty.([]Value); ok {
		if shape[0] == "Result" {
			return Opt{"Ok", s.fromGo(out, shape[1])}
		}
		if len(out) == 2 && out[1].Kind() == reflect.Bool {
			if !out[1].Bool() {
				return Opt{"None", nil}
			}
			return Opt{"Some", s.fromGo(out[:1], shape[1])}
		}
		if len(out) == 1 && (out[0].Kind() == reflect.Pointer || out[0].Kind() == reflect.Interface) {
			if out[0].IsNil() {
				return Opt{"None", nil}
			}
			return Opt{"Some", s.fromGo([]reflect.Value{out[0].Elem()}, shape[1])}
		}
		return Opt{"Some", s.fromGo(out, shape[1])}
	}
	if len(out) == 1 {
		value := out[0]
		switch {
		case ty == "Int" && value.CanInt():
			return value.Int()
		case ty == "Int" && value.CanUint() && value.Uint() < 1<<63:
			return int64(value.Uint())
		case ty == "Text" && value.Kind() == reflect.String:
			return value.String()
		case ty == "Bool" && value.Kind() == reflect.Bool:
			return value.Bool()
		}
	}
	shown := make([]string, len(out))
	for i, value := range out {
		shown[i] = fmt.Sprintf("%#v", value.Interface())
	}
	message := fmt.Sprintf("the bound function gave %s, which is not a value of type %v", strings.Join(shown, ", "), ty)
	panic(s.fail(message))
}

// Read the arguments by the types of the parameters, run, give the text.
func run(params []Value, program func(*Frame) Value, args []string) (line string, err error) {
	defer func() {
		if caught := recover(); caught != nil {
			message, ok := caught.(fault)
			if !ok {
				panic(caught)
			}
			err = fmt.Errorf("%s", message)
		}
	}()
	values := make([]Value, len(params))
	for i, ty := range params {
		values[i] = read(ty, args[i])
	}
	value := program(nil)
	if function, ok := value.(*Fn); ok {
		value = function.call(values)
	}
	return text(value), nil
}

func start(params []Value, program func(*Frame) Value) {
	line, err := run(params, program, os.Args[1:])
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Println(line)
}

type Case struct {
	params  []Value
	program func(*Frame) Value
	args    []Value
}

// The test kit: one line for each case, a result or an error, with a
// back slash and a new line written as two characters.
func check(cases []Case) {
	escape := strings.NewReplacer("\\", "\\\\", "\n", "\\n")
	for _, c := range cases {
		args := make([]string, len(c.args))
		for i, arg := range c.args {
			args[i] = arg.(string)
		}
		line, err := run(c.params, c.program, args)
		if err != nil {
			line = "error: " + err.Error()
		}
		fmt.Println(escape.Replace(line))
	}
}

type Route struct {
	method, path string
	keys         []Value
	body         bool
	handler      func(*Frame) Value
	params       []Value
}

var ROUTES []Route

// Answer one web request: the status and the text.
func respond(method, path string, query map[string][]string, body string) (int, string) {
	for _, route := range ROUTES {
		parts, got := strings.Split(route.path, "/"), strings.Split(path, "/")
		fits := len(parts) == len(got)
		for i := 0; fits && i < len(parts); i++ {
			fits = (parts[i] == "{}" && got[i] != "") || parts[i] == got[i]
		}
		if route.method != method || !fits {
			continue
		}
		var values []string
		for i, part := range parts {
			if part == "{}" {
				values = append(values, got[i])
			}
		}
		for _, key := range route.keys {
			found, ok := query[key.(string)]
			if !ok {
				return 400, fmt.Sprintf("the query value \"%s\" is missing", key)
			}
			values = append(values, found[0])
		}
		if route.body {
			values = append(values, body)
		}
		// A value that cannot be read is a 400; a program error is a 500.
		status, answer := 400, ""
		func() {
			defer func() {
				if caught := recover(); caught != nil {
					answer = fmt.Sprint(caught)
				}
			}()
			args := make([]Value, len(values))
			for i, value := range values {
				args[i] = read(route.params[i], value)
			}
			status = 500
			value := route.handler(nil).(*Fn).call(args)
			status = 200
			// Nothing is a 404; an error value is a 400.
			if option, ok := value.(Opt); ok {
				switch option.tag {
				case "None":
					status, answer = 404, "not found"
					return
				case "Err":
					status = 400
				}
				value = option.value
			}
			answer = text(value)
		}()
		return status, answer
	}
	return 404, "no route for " + method + " " + path
}

// A small server for this machine only.
func serve(port string) {
	listener, err := net.Listen("tcp", "127.0.0.1:"+port)
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Printf("listening on http://%v\n", listener.Addr())
	handler := http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		body, _ := io.ReadAll(r.Body)
		status, answer := respond(r.Method, r.URL.Path, r.URL.Query(), string(body))
		w.Header().Set("Content-Type", "text/plain; charset=utf-8")
		w.WriteHeader(status)
		io.WriteString(w, answer)
	})
	http.Serve(listener, handler)
}
