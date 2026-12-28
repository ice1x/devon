// The Devon runtime for Scala 3. Devon puts the code of a program below it.
// It has the same rules as devon-core and the Go runtime.
import com.sun.net.httpserver.HttpServer
import java.io.{FileDescriptor, FileOutputStream, PrintStream}
import java.lang.reflect.{InvocationTargetException, Method, Modifier}
import java.net.{InetSocketAddress, URLDecoder}
import java.nio.charset.StandardCharsets.UTF_8
import scala.collection.mutable

object Main {
  val DAY = 86_400_000L
  val OUT = new PrintStream(new FileOutputStream(FileDescriptor.out), true, UTF_8)
  val ERR = new PrintStream(new FileOutputStream(FileDescriptor.err), true, UTF_8)

  // A fault of the program: its text is the error.
  final class Fault(message: String) extends RuntimeException(message)

  // Some, None, Ok and Err values.
  final case class Opt(tag: String, value: Any)
  final case class Money(amount: Dec, currency: String)
  final case class Date(days: Long)
  // A moment in milliseconds from 1970 UTC, shown at an offset in minutes.
  final case class DateTime(millis: Long, offset: Long)
  final case class Duration(millis: Long)
  final case class Tup(items: Vector[Any])

  // A value of an Enum type: its case, by place, and the value.
  final case class Choice(index: Int, value: Any)
  // Pairs of a key and a value, with the keys in order.
  final case class Dict(keys: Vector[Any], values: Vector[Any]) {
    // The first place whose key is not less than this key.
    def place(key: Any): Int = keys.indexWhere(!less(_, key)) match {
      case -1 => keys.length
      case at => at
    }
    def has(at: Int, key: Any): Boolean = at < keys.length && !less(key, keys(at))
    def put(key: Any, value: Any): Dict = {
      val at = place(key)
      if (has(at, key)) Dict(keys, values.updated(at, value))
      else Dict(keys.patch(at, Seq(key), 0), values.patch(at, Seq(value), 0))
    }
  }
  // The data of Round and Div.
  final case class Round(places: Int, mode: String)
  // The data of Param.
  final case class At(depth: Int, index: Int)

  type Code = Frame => Any

  val NONE = Opt("None", null)

  def h(hex: String): String = new String(hex.grouped(2).map(Integer.parseInt(_, 16).toByte).toArray, UTF_8)

  // The name of a type with the types inside it, like "Option<Int>".
  def ty(name: String, inner: String*): String =
    if (name == "Tuple") inner.mkString("(", ", ", ")")
    else if (inner.isEmpty) name
    else inner.mkString(name + "<", ", ", ">")

  val LIMIT = BigInt(1) << 127

  def fits128(x: BigInt): Boolean = x < LIMIT && x >= -LIMIT

  def ten(power: Int): BigInt = BigInt(10).pow(power)

  // n / d as a whole number, rounded with mode.
  def divide(n: BigInt, d: BigInt, mode: String): BigInt = {
    val (whole, r) = n /% d
    val rest = r.abs
    val half = rest.compare(d.abs - rest)
    val up = !(mode == "down" || half < 0) && !(mode == "half_even" && half == 0 && !whole.testBit(0))
    if (up && (n.signum < 0) == (d.signum < 0)) whole + 1
    else if (up) whole - 1
    else whole
  }

  // The number units / 10^scale, with no zeros at the end of the fraction.
  final case class Dec(units: BigInt, scale: Int) {
    def raised(to: Int): Option[BigInt] =
      if (to < scale || to - scale > 38) None
      else Some(units * ten(to - scale)).filter(fits128)

    def add(other: Dec, sub: Boolean): Option[Dec] = {
      val to = scale.max(other.scale)
      for (a <- raised(to); b <- other.raised(to); sum = if (sub) a - b else a + b if fits128(sum); out <- Dec.make(sum, to))
        yield out
    }

    def mul(other: Dec): Option[Dec] = {
      val out = units * other.units
      if (fits128(out)) Dec.make(out, scale + other.scale) else None
    }

    def cmp(other: Dec): Int = {
      val to = scale.max(other.scale)
      // A number that does not fit is further from zero than the other.
      (raised(to), other.raised(to)) match {
        case (None, _) => units.compare(BigInt(0))
        case (_, None) => BigInt(0).compare(other.units)
        case (Some(a), Some(b)) => a.compare(b)
      }
    }

    def round(places: Int, mode: String): Dec =
      if (scale <= places) this else Dec.normal(divide(units, ten(scale - places), mode), places)

    // Both sides are made whole numbers first; None if one does not fit.
    def div(other: Dec, places: Int, mode: String): Option[Dec] = {
      val shift = places + other.scale - scale
      if (shift > 38 || shift < -38) return None
      val n = units * ten(shift.max(0))
      val m = other.units * ten((-shift).max(0))
      if (!fits128(n) || !fits128(m)) None else Dec.make(divide(n, m, mode), places)
    }

    override def toString: String = {
      var text = units.abs.toString
      if (text.length < scale + 1) text = "0" * (scale + 1 - text.length) + text
      val sign = if (units.signum < 0) "-" else ""
      if (scale == 0) sign + text
      else sign + text.dropRight(scale) + "." + text.takeRight(scale)
    }
  }

  object Dec {
    def normal(units: BigInt, scale: Int): Dec = {
      var (u, s) = (units, scale)
      while (s > 0 && u % 10 == 0) { u /= 10; s -= 1 }
      Dec(u, s)
    }

    def make(units: BigInt, scale: Int): Option[Dec] = {
      val number = normal(units, scale)
      if (fits128(units) && number.scale <= 38) Some(number) else None
    }
  }

  def dec(units: String, scale: Int): Dec = Dec(BigInt(units), scale)

  def onlyDigits(text: String, many: Boolean): Boolean =
    !(many && text.isEmpty) && text.forall(c => c >= '0' && c <= '9')

  def parseDec(text: String): Option[Dec] = {
    val number = text.stripPrefix("-")
    val point = number.indexOf('.')
    val whole = if (point < 0) number else number.substring(0, point)
    val fraction = if (point < 0) "" else number.substring(point + 1)
    if (!onlyDigits(whole, true) || !onlyDigits(fraction, false) || (point >= 0 && fraction.isEmpty) || fraction.length > 255)
      return None
    val units = BigInt(whole + fraction)
    if (units >= LIMIT) None else Dec.make(if (number == text) units else -units, fraction.length)
  }

  def toDays(y: Long, month: Long, day: Long): Long = {
    val year = if (month <= 2) y - 1 else y
    val (era, inEra) = (Math.floorDiv(year, 400L), Math.floorMod(year, 400L))
    val shifted = if (month > 2) month - 3 else month + 9
    val inYear = (153 * shifted + 2) / 5 + day - 1
    era * 146_097 + inEra * 365 + inEra / 4 - inEra / 100 + inYear - 719_468
  }

  def fromDays(all: Long): (Long, Long, Long) = {
    val days = all + 719_468
    val (era, inEra) = (Math.floorDiv(days, 146_097L), Math.floorMod(days, 146_097L))
    val year = (inEra - inEra / 1460 + inEra / 36_524 - inEra / 146_096) / 365
    val inYear = inEra - (365 * year + year / 4 - year / 100)
    val part = (5 * inYear + 2) / 153
    val month = if (part < 10) part + 3 else part - 9
    (year + era * 400 + (if (month <= 2) 1 else 0), month, inYear - (153 * part + 2) / 5 + 1)
  }

  def goodDate(days: Long): Boolean = toDays(1, 1, 1) <= days && days <= toDays(9999, 12, 31)

  def plus(a: Long, b: Long, sub: Boolean): Option[Long] =
    try Some(if (sub) Math.subtractExact(a, b) else Math.addExact(a, b))
    catch { case _: ArithmeticException => None }

  // A day the month does not have becomes its last day.
  def plusMonths(date: Date, months: Long): Option[Date] = {
    val (year, month, day) = fromDays(date.days)
    plus(year * 12 + month - 1, months, false).flatMap { all =>
      val (y, m) = (Math.floorDiv(all, 12L), Math.floorMod(all, 12L) + 1)
      if (y < 1 || y > 9999) None
      else {
        val next = if (m == 12) toDays(y + 1, 1, 1) else toDays(y, m + 1, 1)
        Some(toDays(y, m, day.min(next - toDays(y, m, 1)))).filter(goodDate).map(Date(_))
      }
    }
  }

  def showDate(days: Long): String = {
    val (year, month, day) = fromDays(days)
    f"$year%04d-$month%02d-$day%02d"
  }

  def moment(millis: Long, offset: Long): Option[DateTime] =
    plus(millis, offset * 60_000, false)
      .filter(local => offset > -24 * 60 && offset < 24 * 60 && goodDate(Math.floorDiv(local, DAY)))
      .map(_ => DateTime(millis, offset))

  def showDateTime(d: DateTime): String = {
    val local = d.millis + d.offset * 60_000
    val inDay = Math.floorMod(local, DAY)
    val (seconds, millis) = (inDay / 1000, inDay % 1000)
    var text = f"${showDate(Math.floorDiv(local, DAY))}T${seconds / 3600}%02d:${seconds / 60 % 60}%02d:${seconds % 60}%02d"
    if (millis != 0) text += f".$millis%03d"
    val offset = d.offset.abs
    text + f"${if (d.offset < 0) "-" else "+"}${offset / 60}%02d:${offset % 60}%02d"
  }

  // A whole number written with exactly these characters.
  def digits(text: String, start: Int, end: Int): Option[Long] =
    if (end > text.length || !onlyDigits(text.substring(start, end), true)) None
    else Some(text.substring(start, end).toLong)

  def parseDate(text: String): Option[Date] =
    for {
      year <- digits(text, 0, 4); month <- digits(text, 5, 7); day <- digits(text, 8, 10)
      if text.length == 10 && text(4) == '-' && text(7) == '-'
      days = toDays(year, month, day)
      if fromDays(days) == (year, month, day) && goodDate(days)
    } yield Date(days)

  def parseDateTime(text: String): Option[DateTime] = {
    if (text.length < 20) return None
    val parts = for {
      date <- parseDate(text.substring(0, 10)); hour <- digits(text, 11, 13)
      minute <- digits(text, 14, 16); second <- digits(text, 17, 19)
    } yield (date, hour, minute, second)
    val (date, hour, minute, second) = parts.getOrElse(return None)
    val marks = text(10) == 'T' && text(13) == ':' && text(16) == ':'
    var millis = 0L
    var zone = text.substring(19)
    if (text(19) == '.') {
      millis = digits(text, 20, 23).getOrElse(return None)
      zone = text.substring(23)
    }
    var offset = 0L
    if (zone.isEmpty) return None
    if (zone != "Z") {
      val good = zone.length == 6 && zone(3) == ':' && (zone(0) == '+' || zone(0) == '-')
      val hours = digits(zone, 1, 3).getOrElse(return None)
      val minutes = digits(zone, 4, 6).getOrElse(return None)
      if (!good || minutes >= 60) return None
      offset = hours * 60 + minutes
      if (zone(0) == '-') offset = -offset
    }
    if (!marks || hour >= 24 || minute >= 60 || second >= 60) return None
    val local = date.days * DAY + ((hour * 60 + minute) * 60 + second) * 1000 + millis
    moment(local - offset * 60_000, offset)
  }

  def parseDuration(text: String): Option[Duration] =
    if (!text.endsWith("s")) None
    else parseDec(text.dropRight(1)).flatMap(_.raised(3)).filter(_.isValidLong).map(m => Duration(m.toLong))

  // The arguments of one call, the frame of the function around it, and
  // the function that made it, for Self.
  final class Frame(val args: Array[Any], val outer: Frame, val me: Fn) {
    val cache = mutable.HashMap[Site, Any]()
  }

  // How many calls can be inside each other, as in the interpreter.
  val Deep = 1000
  var calls = 0

  def frame(env: Frame, depth: Int): Frame = if (depth == 0) env else frame(env.outer, depth - 1)

  final class Fn(val site: Site, code: Code, val env: Frame) {
    def call(args: Any*): Any = {
      if (calls >= Deep) throw site.fail("the calls go too deep")
      calls += 1
      try code(new Frame(args.toArray, env, this))
      finally calls -= 1
    }
  }

  // The text form of a value, the same as in the interpreter.
  def text(value: Any): String = value match {
    case fn: Fn => "fn " + fn.site.hash
    case Opt(tag, value) => if (tag == "None") "None" else s"$tag(${inner(value)})"
    case Money(amount, currency) => s"$amount $currency"
    case Date(days) => showDate(days)
    case d: DateTime => showDateTime(d)
    case Duration(millis) => s"${Dec.normal(BigInt(millis), 3)}s"
    case list: Vector[?] => list.map(inner).mkString("[", ", ", "]")
    case Tup(items) => items.map(inner).mkString("(", ", ", ")")
    case Choice(index, value) => s"$index(${inner(value)})"
    case Dict(keys, values) => keys.zip(values).map((k, v) => inner(k) + ": " + inner(v)).mkString("{", ", ", "}")
    case other => other.toString
  }

  // A value inside another one: text is quoted, so it can be read back.
  def inner(value: Any): String = value match {
    case word: String => "\"" + word.replace("\\", "\\\\").replace("\"", "\\\"") + "\""
    case other => text(other)
  }

  def equal(a: Any, b: Any): Boolean = (a, b) match {
    case (Opt(x, v), Opt(y, w)) => x == y && (x == "None" || equal(v, w))
    case (x: Fn, y: Fn) => (x.site eq y.site) && (x.env eq y.env)
    case (Tup(x), Tup(y)) => equal(x, y)
    case (Choice(i, v), Choice(j, w)) => i == j && equal(v, w)
    case (Dict(k, v), Dict(l, w)) => equal(k, l) && equal(v, w)
    case (x: Vector[?], y: Vector[?]) => x.length == y.length && x.zip(y).forall(equal)
    case _ => a == b
  }

  // Texts are compared by code points, as UTF-8 bytes are.
  def compareText(a: String, b: String): Int = {
    val (x, y) = (a.codePoints.toArray, b.codePoints.toArray)
    x.zip(y).find(_ != _).map((p, q) => p.compare(q)).getOrElse(x.length.compare(y.length))
  }

  def less(a: Any, b: Any): Boolean = (a, b) match {
    case (x: Money, y: Money) => x.amount.cmp(y.amount) < 0
    case (x: Dec, y: Dec) => x.cmp(y) < 0
    case (x: Date, y: Date) => x.days < y.days
    case (x: DateTime, y: DateTime) => x.millis < y.millis
    case (x: Duration, y: Duration) => x.millis < y.millis
    case (x: String, y: String) => compareText(x, y) < 0
    case (x: Long, y: Long) => x < y
    case _ => false
  }

  // The result, or None if it does not fit in its type. a + b, or a - b.
  def add(a: Any, b: Any, sub: Boolean): Option[Any] = (a, b) match {
    case (x: Money, y: Money) => x.amount.add(y.amount, sub).map(Money(_, x.currency))
    case (x: Date, y: Date) => Some(x.days - y.days)
    case (x: Date, y: Long) => plus(x.days, y, sub).filter(goodDate).map(Date(_))
    case (x: DateTime, y: DateTime) => Some(Duration(x.millis - y.millis))
    case (x: DateTime, y: Duration) => plus(x.millis, y.millis, sub).flatMap(moment(_, x.offset))
    case (x: Duration, y: Duration) => plus(x.millis, y.millis, sub).map(Duration(_))
    case (x: Dec, y: Dec) => x.add(y, sub)
    case (x: String, y: String) => Some(x + y)
    case (x: Long, y: Long) => plus(x, y, sub)
    case _ => None
  }

  def div(a: Any, b: Any, r: Round): Option[Any] = (a, b) match {
    case (x: Money, y: Dec) => x.amount.div(y, r.places, r.mode).map(Money(_, x.currency))
    case (x: Dec, y: Dec) => x.div(y, r.places, r.mode)
    case (x: Long, y: Long) => Some(divide(BigInt(x), BigInt(y), r.mode)).filter(_.isValidLong).map(_.toLong)
    case _ => None
  }

  def mul(a: Any, b: Any): Option[Any] = (a, b) match {
    case (x: Money, y: Dec) => x.amount.mul(y).map(Money(_, x.currency))
    case (x: Dec, y: Dec) => x.mul(y)
    case (x: Long, y: Long) =>
      try Some(Math.multiplyExact(x, y))
      catch { case _: ArithmeticException => None }
    case _ => None
  }

  // A value of a type from its text form.
  def parse(ty: Any, value: String): Option[Any] = ty match {
    case "Text" => Some(value)
    case "Bool" => if (value == "true") Some(true) else if (value == "false") Some(false) else None
    case "Int" =>
      val digits = if (value.startsWith("-") || value.startsWith("+")) value.substring(1) else value
      if (onlyDigits(digits, true)) value.toLongOption else None
    case "Decimal" => parseDec(value)
    case "Money" =>
      val space = value.indexOf(' ')
      if (space < 0) None
      else {
        val currency = value.substring(space + 1)
        val code = currency.length == 3 && currency.forall(c => c >= 'A' && c <= 'Z')
        parseDec(value.substring(0, space)).filter(_ => code).map(Money(_, currency))
      }
    case "Date" => parseDate(value)
    case "DateTime" => parseDateTime(value)
    case "Duration" => parseDuration(value)
    case name: String if name.exists("<(".contains(_)) =>
      inside(name, value, 0).collect { case (got, at) if at == value.length => got }
    case _ => None
  }

  type Got = Option[(Any, Int)]

  // The types inside "List<A>" or "(A, B)": split at commas outside < > and ( ).
  def typeArgs(ty: String): Vector[String] = {
    val inner = ty.substring(ty.indexWhere("<(".contains(_)) + 1, ty.length - 1)
    var (depth, start, out) = (0, 0, Vector.empty[String])
    for (i <- 0 to inner.length) {
      val c = if (i < inner.length) inner(i) else ','
      if (c == '<' || c == '(') depth += 1
      if (c == '>' || c == ')') depth -= 1
      if (c == ',' && depth == 0) {
        if (i > start) out :+= inner.substring(start, i)
        start = i + 2
      }
    }
    out
  }

  // `tag(value)`, as in Some(5).
  def wrapped(tag: String, ty: String, s: String, at: Int): Got =
    if (!s.startsWith(tag + "(", at)) None
    else inside(ty, s, at + tag.length + 1).collect {
      case (got, end) if s.startsWith(")", end) => (Opt(tag, got), end + 1)
    }

  // Values between `open` and `close`, with ", " between them.
  def itemsIn(s: String, start: Int, open: Char, close: Char, types: Int => Option[String]): Option[(Vector[Any], Int)] = {
    if (start >= s.length || s(start) != open) return None
    var (at, values) = (start + 1, Vector.empty[Any])
    while (!(at < s.length && s(at) == close)) {
      if (values.nonEmpty) {
        if (!s.startsWith(", ", at)) return None
        at += 2
      }
      types(values.length).flatMap(inside(_, s, at)) match {
        case Some((got, end)) => values :+= got; at = end
        case None => return None
      }
    }
    Some((values, at + 1))
  }

  // A value inside a compound text form and where it ends. Text is
  // quoted. Other simple values end before ",", ")", "]", "}" or, but
  // for DateTime, ":".
  def inside(ty: String, s: String, start: Int): Got = {
    if (ty == "Text") {
      if (start >= s.length || s(start) != '"') return None
      val word = new StringBuilder
      var at = start + 1
      while (at < s.length) {
        var c = s(at)
        if (c == '"') return Some((word.toString, at + 1))
        if (c == '\\') {
          at += 1
          if (at == s.length || (s(at) != '"' && s(at) != '\\')) return None
          c = s(at)
        }
        word += c
        at += 1
      }
      return None
    }
    if (!ty.exists("<(".contains(_))) {
      val stops = if (ty == "DateTime") ",)]}" else ",)]}:"
      val found = s.indexWhere(stops.contains(_), start)
      val end = if (found < 0) s.length else found
      return parse(ty, s.substring(start, end)).map((_, end))
    }
    val types = typeArgs(ty)
    if (ty.startsWith("(")) itemsIn(s, start, '(', ')', types.lift).collect {
      case (values, end) if values.length == types.length => (Tup(values), end)
    }
    else if (ty.startsWith("Option<")) {
      if (s.startsWith("None", start)) Some((NONE, start + 4)) else wrapped("Some", types(0), s, start)
    } else if (ty.startsWith("Result<")) wrapped("Ok", types(0), s, start).orElse(wrapped("Err", types(1), s, start))
    else if (ty.startsWith("Map<")) pairs(types(0), types(1), s, start)
    else if (ty.startsWith("Enum<")) {
      // A case: its place, then its value in brackets: 1("a").
      val end = s.indexOf('(', start)
      val number = if (end < 0) "" else s.substring(start, end)
      if (!number.matches("0|[1-9][0-9]{0,8}") || number.toInt >= types.length) None
      else wrapped("", types(number.toInt), s, end).map((got, at) => (Choice(number.toInt, got.asInstanceOf[Opt].value), at))
    }
    else itemsIn(s, start, '[', ']', _ => Some(types(0)))
  }

  // `{key: value, ...}`, with each key once and in order.
  def pairs(keyType: String, valueType: String, s: String, start: Int): Got = {
    if (start >= s.length || s(start) != '{') return None
    var (at, keys, values) = (start + 1, Vector.empty[Any], Vector.empty[Any])
    while (!(at < s.length && s(at) == '}')) {
      if (keys.nonEmpty) {
        if (!s.startsWith(", ", at)) return None
        at += 2
      }
      val key = inside(keyType, s, at).filter((_, end) => s.startsWith(": ", end))
      key.flatMap((_, end) => inside(valueType, s, end + 2)) match {
        case Some((value, end)) if keys.isEmpty || less(keys.last, key.get._1) =>
          keys :+= key.get._1; values :+= value; at = end
        case _ => return None
      }
    }
    Some((Dict(keys, values), at + 1))
  }

  def read(ty: Any, value: String): Any =
    parse(ty, value).getOrElse(throw new Fault(s"argument \"$value\" is not a value of type $ty"))

  // The Unicode code points of a text, each as its own text.
  def chars(text: String): Vector[Any] = text.codePoints.toArray.toVector.map(c => new String(Character.toChars(c)))

  // A node inside the code.
  final class Site(val kind: String, val hash: String, val data: Any) {
    private var kept: Any = null
    private var done = false

    def fail(message: String) = new Fault(s"$kind $hash: $message")

    def strict(inputs: Array[Any]): Any = kind match {
      case "Int" | "Bool" | "Text" | "Decimal" | "Date" | "DateTime" | "Duration" => data
      case "None" => NONE
      case "Some" | "Ok" | "Err" => Opt(kind, inputs(0))
      case "Money" => Money(inputs(0).asInstanceOf[Dec], data.asInstanceOf[String])
      case "Not" => !inputs(0).asInstanceOf[Boolean]
      case "List" => inputs.toVector
      case "Tuple" => Tup(inputs.toVector)
      case "ToDecimal" => Dec(BigInt(inputs(0).asInstanceOf[Long]), 0)
      case "ToInt" =>
        val number = inputs(0).asInstanceOf[Dec]
        if (number.scale > 0) throw fail("the number is not whole")
        if (!number.units.isValidLong) throw fail("the result does not fit in its type")
        number.units.toLong
      case "Amount" => inputs(0).asInstanceOf[Money].amount
      case "Currency" => inputs(0).asInstanceOf[Money].currency
      case "Field" => inputs(0).asInstanceOf[Tup].items(data.asInstanceOf[Int])
      case "Case" => Choice(data.asInstanceOf[Int], inputs(0))
      case "Map" => Dict(Vector.empty, Vector.empty)
      case "Put" => inputs(0).asInstanceOf[Dict].put(inputs(1), inputs(2))
      case "Lookup" =>
        val d = inputs(0).asInstanceOf[Dict]
        val at = d.place(inputs(1))
        if (d.has(at, inputs(1))) Opt("Some", d.values(at)) else NONE
      case "Keys" => inputs(0).asInstanceOf[Dict].keys
      case "Sort" =>
        val items = inputs(0).asInstanceOf[Vector[Any]]
        if (items.collect { case m: Money => m.currency }.distinct.length > 1) throw fail("the two amounts have different currencies")
        items.sortWith(less)
      case "Size" => inputs(0).asInstanceOf[Vector[Any]].length.toLong
      case "Get" =>
        val items = inputs(0).asInstanceOf[Vector[Any]]
        val at = inputs(1).asInstanceOf[Long]
        if (at < 0 || at >= items.length) NONE else Opt("Some", items(at.toInt))
      case "Append" => inputs(0).asInstanceOf[Vector[Any]] :+ inputs(1)
      case "Split" =>
        val (word, by) = (inputs(0).asInstanceOf[String], inputs(1).asInstanceOf[String])
        if (by.isEmpty) chars(word)
        else word.split(java.util.regex.Pattern.quote(by), -1).toVector
      case "Join" => inputs(0).asInstanceOf[Vector[Any]].mkString(inputs(1).asInstanceOf[String])
      case "Show" => text(inputs(0))
      case "Parse" => parse(data, inputs(0).asInstanceOf[String]).map(Opt("Some", _)).getOrElse(NONE)
      case "Length" =>
        val word = inputs(0).asInstanceOf[String]
        word.codePointCount(0, word.length).toLong
      case "Contains" => inputs(0).asInstanceOf[String].contains(inputs(1).asInstanceOf[String])
      case "Slice" =>
        val all = chars(inputs(0).asInstanceOf[String])
        val start = inputs(1).asInstanceOf[Long].max(0).min(all.length)
        val end = inputs(2).asInstanceOf[Long].max(start).min(all.length)
        all.slice(start.toInt, end.toInt).mkString
      case "DateOf" =>
        val m = inputs(0).asInstanceOf[DateTime]
        Date(Math.floorDiv(m.millis + m.offset * 60_000, DAY))
      case "Weekday" => Math.floorMod(inputs(0).asInstanceOf[Date].days + 3, 7L) + 1
      case "Year" => fromDays(inputs(0).asInstanceOf[Date].days)._1
      case "Month" => fromDays(inputs(0).asInstanceOf[Date].days)._2
      case "Day" => fromDays(inputs(0).asInstanceOf[Date].days)._3
      case "Round" =>
        val round = data.asInstanceOf[Round]
        inputs(0) match {
          case Money(amount, currency) => Money(amount.round(round.places, round.mode), currency)
          case number: Dec => number.round(round.places, round.mode)
        }
      case _ =>
        val (a, b) = (inputs(0), inputs(1))
        if (kind == "Equal") return equal(a, b)
        (a, b) match {
          case (x: Money, y: Money) if x.currency != y.currency => throw fail("the two amounts have different currencies")
          case _ =>
        }
        if (kind == "Less") return less(a, b)
        val zero = b match {
          case n: Long => n == 0
          case d: Dec => d.units == 0
          case _ => false
        }
        if (kind == "Div" && zero) throw fail("division by zero")
        val result = kind match {
          case "Div" => div(a, b, data.asInstanceOf[Round])
          case "Mul" => mul(a, b)
          case "AddMonths" => plusMonths(a.asInstanceOf[Date], b.asInstanceOf[Long])
          case _ => add(a, b, kind == "Sub")
        }
        result.getOrElse(throw fail("the result does not fit in its type"))
    }

    def truth(value: Any): Boolean = value.asInstanceOf[Boolean]

    def param(env: Frame): Any = {
      val at = data.asInstanceOf[At]
      frame(env, at.depth).args(at.index)
    }

    // Self: the function value that made the frame at this depth.
    def me(env: Frame): Any = frame(env, data.asInstanceOf[At].depth).me

    def function(code: Code, env: Frame): Any = new Fn(this, code, env)

    def call(function: Any, args: Array[Any]): Any = function.asInstanceOf[Fn].call(args*)

    // Match: only the branch of the case that happened runs.
    def pick(value: Any, first: => Any, second: => Any): Any = {
      val option = value.asInstanceOf[Opt]
      if (option.tag == "None") second
      else (if (option.tag == "Some" || option.tag == "Ok") first else second).asInstanceOf[Fn].call(option.value)
    }

    // Switch: only the function of the case runs.
    def choose(value: Any, branches: Array[Code], e: Frame): Any = {
      val c = value.asInstanceOf[Choice]
      branches(c.index)(e).asInstanceOf[Fn].call(c.value)
    }

    // Loop: the body gets the value so far and the step, from 0.
    def repeat(count: Any, start: Any, body: Any): Any = {
      var value = start
      for (step <- 0L until count.asInstanceOf[Long]) value = body.asInstanceOf[Fn].call(value, step)
      value
    }

    // Fold: the body gets the value so far and each item.
    def fold(items: Any, start: Any, body: Any): Any =
      items.asInstanceOf[Vector[Any]].foldLeft(start)((value, item) => body.asInstanceOf[Fn].call(value, item))

    // Keep one result for each frame at this depth.
    def framed(env: Frame, depth: Int, run: => Any): Any = frame(env, depth).cache.getOrElseUpdate(this, run)

    // Keep one result for the whole run.
    def once(run: => Any): Any = {
      if (!done) { kept = run; done = true }
      kept
    }

    def unbound(): Any = throw fail("an external node needs a binding to run")

    // An external node bound to a public static JVM method `Class:name`.
    // Values are changed and checked on every call, as in Python.
    def bound(function: String, result: String): Any = {
      val mark = function.lastIndexOf(':').max(function.lastIndexOf('.'))
      val (owner, name) = (function.substring(0, mark.max(0)), function.substring(mark + 1))
      val methods = Seq(owner, "java.lang." + owner).iterator
        .flatMap(path => scala.util.Try(Class.forName(path)).toOption)
        .nextOption()
        .toSeq
        .flatMap(_.getMethods.filter(m => m.getName == name && Modifier.isStatic(m.getModifiers)))
      if (methods.isEmpty) throw fail("scala has no function " + function)
      new Fn(this, e => {
        methods.iterator.flatMap(method => take(method, e.args).map(method -> _)).nextOption() match {
          case None => throw fail("the bound function takes other values than " + e.args.map(text).mkString(", "))
          case Some((method, args)) =>
            try give(method.invoke(null, args*), result)
            catch {
              case error: InvocationTargetException =>
                val message = String.valueOf(error.getCause.getMessage)
                if (result.startsWith("Result<") && result.endsWith(", Text>")) Opt("Err", message)
                else throw fail("the bound function failed: " + message)
            }
        }
      }, null)
    }

    // The arguments as values of the method, if they fit.
    def take(method: Method, args: Array[Any]): Option[Array[AnyRef]] = {
      val types = method.getParameterTypes
      if (types.length != args.length) return None
      val out = args.zip(types).map { (arg, t) =>
        val value = arg match {
          case Opt(_, inner) => inner
          case other => other
        }
        value match {
          case null if !t.isPrimitive => Some(null)
          case n: Long if t == classOf[Long] || t == classOf[java.lang.Long] => Some(java.lang.Long.valueOf(n))
          case n: Long if (t == classOf[Int] || t == classOf[Integer]) && n.isValidInt => Some(Integer.valueOf(n.toInt))
          case b: Boolean if t == classOf[Boolean] || t == classOf[java.lang.Boolean] => Some(java.lang.Boolean.valueOf(b))
          case s: String if t.isAssignableFrom(classOf[String]) => Some(s)
          case _ => None
        }
      }
      if (out.forall(_.isDefined)) Some(out.map(_.get.asInstanceOf[AnyRef])) else None
    }

    // A JVM value as a value of type `ty`. null and an empty Optional are None.
    def give(value: Any, ty: String): Any = {
      if (ty.startsWith("Result<")) return Opt("Ok", give(value, ty.substring(7, ty.lastIndexOf(", "))))
      if (ty.startsWith("Option<")) {
        val inner = value match {
          case o: java.util.Optional[?] => o.asInstanceOf[java.util.Optional[Any]].orElse(null)
          case other => other
        }
        return if (inner == null) NONE else Opt("Some", give(inner, ty.substring(7, ty.length - 1)))
      }
      (ty, value) match {
        case ("Int", n: java.lang.Long) => n.longValue
        case ("Int", n: Integer) => n.longValue
        case ("Int", n: java.lang.Short) => n.longValue
        case ("Int", n: java.lang.Byte) => n.longValue
        case ("Text", s: String) => s
        case ("Bool", b: java.lang.Boolean) => b.booleanValue
        case _ =>
          val shown = value match {
            case s: String => "\"" + s + "\""
            case other => String.valueOf(other)
          }
          throw fail(s"the bound function gave $shown, which is not a value of type $ty")
      }
    }
  }

  // Read the arguments by the types of the parameters, run, give the text.
  def run(params: Array[Any], program: Code, args: Array[String]): String = {
    val values = params.indices.map(i => read(params(i), args(i)))
    text(program(null) match {
      case fn: Fn => fn.call(values*)
      case value => value
    })
  }

  def start(params: Array[Any], program: Code, args: Array[String]): Unit =
    try OUT.println(run(params, program, args))
    catch {
      case error: Fault =>
        ERR.println(error.getMessage)
        sys.exit(1)
    }

  // One case of the test kit. Each is its own class, so no method of the
  // kit is too big for the JVM.
  abstract class Case {
    var params: Array[Any] = null
    var args: Array[Any] = null
    var program: Code = null

    def define(): Unit

    def set(params: Array[Any], program: Code, args: Array[Any]): Unit = {
      this.params = params
      this.program = program
      this.args = args
    }
  }

  // The test kit: one line for each case, a result or an error, with a
  // back slash and a new line written as two characters.
  def check(cases: Array[Case]): Unit =
    for (c <- cases) {
      c.define()
      val line =
        try run(c.params, c.program, c.args.map(_.asInstanceOf[String]))
        catch { case error: Fault => "error: " + error.getMessage }
      OUT.println(line.replace("\\", "\\\\").replace("\n", "\\n"))
    }

  final case class Route(method: String, path: String, keys: Array[Any], body: Boolean, handler: Code, params: Array[Any])

  var ROUTES: Array[Route] = Array()

  // Answer one web request: the status and the text.
  def respond(method: String, path: String, query: Map[String, String], body: String): (Int, String) = {
    for (route <- ROUTES) {
      val (parts, got) = (route.path.split("/", -1), path.split("/", -1))
      val fits = parts.length == got.length && parts.zip(got).forall((p, g) => (p == "{}" && g.nonEmpty) || p == g)
      if (route.method == method && fits) {
        val values = mutable.ArrayBuffer[String]()
        for (i <- parts.indices if parts(i) == "{}") values += got(i)
        for (key <- route.keys) {
          query.get(key.asInstanceOf[String]) match {
            case None => return (400, s"the query value \"$key\" is missing")
            case Some(found) => values += found
          }
        }
        if (route.body) values += body
        // A value that cannot be read is a 400; a program error is a 500.
        var status = 400
        return try {
          val args = values.indices.map(i => read(route.params(i), values(i)))
          status = 500
          val value = route.handler(null).asInstanceOf[Fn].call(args*)
          status = 200
          // Nothing is a 404; an error value is a 400.
          value match {
            case Opt("None", _) => (404, "not found")
            case Opt(tag, inner) => (if (tag == "Err") 400 else 200, text(inner))
            case other => (200, text(other))
          }
        } catch { case error: Fault => (status, error.getMessage) }
      }
    }
    (404, s"no route for $method $path")
  }

  // A small server for this machine only.
  def serve(port: String): Unit = {
    val server = HttpServer.create(new InetSocketAddress("127.0.0.1", port.toInt), 0)
    server.createContext("/", exchange => {
      val raw = Option(exchange.getRequestURI.getRawQuery).getOrElse("")
      val pairs = raw.split("&").filter(_.nonEmpty).map(_.split("=", 2)).map { parts =>
        URLDecoder.decode(parts(0), UTF_8) -> (if (parts.length > 1) URLDecoder.decode(parts(1), UTF_8) else "")
      }
      val query = pairs.reverse.toMap
      val body = new String(exchange.getRequestBody.readAllBytes, UTF_8)
      val (status, answer) = respond(exchange.getRequestMethod, exchange.getRequestURI.getPath, query, body)
      val bytes = answer.getBytes(UTF_8)
      exchange.getResponseHeaders.set("Content-Type", "text/plain; charset=utf-8")
      exchange.sendResponseHeaders(status, if (bytes.isEmpty) -1 else bytes.length)
      exchange.getResponseBody.write(bytes)
      exchange.close()
    })
    server.start()
    OUT.println(s"listening on http://127.0.0.1:${server.getAddress.getPort}")
  }
