//! The test kit every target must pass.
//!
//! It makes many small programs in a store of its own: arithmetic at
//! the limits, every rounding mode, money in two currencies, text,
//! calendar days, moments, durations, logic, options, results, loops, calls,
//! closures, and arguments that cannot be read. Each runs in the
//! interpreter and in the target; the lines must be the same.

use crate::target::Target;
use crate::{build, execute, records::arguments};
use devon_core::{Currency, Decimal, Hash, Kind, Node, Rounding, Signature, Type};
use devon_eval::compiled::generate_kit;
use devon_store::{Memory, NodeStore, Result, save};
use std::path::Path;

/// A program and the text of its arguments.
type Case = (Hash, Vec<String>);

pub struct Kit(pub Memory);

impl Kit {
    pub fn add(&mut self, kind: Kind, inputs: &[Hash]) -> Hash {
        save(&mut self.0, &Node::new(kind, inputs)).expect("kit programs type-check")
    }

    pub fn param(&mut self, depth: u32, index: u32, ty: Type) -> Hash {
        self.add(Kind::Param { depth, index, ty }, &[])
    }

    pub fn function(&mut self, params: Vec<Type>, result: Type, body: Hash) -> Hash {
        let signature = self.add(Kind::Signature(Signature { params, result }), &[]);
        self.add(Kind::Fn, &[signature, body])
    }

    /// A function that gives its argument back: it tests reading text.
    fn same(&mut self, ty: Type) -> Hash {
        let x = self.param(0, 0, ty.clone());
        self.function(vec![ty.clone()], ty, x)
    }
}

const NUMBERS: [&str; 14] = [
    "0",
    "1",
    "-1",
    "0.5",
    "-2.5",
    "2.5",
    "1.005",
    "-1.005",
    "0.0001",
    "12.34",
    "99999999999999999999999999999999999999",
    "170141183460469231731687303715884105727",
    "-170141183460469231731687303715884105728",
    "0.00000000000000000000000000000000000001",
];

fn cases(kit: &mut Kit) -> Vec<Case> {
    let mut cases = vec![];
    let closed = |cases: &mut Vec<Case>, hash| cases.push((hash, vec![]));

    let ints = [0, 1, -7, i64::MAX, i64::MIN].map(|n| kit.add(Kind::Int(n), &[]));
    for (a, b) in ints.iter().flat_map(|a| ints.iter().map(move |b| (*a, *b))) {
        for kind in [Kind::Add, Kind::Sub, Kind::Mul, Kind::Less, Kind::Equal] {
            closed(&mut cases, kit.add(kind, &[a, b]));
        }
        for (mode, _) in Rounding::ALL {
            closed(&mut cases, kit.add(Kind::Div { places: 0, mode }, &[a, b]));
        }
    }
    let (seven, two) = (kit.add(Kind::Int(-7), &[]), kit.add(Kind::Int(2), &[]));
    for (mode, _) in Rounding::ALL {
        closed(
            &mut cases,
            kit.add(Kind::Div { places: 0, mode }, &[seven, two]),
        );
    }
    // Logic; a broken second input must run only when it decides.
    let yes = kit.add(Kind::Equal, &[ints[0], ints[0]]);
    let no = kit.add(Kind::Equal, &[ints[0], ints[1]]);
    let sum = kit.add(Kind::Add, &[ints[3], ints[3]]);
    let broken = kit.add(Kind::Less, &[sum, ints[0]]);
    for a in [yes, no] {
        closed(&mut cases, kit.add(Kind::Not, &[a]));
        for b in [yes, no, broken] {
            closed(&mut cases, kit.add(Kind::And, &[a, b]));
            closed(&mut cases, kit.add(Kind::Or, &[a, b]));
        }
    }
    let decimals: Vec<_> = NUMBERS
        .iter()
        .filter_map(|text| text.parse::<Decimal>().ok())
        .collect();
    let decimals: Vec<_> = decimals
        .into_iter()
        .map(|d| kit.add(Kind::Decimal(d), &[]))
        .collect();
    let pairs = decimals
        .iter()
        .flat_map(|a| decimals.iter().map(move |b| (*a, *b)));
    for (n, (a, b)) in pairs.enumerate() {
        for kind in [Kind::Add, Kind::Sub, Kind::Mul, Kind::Less, Kind::Equal] {
            closed(&mut cases, kit.add(kind, &[a, b]));
        }
        // Each pair gets one of the places and modes, so all are used.
        let (places, mode) = ((n % 5) as u8, Rounding::ALL[n % 3].0);
        closed(&mut cases, kit.add(Kind::Div { places, mode }, &[a, b]));
    }
    let currencies = ["USD", "JPY"].map(|code| code.parse::<Currency>().unwrap());
    for &number in &decimals {
        for (mode, _) in Rounding::ALL {
            for places in 0..4 {
                closed(&mut cases, kit.add(Kind::Round { places, mode }, &[number]));
            }
        }
        let usd = kit.add(Kind::Money(currencies[0]), &[number]);
        let jpy = kit.add(Kind::Money(currencies[1]), &[decimals[3]]);
        for kind in [Kind::Add, Kind::Sub, Kind::Less, Kind::Equal] {
            closed(&mut cases, kit.add(kind.clone(), &[usd, jpy]));
            closed(&mut cases, kit.add(kind, &[usd, usd]));
        }
        closed(&mut cases, kit.add(Kind::Mul, &[usd, number]));
        let share = Kind::Div {
            places: 2,
            mode: Rounding::HalfEven,
        };
        closed(&mut cases, kit.add(share, &[usd, number]));
        let round = Kind::Round {
            places: 2,
            mode: Rounding::HalfEven,
        };
        closed(&mut cases, kit.add(round, &[usd]));
    }

    let texts =
        ["", "abc", "привет", "a\"b\\c\n{x}"].map(|text| kit.add(Kind::Text(text.into()), &[]));
    for (a, b) in texts
        .iter()
        .flat_map(|a| texts.iter().map(move |b| (*a, *b)))
    {
        for kind in [Kind::Add, Kind::Less, Kind::Equal] {
            closed(&mut cases, kit.add(kind, &[a, b]));
        }
    }

    // Reading arguments, good and bad, by the type of the parameter.
    let read: [(Type, &[&str]); 8] = [
        (
            Type::Int,
            &["42", "-0", "+5", "9223372036854775808", "4x", ""],
        ),
        (Type::Bool, &["true", "false", "True", "1"]),
        (Type::Text, &["", "a b", "{x}"]),
        (
            Type::Decimal,
            &["12.50", "-0.0", "1e3", ".5", "5.", "-", "+1", "1٣"],
        ),
        (
            Type::Money,
            &["12.50 USD", "-1 JPY", "1 usd", "1USD", "1  USD", "x USD"],
        ),
        (
            Type::Date,
            &[
                "2026-12-18",
                "0001-01-01",
                "9999-12-31",
                "2024-02-29",
                "2023-02-29",
                "2026-1-18",
                "10000-01-01",
            ],
        ),
        (
            Type::DateTime,
            &[
                "2026-12-18T09:30:00+03:00",
                "2026-12-18T09:30:00Z",
                "2026-12-18T09:30:00.250-05:30",
                "2026-12-18T09:30:00+24:00",
                "0001-01-01T00:00:00+00:01",
                "9999-12-31T23:59:59.999-23:59",
                "2026-12-18T24:00:00Z",
                "2026-12-18T09:30:00",
                "2026-12-18T09:30:00.5Z",
            ],
        ),
        (
            Type::Duration,
            &[
                "90s",
                "0.25s",
                "-3600s",
                "0.0005s",
                "1s5",
                "9223372036854775.807s",
                "9223372036854775.808s",
            ],
        ),
    ];
    // Each text is read as an argument, by Parse, and shown again by Show.
    for (ty, texts) in read {
        let same = kit.same(ty.clone());
        let text = kit.param(0, 0, Type::Text);
        let parse = kit.add(Kind::Parse(ty.clone()), &[text]);
        let parse = kit.function(vec![Type::Text], Type::option(ty.clone()), parse);
        let x = kit.param(0, 0, ty.clone());
        let show = kit.add(Kind::Show, &[x]);
        let show = kit.function(vec![ty], Type::Text, show);
        for program in [same, parse, show] {
            cases.extend(texts.iter().map(|text| (program, vec![text.to_string()])));
        }
    }

    // Compound values: text inside them is quoted, other values end
    // before ",", ")" or "]".
    let pair = Type::Tuple(vec![Type::Text, Type::Date]);
    let compound: [(Type, &[&str]); 9] = [
        (
            Type::list(Type::Int),
            &[
                "[]",
                "[1, -2, 3]",
                "[1,2]",
                "[1, 2,]",
                "[ 1]",
                "[1] ",
                "[x]",
                "[9223372036854775808]",
            ],
        ),
        (
            Type::list(Type::Text),
            &[
                r#"["a, b", "", "Привет"]"#,
                r#"["say \"hi\"", "back\\slash", "]", ")"]"#,
                r#"[a]"#,
                r#"["a]"#,
                r#"["a\n"]"#,
                r#"["a" ]"#,
                "[\"\u{1F600}\"]",
            ],
        ),
        (
            Type::option(Type::option(Type::Int)),
            &[
                "None",
                "Some(None)",
                "Some(Some(-5))",
                "Some(1",
                "None()",
                "Some (1)",
            ],
        ),
        (
            Type::Result(Box::new(Type::Decimal), Box::new(Type::Text)),
            &["Ok(1.50)", r#"Err("no")"#, "Err(no)", "Ok(-0)", "Ok()"],
        ),
        (
            Type::Tuple(vec![Type::Int, Type::Text, Type::Money]),
            &[
                r#"(1, "x)", 12.50 USD)"#,
                r#"(1, "x")"#,
                r#"(1, "x", 2 USD, 3)"#,
                "(1, x, 2 USD)",
            ],
        ),
        (
            Type::list(pair),
            &[
                r#"[("a", 2026-12-21), ("]", 0001-01-01)]"#,
                r#"[("a", 2026-13-01)]"#,
            ],
        ),
        (
            Type::list(Type::list(Type::Duration)),
            &["[[90s, 0.25s], []]", "[[], [-1s]]", "[[1s5]]"],
        ),
        (
            Type::list(Type::DateTime),
            &[
                "[2026-12-18T09:30:00+03:00, 2026-12-18T09:30:00Z]",
                "[2026-12-18T09:30:00]",
            ],
        ),
        (Type::list(Type::Bool), &["[true, false]", "[True]", "[]"]),
    ];
    for (ty, texts) in compound {
        let same = kit.same(ty.clone());
        let text = kit.param(0, 0, Type::Text);
        let parse = kit.add(Kind::Parse(ty.clone()), &[text]);
        let parse = kit.function(vec![Type::Text], Type::option(ty.clone()), parse);
        let x = kit.param(0, 0, ty.clone());
        let show = kit.add(Kind::Show, &[x]);
        let show = kit.function(vec![ty], Type::Text, show);
        for program in [same, parse, show] {
            cases.extend(texts.iter().map(|text| (program, vec![text.to_string()])));
        }
    }

    // Maps: keys in order, each once; a DateTime value has ":" inside.
    let words = Type::map(Type::Text, Type::Int);
    let maps: [(Type, &[&str]); 6] = [
        (
            words.clone(),
            &[
                "{}",
                r#"{"": 0, "a": 1, "b, c": -2, "é": 3, "\u{1F600}": 4}"#,
                r#"{"b": 1, "a": 2}"#,
                r#"{"a": 1, "a": 2}"#,
                "{a: 1}",
                r#"{"a":1}"#,
                r#"{"a": 1,}"#,
                r#"{"a": 1"#,
            ],
        ),
        (
            Type::map(Type::Int, Type::DateTime),
            &["{-1: 2026-12-21T09:00:00+03:00, 7: 2026-12-21T09:00:00Z}"],
        ),
        (
            Type::map(Type::Decimal, Type::Money),
            &["{1.0: 2.50 USD, 1.5: 1 EUR}", "{1: 1 USD, 1.0: 2 USD}"],
        ),
        (
            Type::map(Type::Date, Type::list(Type::Text)),
            &[r#"{2026-12-21: ["a"], 2027-01-01: []}"#],
        ),
        (
            Type::map(Type::Duration, Type::option(Type::Bool)),
            &["{-1s: None, 90s: Some(true)}"],
        ),
        (
            Type::list(Type::map(Type::Int, Type::Text)),
            &[r#"[{}, {1: "}"}]"#],
        ),
    ];
    for (ty, texts) in maps {
        let same = kit.same(ty.clone());
        let text = kit.param(0, 0, Type::Text);
        let parse = kit.add(Kind::Parse(ty.clone()), &[text]);
        let parse = kit.function(vec![Type::Text], Type::option(ty.clone()), parse);
        let x = kit.param(0, 0, ty.clone());
        let show = kit.add(Kind::Show, &[x]);
        let show = kit.function(vec![ty], Type::Text, show);
        for program in [same, parse, show] {
            cases.extend(texts.iter().map(|text| (program, vec![text.to_string()])));
        }
    }
    // Put, Lookup, Keys and Equal on a map, a key and a value.
    let (map, key, value) = (
        kit.param(0, 0, words.clone()),
        kit.param(0, 1, Type::Text),
        kit.param(0, 2, Type::Int),
    );
    let params = vec![words.clone(), Type::Text, Type::Int];
    let put = kit.add(Kind::Put, &[map, key, value]);
    let found = kit.add(Kind::Lookup, &[put, key]);
    let missing = kit.add(Kind::Lookup, &[map, key]);
    let keys = kit.add(Kind::Keys, &[put]);
    let same_map = kit.add(Kind::Equal, &[put, map]);
    let empty = kit.add(Kind::Map(words.clone()), &[]);
    let fresh = kit.add(Kind::Put, &[empty, key, value]);
    for (body, result) in [
        (put, words.clone()),
        (found, Type::option(Type::Int)),
        (missing, Type::option(Type::Int)),
        (keys, Type::list(Type::Text)),
        (same_map, Type::Bool),
        (fresh, words),
    ] {
        let program = kit.function(params.clone(), result, body);
        for (m, k, v) in [
            ("{}", "a", "1"),
            (r#"{"a": 1, "c": 3}"#, "b", "2"),
            (r#"{"a": 1, "c": 3}"#, "c", "3"),
            (r#"{"a": 1, "c": 3}"#, "c", "-3"),
            (r#"{"z": 1}"#, "é", "0"),
        ] {
            cases.push((program, vec![m.into(), k.into(), v.into()]));
        }
    }

    // Sort keeps equal items in order; text is in UTF-8 byte order.
    let sorts: [(Type, &[&str]); 7] = [
        (
            Type::Int,
            &[
                "[]",
                "[3, -1, 2, -1]",
                "[9223372036854775807, -9223372036854775808, 0]",
            ],
        ),
        (
            Type::Text,
            &[
                r#"["b", "", "a", "B", "é", "z"]"#,
                "[\"\u{FF5E}\", \"\u{1F600}\", \"\u{E000}\"]",
            ],
        ),
        (Type::Decimal, &["[1.50, -2, 1.5, 0.001, 1]"]),
        (
            Type::Money,
            &["[2 USD, 1.5 USD, 2.0 USD]", "[2 USD, 1 EUR]", "[1 EUR]"],
        ),
        (
            Type::Date,
            &["[2026-12-21, 0001-01-01, 9999-12-31, 2026-12-21]"],
        ),
        (
            Type::DateTime,
            &[
                "[2026-12-21T12:00:00+03:00, 2026-12-21T09:00:00Z, 2026-12-21T08:00:00-01:00, 2026-12-21T08:59:59.999Z]",
            ],
        ),
        (Type::Duration, &["[90s, -1s, 0.001s, 90s, 0s]"]),
    ];
    for (ty, texts) in sorts {
        let list = Type::list(ty);
        let items = kit.param(0, 0, list.clone());
        let sorted = kit.add(Kind::Sort, &[items]);
        let sort = kit.function(vec![list.clone()], list, sorted);
        cases.extend(texts.iter().map(|text| (sort, vec![text.to_string()])));
    }

    // A moment plus and minus a duration, and durations at their limits.
    let (moment, duration) = (
        kit.param(0, 0, Type::DateTime),
        kit.param(0, 1, Type::Duration),
    );
    let later = kit.add(Kind::Add, &[moment, duration]);
    let less = kit.add(Kind::Less, &[later, moment]);
    let plus = kit.function(vec![Type::DateTime, Type::Duration], Type::DateTime, later);
    let earlier = kit.function(vec![Type::DateTime, Type::Duration], Type::Bool, less);
    let back = kit.add(Kind::Sub, &[moment, duration]);
    let minus = kit.function(vec![Type::DateTime, Type::Duration], Type::DateTime, back);
    for (at, by) in [
        ("2026-12-18T09:30:00+03:00", "90s"),
        ("2026-12-31T23:59:59.999Z", "0.001s"),
        ("9999-12-31T23:59:59Z", "1s"),
        ("0001-01-01T00:00:00Z", "-0.001s"),
        ("2026-12-18T09:30:00-05:30", "-86400s"),
    ] {
        cases.push((plus, vec![at.into(), by.into()]));
        cases.push((earlier, vec![at.into(), by.into()]));
        cases.push((minus, vec![at.into(), by.into()]));
    }
    let (a, b) = (
        kit.param(0, 0, Type::Duration),
        kit.param(0, 1, Type::Duration),
    );
    let sum = kit.add(Kind::Add, &[a, b]);
    let sum = kit.function(vec![Type::Duration; 2], Type::Duration, sum);
    cases.push((sum, vec!["9223372036854775.807s".into(), "0.001s".into()]));
    cases.push((sum, vec!["1.5s".into(), "-0.25s".into()]));
    let rest = kit.add(Kind::Sub, &[a, b]);
    let rest = kit.function(vec![Type::Duration; 2], Type::Duration, rest);
    cases.push((rest, vec!["-9223372036854775.808s".into(), "0.001s".into()]));
    cases.push((rest, vec!["1.5s".into(), "-0.25s".into()]));
    let (a, b) = (kit.param(0, 0, Type::Date), kit.param(0, 1, Type::Date));
    let before = kit.add(Kind::Less, &[a, b]);
    let before = kit.function(vec![Type::Date; 2], Type::Bool, before);
    cases.push((before, vec!["2026-12-18".into(), "2027-01-01".into()]));
    let between = kit.add(Kind::Sub, &[a, b]);
    let between = kit.function(vec![Type::Date; 2], Type::Int, between);
    for (a, b) in [
        ("2027-01-01", "2026-12-18"),
        ("2024-02-28", "2024-03-01"),
        ("9999-12-31", "0001-01-01"),
        ("0001-01-01", "9999-12-31"),
    ] {
        cases.push((between, vec![a.into(), b.into()]));
    }
    let (day, days) = (kit.param(0, 0, Type::Date), kit.param(0, 1, Type::Int));
    let (later, earlier) = (
        kit.add(Kind::Add, &[day, days]),
        kit.add(Kind::Sub, &[day, days]),
    );
    let later = kit.function(vec![Type::Date, Type::Int], Type::Date, later);
    let earlier = kit.function(vec![Type::Date, Type::Int], Type::Date, earlier);
    for (at, by) in [
        ("2026-12-18", "14"),
        ("2024-02-28", "1"),
        ("2027-01-01", "-365"),
        ("9999-12-31", "1"),
        ("0001-01-01", "1"),
        ("2026-12-18", "3652058"),
        ("2026-12-18", "9223372036854775807"),
        ("2026-12-18", "-9223372036854775808"),
    ] {
        cases.push((later, vec![at.into(), by.into()]));
        cases.push((earlier, vec![at.into(), by.into()]));
    }
    // Text functions count characters (code points), not bytes.
    let words = ["", "abc", "Привет, мир", "a😀b", "e\u{301}", "nana banana"];
    let (text, other) = (kit.param(0, 0, Type::Text), kit.param(0, 1, Type::Text));
    let length = kit.add(Kind::Length, &[text]);
    let length = kit.function(vec![Type::Text], Type::Int, length);
    let contains = kit.add(Kind::Contains, &[text, other]);
    let contains = kit.function(vec![Type::Text; 2], Type::Bool, contains);
    let (start, end) = (kit.param(0, 1, Type::Int), kit.param(0, 2, Type::Int));
    let slice = kit.add(Kind::Slice, &[text, start, end]);
    let slice = kit.function(vec![Type::Text, Type::Int, Type::Int], Type::Text, slice);
    for word in words {
        cases.push((length, vec![word.into()]));
        for part in ["", "a", "мир", "😀", "\u{301}", "nana"] {
            cases.push((contains, vec![word.into(), part.into()]));
        }
        for (start, end) in [
            ("0", "1"),
            ("1", "3"),
            ("-2", "2"),
            ("3", "1"),
            ("2", "100"),
            ("-9223372036854775808", "9223372036854775807"),
        ] {
            cases.push((slice, vec![word.into(), start.into(), end.into()]));
        }
    }

    // Split and Join: the parts, their number, and joined back.
    let (text, by) = (kit.param(0, 0, Type::Text), kit.param(0, 1, Type::Text));
    let parts = kit.add(Kind::Split, &[text, by]);
    let bar = kit.add(Kind::Text("|".into()), &[]);
    for (body, result) in [
        (parts, Type::list(Type::Text)),
        (kit.add(Kind::Size, &[parts]), Type::Int),
        (kit.add(Kind::Join, &[parts, by]), Type::Text),
        (kit.add(Kind::Join, &[parts, bar]), Type::Text),
    ] {
        let program = kit.function(vec![Type::Text; 2], result, body);
        for word in [
            "",
            "a,b,,c",
            "Привет, мир",
            "a😀b😀",
            "nana banana",
            "e\u{301}",
        ] {
            for by in ["", ",", ", ", "😀", "na", "\u{301}"] {
                cases.push((program, vec![word.into(), by.into()]));
            }
        }
    }

    // Conversions between Int, Decimal and Money.
    let n = kit.param(0, 0, Type::Int);
    let as_decimal = kit.add(Kind::ToDecimal, &[n]);
    let back = kit.add(Kind::ToInt, &[as_decimal]);
    for (body, result) in [(as_decimal, Type::Decimal), (back, Type::Int)] {
        let program = kit.function(vec![Type::Int], result, body);
        for arg in ["0", "-7", "9223372036854775807", "-9223372036854775808"] {
            cases.push((program, vec![arg.into()]));
        }
    }
    let number = kit.param(0, 0, Type::Decimal);
    let whole = kit.add(Kind::ToInt, &[number]);
    let whole = kit.function(vec![Type::Decimal], Type::Int, whole);
    for arg in NUMBERS.into_iter().chain([
        "9223372036854775807",
        "-9223372036854775808",
        "9223372036854775808",
    ]) {
        cases.push((whole, vec![arg.into()]));
    }
    let money = kit.param(0, 0, Type::Money);
    let amount = kit.add(Kind::Amount, &[money]);
    let amount = kit.function(vec![Type::Money], Type::Decimal, amount);
    let currency = kit.add(Kind::Currency, &[money]);
    let currency = kit.function(vec![Type::Money], Type::Text, currency);
    for arg in ["12.50 USD", "-0.001 JPY", "0 EUR"] {
        cases.push((amount, vec![arg.into()]));
        cases.push((currency, vec![arg.into()]));
    }

    // Parts of dates, the day of a moment, and dates moved by months.
    let day = kit.param(0, 0, Type::Date);
    for kind in [Kind::Year, Kind::Month, Kind::Day, Kind::Weekday] {
        let part = kit.add(kind, &[day]);
        let part = kit.function(vec![Type::Date], Type::Int, part);
        for at in [
            "2026-12-18",
            "1970-01-01",
            "0001-01-01",
            "9999-12-31",
            "2024-02-29",
            "1969-12-31",
        ] {
            cases.push((part, vec![at.into()]));
        }
    }
    let moment = kit.param(0, 0, Type::DateTime);
    let date_of = kit.add(Kind::DateOf, &[moment]);
    let date_of = kit.function(vec![Type::DateTime], Type::Date, date_of);
    for at in [
        "2026-12-18T23:30:00-05:00",
        "2026-12-19T04:30:00Z",
        "0001-01-01T00:00:00+00:01",
        "9999-12-31T23:59:59.999-23:59",
        "1969-12-31T23:59:59.999Z",
    ] {
        cases.push((date_of, vec![at.into()]));
    }
    let months = kit.param(0, 1, Type::Int);
    let moved = kit.add(Kind::AddMonths, &[day, months]);
    let moved = kit.function(vec![Type::Date, Type::Int], Type::Date, moved);
    for (at, by) in [
        ("2026-01-31", "1"),
        ("2024-01-31", "1"),
        ("2026-03-31", "-1"),
        ("2026-12-18", "-24"),
        ("2026-12-18", "1"),
        ("9999-12-31", "1"),
        ("0001-01-01", "-1"),
        ("0001-01-31", "119987"),
        ("2026-12-18", "9223372036854775807"),
        ("2026-12-18", "-9223372036854775808"),
    ] {
        cases.push((moved, vec![at.into(), by.into()]));
    }
    let (a, b) = (
        kit.param(0, 0, Type::DateTime),
        kit.param(0, 1, Type::DateTime),
    );
    let between = kit.add(Kind::Sub, &[a, b]);
    let between = kit.function(vec![Type::DateTime; 2], Type::Duration, between);
    for (a, b) in [
        ("2026-12-18T09:30:00+03:00", "2026-12-18T06:30:00Z"),
        ("2026-12-18T09:30:00.250-05:30", "2026-12-18T09:30:00Z"),
        ("9999-12-31T23:59:59.999-23:59", "0001-01-01T00:00:00+00:01"),
        ("0001-01-01T00:00:00+00:01", "9999-12-31T23:59:59.999-23:59"),
    ] {
        cases.push((between, vec![a.into(), b.into()]));
    }

    // Options, results, Match, If, Loop, Call and a closure.
    let x = kit.param(0, 0, Type::Int);
    let zero = ints[0];
    let positive = kit.add(Kind::Less, &[zero, x]);
    let some = kit.add(Kind::Some, &[x]);
    let none = kit.add(Kind::None(Type::Int), &[]);
    let pick = kit.add(Kind::If, &[positive, some, none]);
    let maybe = kit.function(vec![Type::Int], Type::option(Type::Int), pick);
    let ok = kit.add(Kind::Ok(Type::Text), &[x]);
    let error = kit.add(Kind::Err(Type::Int), &[texts[2]]);
    let result = kit.add(Kind::If, &[positive, ok, error]);
    let checked = kit.function(vec![Type::Int], Type::result(Type::Int, Type::Text), result);
    let double = kit.add(Kind::Add, &[x, x]);
    let double = kit.function(vec![Type::Int], Type::Int, double);
    let length = kit.add(Kind::Int(-1), &[]);
    let text = kit.param(0, 0, Type::Text);
    let minus = kit.function(vec![Type::Text], Type::Int, length);
    let _ = text;
    let maybe_call = kit.add(Kind::Call, &[maybe, x]);
    let matched = kit.add(Kind::Match, &[maybe_call, double, zero]);
    let checked_call = kit.add(Kind::Call, &[checked, x]);
    let matched_result = kit.add(Kind::Match, &[checked_call, double, minus]);
    for (body, result) in [
        (maybe_call, Type::option(Type::Int)),
        (checked_call, Type::result(Type::Int, Type::Text)),
        (matched, Type::Int),
        (matched_result, Type::Int),
    ] {
        let program = kit.function(vec![Type::Int], result, body);
        for arg in ["5", "-5", "4611686018427387904"] {
            cases.push((program, vec![arg.into()]));
        }
    }
    // Lists: made from inputs, read by place, made longer, compared.
    let (int, list) = (Type::Int, Type::list(Type::Int));
    let (a, b, at) = (
        kit.param(0, 0, int.clone()),
        kit.param(0, 1, int.clone()),
        kit.param(0, 2, int.clone()),
    );
    let three = kit.add(Kind::List(int.clone()), &[a, b, a]);
    let empty = kit.add(Kind::List(int.clone()), &[]);
    let longer = kit.add(Kind::Append, &[three, at]);
    let again = kit.add(Kind::List(int.clone()), &[a, b, at]);
    // Fold: a sum, value * 10 + item (the order shows), and the items
    // above the third argument (the body reads the outer function).
    let (value, item) = (kit.param(0, 0, int.clone()), kit.param(0, 1, int.clone()));
    let sum = kit.add(Kind::Add, &[value, item]);
    let sum = kit.function(vec![int.clone(); 2], int.clone(), sum);
    let ten = kit.add(Kind::Int(10), &[]);
    let shifted = kit.add(Kind::Mul, &[value, ten]);
    let digits = kit.add(Kind::Add, &[shifted, item]);
    let digits = kit.function(vec![int.clone(); 2], int.clone(), digits);
    let (kept, outer) = (kit.param(0, 0, list.clone()), kit.param(1, 2, int.clone()));
    let above = kit.add(Kind::Less, &[outer, item]);
    let added = kit.add(Kind::Append, &[kept, item]);
    let pick = kit.add(Kind::If, &[above, added, kept]);
    let filter = kit.function(vec![list.clone(), int.clone()], list.clone(), pick);
    let all = kit.add(Kind::Append, &[longer, b]);
    for (body, result) in [
        (kit.add(Kind::Fold, &[three, at, sum]), int.clone()),
        (kit.add(Kind::Fold, &[all, zero, digits]), int.clone()),
        (kit.add(Kind::Fold, &[all, empty, filter]), list.clone()),
        (kit.add(Kind::Fold, &[empty, at, digits]), int.clone()),
        (three, list.clone()),
        (kit.add(Kind::Get, &[three, at]), Type::option(int.clone())),
        (kit.add(Kind::Get, &[empty, at]), Type::option(int.clone())),
        (longer, list.clone()),
        (kit.add(Kind::Size, &[longer]), int.clone()),
        (kit.add(Kind::Equal, &[three, again]), Type::Bool),
        (
            kit.add(Kind::List(list.clone()), &[three, empty, longer]),
            Type::list(list.clone()),
        ),
    ] {
        let program = kit.function(vec![int.clone(); 3], result, body);
        for args in [
            ["1", "2", "0"],
            ["1", "2", "2"],
            ["1", "2", "3"],
            ["-7", "0", "-1"],
            ["5", "5", "5"],
            ["0", "0", "9223372036854775807"],
            ["0", "0", "-9223372036854775808"],
        ] {
            cases.push((program, args.map(String::from).to_vec()));
        }
    }
    let words = kit.add(Kind::List(Type::Text), &texts);
    let some = kit.add(Kind::Some, &[ints[1]]);
    let none = kit.add(Kind::None(int.clone()), &[]);
    let options = kit.add(Kind::List(Type::option(int.clone())), &[some, none, some]);
    let numbers = kit.add(Kind::List(Type::Decimal), &decimals[..4]);
    for list in [words, options, numbers] {
        closed(&mut cases, list);
        closed(&mut cases, kit.add(Kind::Size, &[list]));
        closed(&mut cases, kit.add(Kind::Get, &[list, ints[1]]));
        closed(&mut cases, kit.add(Kind::Equal, &[list, list]));
    }
    let other = kit.add(
        Kind::List(Type::Text),
        &[texts[0], texts[1], texts[3], texts[2]],
    );
    closed(&mut cases, kit.add(Kind::Equal, &[words, other]));
    let (joined, word) = (kit.param(0, 0, Type::Text), kit.param(0, 1, Type::Text));
    let join = kit.add(Kind::Add, &[joined, word]);
    let join = kit.function(vec![Type::Text; 2], Type::Text, join);
    closed(&mut cases, kit.add(Kind::Fold, &[other, texts[2], join]));
    // Tuples: made, read by place, nested, compared, and order lines
    // (quantity, price) summed by a fold.
    let (n, word) = (kit.param(0, 0, int.clone()), kit.param(0, 1, Type::Text));
    let maybe = kit.add(Kind::Some, &[n]);
    let triple = kit.add(Kind::Tuple, &[n, word, maybe]);
    let pair = kit.add(Kind::Tuple, &[n, word]);
    let fixed = kit.add(Kind::Tuple, &[n, texts[1]]);
    let twice = kit.add(Kind::List(int.clone()), &[n, n]);
    let nested = kit.add(Kind::Tuple, &[pair, twice]);
    let price = kit.add(Kind::Int(3), &[]);
    let line_a = kit.add(Kind::Tuple, &[n, price]);
    let line_b = kit.add(Kind::Tuple, &[two, n]);
    let line = Type::Tuple(vec![int.clone(), int.clone()]);
    let lines = kit.add(Kind::List(line.clone()), &[line_a, line_b]);
    let (total, item) = (kit.param(0, 0, int.clone()), kit.param(0, 1, line.clone()));
    let (quantity, price) = (
        kit.add(Kind::Field(0), &[item]),
        kit.add(Kind::Field(1), &[item]),
    );
    let cost = kit.add(Kind::Mul, &[quantity, price]);
    let next = kit.add(Kind::Add, &[total, cost]);
    let add_line = kit.function(vec![int.clone(), line], int.clone(), next);
    let pair_type = Type::Tuple(vec![int.clone(), Type::Text]);
    for (body, result) in [
        (
            triple,
            Type::Tuple(vec![int.clone(), Type::Text, Type::option(int.clone())]),
        ),
        (kit.add(Kind::Field(0), &[triple]), int.clone()),
        (kit.add(Kind::Field(1), &[triple]), Type::Text),
        (
            kit.add(Kind::Field(2), &[triple]),
            Type::option(int.clone()),
        ),
        (kit.add(Kind::Equal, &[pair, fixed]), Type::Bool),
        (nested, Type::Tuple(vec![pair_type, list.clone()])),
        (kit.add(Kind::Fold, &[lines, zero, add_line]), int.clone()),
    ] {
        let program = kit.function(vec![int.clone(), Type::Text], result, body);
        for (n, word) in [
            ("5", "abc"),
            ("-7", ""),
            ("9223372036854775807", "привет"),
            ("0", "a, b"),
        ] {
            cases.push((program, vec![n.into(), word.into()]));
        }
    }
    let unit = kit.add(Kind::Tuple, &[]);
    closed(&mut cases, unit);
    closed(&mut cases, kit.add(Kind::Equal, &[unit, unit]));

    // A loop makes the list 0, 1, ..., n - 1.
    let (value, step) = (kit.param(0, 0, list.clone()), kit.param(0, 1, int.clone()));
    let next = kit.add(Kind::Append, &[value, step]);
    let body = kit.function(vec![list.clone(), int.clone()], list.clone(), next);
    let n = kit.param(0, 0, int.clone());
    let counted = kit.add(Kind::Loop, &[n, empty, body]);
    let counted = kit.function(vec![int.clone()], list.clone(), counted);
    for arg in ["0", "1", "30"] {
        cases.push((counted, vec![arg.into()]));
    }

    // sum_to(n): a loop whose body reads a parameter of the outer function.
    let (value, step, outer) = (
        kit.param(0, 0, Type::Int),
        kit.param(0, 1, Type::Int),
        kit.param(1, 0, Type::Int),
    );
    let plus_outer = kit.add(Kind::Add, &[step, outer]);
    let next = kit.add(Kind::Add, &[value, plus_outer]);
    let body = kit.function(vec![Type::Int, Type::Int], Type::Int, next);
    let n = kit.param(0, 0, Type::Int);
    let looped = kit.add(Kind::Loop, &[n, zero, body]);
    let sum_to = kit.function(vec![Type::Int], Type::Int, looped);
    for arg in ["0", "-3", "100", "20000"] {
        cases.push((sum_to, vec![arg.into()]));
    }

    // Recursion through Self, until the calls go too deep (1000 calls).
    // sum(n) = if n < 1 then 0 else n + sum(n - 1)
    let int_to_int = Type::function([Type::Int], Type::Int);
    let me = |kit: &mut Kit, depth| {
        let ty = int_to_int.clone();
        kit.add(Kind::Recur { depth, ty }, &[])
    };
    let (zero, one) = (kit.add(Kind::Int(0), &[]), kit.add(Kind::Int(1), &[]));
    let (two, n) = (kit.add(Kind::Int(2), &[]), kit.param(0, 0, Type::Int));
    let (less, before) = (
        kit.add(Kind::Less, &[n, one]),
        kit.add(Kind::Sub, &[n, one]),
    );
    let again = [me(kit, 0), before];
    let again = kit.add(Kind::Call, &again);
    let plus = kit.add(Kind::Add, &[n, again]);
    let body = kit.add(Kind::If, &[less, zero, plus]);
    let sum = kit.function(vec![Type::Int], Type::Int, body);
    for arg in ["0", "10", "999", "1000"] {
        cases.push((sum, vec![arg.into()]));
    }
    // Self one function out: double(n) = inner(n), where
    // inner(x) = if x < 1 then 0 else 2 + double(x - 1).
    let again = [me(kit, 1), before];
    let again = kit.add(Kind::Call, &again);
    let plus = kit.add(Kind::Add, &[two, again]);
    let body = kit.add(Kind::If, &[less, zero, plus]);
    let inner = kit.function(vec![Type::Int], Type::Int, body);
    let call = kit.add(Kind::Call, &[inner, n]);
    let double = kit.function(vec![Type::Int], Type::Int, call);
    for arg in ["0", "21"] {
        cases.push((double, vec![arg.into()]));
    }

    // Variants: a case of Int, of Text or of Option<Money>, by place.
    let money = Type::option(Type::Money);
    let ty = Type::Enum([Type::Int, Type::Text, money.clone()].into());
    let case = |kit: &mut Kit, index, value| {
        let ty = ty.clone();
        kit.add(Kind::Case { index, ty }, &[value])
    };
    let none = kit.add(Kind::None(Type::Money), &[]);
    let values = [
        case(kit, 0, ints[2]),
        case(kit, 1, texts[0]),
        case(kit, 1, texts[3]),
        case(kit, 2, none),
    ];
    for value in values {
        closed(&mut cases, value);
        closed(&mut cases, kit.add(Kind::Show, &[value]));
        closed(&mut cases, kit.add(Kind::Equal, &[value, values[0]]));
    }
    // Switch runs only the function of the case: the Int one overflows.
    let x = kit.param(0, 0, Type::Int);
    let overflow = kit.add(Kind::Add, &[x, ints[3]]);
    let int = kit.function(vec![Type::Int], Type::Int, overflow);
    let word = kit.param(0, 0, Type::Text);
    let length = kit.add(Kind::Length, &[word]);
    let text = kit.function(vec![Type::Text], Type::Int, length);
    let maybe = kit.param(0, 0, money.clone());
    let shown = kit.add(Kind::Show, &[maybe]);
    let shown = kit.add(Kind::Length, &[shown]);
    let other = kit.function(vec![money], Type::Int, shown);
    for value in values {
        closed(
            &mut cases,
            kit.add(Kind::Switch, &[value, int, text, other]),
        );
    }
    let same = kit.same(ty.clone());
    for arg in [
        "0(5)",
        r#"1("a, \"b\"")"#,
        "2(Some(1.50 USD))",
        "2(None)",
        "3(5)",
        "1(a)",
        "0(x)",
        "01(5)",
        "0 (5)",
        "0(5",
    ] {
        cases.push((same, vec![arg.into()]));
    }
    let many = kit.same(Type::list(ty));
    cases.push((many, vec![r#"[0(1), 1("]"), 2(None)]"#.into()]));

    // Generic functions: a call puts real types in place of A and B.
    let (a, b) = (Type::Var(0), Type::Var(1));
    let items = kit.param(0, 0, Type::list(a.clone()));
    let zero = kit.add(Kind::Get, &[items, ints[0]]);
    let first = kit.function(vec![Type::list(a.clone())], Type::option(a.clone()), zero);
    // has(items: List<A>, x: A): Equal on A inside a Fold.
    let (found, item) = (kit.param(0, 0, Type::Bool), kit.param(0, 1, a.clone()));
    let x = kit.param(1, 1, a.clone());
    let same = kit.add(Kind::Equal, &[item, x]);
    let step = kit.add(Kind::Or, &[found, same]);
    let step = kit.function(vec![Type::Bool, a.clone()], Type::Bool, step);
    let no = kit.add(Kind::Less, &[ints[1], ints[0]]);
    let all = kit.add(Kind::Fold, &[items, no, step]);
    let has = kit.function(vec![Type::list(a.clone()), a.clone()], Type::Bool, all);
    // apply(f: Fn(A) -> B, x: A) -> B, and show(x: A) -> Text.
    let f = Type::function([a.clone()], b.clone());
    let inputs = [kit.param(0, 0, f.clone()), kit.param(0, 1, a.clone())];
    let call = kit.add(Kind::Call, &inputs);
    let apply = kit.function(vec![f, a.clone()], b, call);
    let x = kit.param(0, 0, a.clone());
    let shown = kit.add(Kind::Show, &[x]);
    let show = kit.function(vec![a], Type::Text, shown);
    let lists = [
        kit.add(Kind::List(Type::Int), &[ints[2], ints[3]]),
        kit.add(Kind::List(Type::Text), &[texts[3], texts[1]]),
        kit.add(Kind::List(Type::Text), &[]),
    ];
    for list in lists {
        closed(&mut cases, kit.add(Kind::Call, &[first, list]));
        closed(&mut cases, kit.add(Kind::Call, &[show, list]));
    }
    for (list, x) in [
        (lists[0], ints[3]),
        (lists[0], ints[0]),
        (lists[1], texts[1]),
    ] {
        closed(&mut cases, kit.add(Kind::Call, &[has, list, x]));
    }
    for (function, x) in [(int, ints[2]), (int, ints[1]), (text, texts[2])] {
        closed(&mut cases, kit.add(Kind::Call, &[apply, function, x]));
    }
    cases
}

/// Run the kit in the interpreter and in a target. Gives the number of
/// cases, or the cases that differ.
/// Run the kit in a target, or in Rust when there is none.
pub fn check(target: Option<&Target>, folder: &Path) -> Result<usize> {
    let mut kit = Kit(Memory::default());
    let cases = cases(&mut kit);
    let store = &kit.0;
    let want: Vec<String> = cases
        .iter()
        .map(|(program, args)| {
            let value =
                arguments(store, *program, args).and_then(|args| execute(store, *program, args));
            let line =
                value.map_or_else(|error| format!("error: {error}"), |value| value.to_string());
            line.replace('\\', "\\\\").replace('\n', "\\n")
        })
        .collect();
    let get = |hash| store.node(hash);
    let got = match target {
        Some(target) => {
            let source = target.kit(&get, &cases, &|_| None)?;
            build::script(folder, target, "kit", &source, &[])?
        }
        None => build::run(folder, "kit", &generate_kit(&get, &cases)?, &[])?,
    };
    let got: Vec<_> = got.lines().collect();
    let mut wrong = vec![];
    for (at, (case, want)) in cases.iter().zip(&want).enumerate() {
        let got = got.get(at).copied().unwrap_or("(nothing)");
        if got != want {
            let kind = store.node(case.0)?.map_or("", |node| node.kind.name());
            wrong.push(format!(
                "{kind} {:?} {:?}: want {want}, got {got}",
                case.0, case.1
            ));
        }
    }
    match wrong.len() {
        0 if got.len() == cases.len() => Ok(cases.len()),
        0 => Err(format!(
            "the kit printed {} lines for {} cases",
            got.len(),
            cases.len()
        )
        .into()),
        count => {
            wrong.truncate(10);
            let first = wrong.join("\n");
            Err(format!("{count} of {} cases differ:\n{first}", cases.len()).into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new empty folder, removed at the end of the statement that
    /// made it, or when its binding is dropped.
    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn optimized_programs_give_the_same_lines() {
        let mut kit = Kit(Memory::default());
        let cases = cases(&mut kit);
        let line = |store: &Memory, program, args: &[String]| {
            let value =
                arguments(store, program, args).and_then(|args| execute(store, program, args));
            value.map_or_else(|error| format!("error: {error}"), |value| value.to_string())
        };
        let mut changed = 0;
        for (program, args) in &cases {
            let new = crate::optimize::optimize(&mut kit.0, *program).unwrap();
            assert_eq!(crate::optimize::optimize(&mut kit.0, new).unwrap(), new);
            let (want, got) = (line(&kit.0, *program, args), line(&kit.0, new, args));
            assert_eq!(want, got, "{program} {args:?}");
            changed += usize::from(new != *program);
        }
        assert!(changed > 100, "{changed}");
    }

    #[test]
    fn rust_passes_the_kit() {
        assert!(check(None, folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_python_target_passes_the_kit() {
        let target = Target::load(folder().path(), "python").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_csharp_target_passes_the_kit() {
        let target = Target::load(folder().path(), "csharp").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_go_target_passes_the_kit() {
        let target = Target::load(folder().path(), "go").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_typescript_target_passes_the_kit() {
        let target = Target::load(folder().path(), "typescript").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_c_target_passes_the_kit() {
        let target = Target::load(folder().path(), "c").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_zig_target_passes_the_kit() {
        let target = Target::load(folder().path(), "zig").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_cpp_target_passes_the_kit() {
        let target = Target::load(folder().path(), "cpp").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_haskell_target_passes_the_kit() {
        let target = Target::load(folder().path(), "haskell").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_java_target_passes_the_kit() {
        let target = Target::load(folder().path(), "java").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_scala_target_passes_the_kit() {
        let target = Target::load(folder().path(), "scala").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn the_unison_target_passes_the_kit() {
        let target = Target::load(folder().path(), "unison").unwrap();
        assert!(check(Some(&target), folder().path()).unwrap() > 1000);
    }

    #[test]
    fn a_target_with_a_bug_fails_the_kit_with_the_cases_that_differ() {
        let dir = folder();
        let targets = dir.path();
        crate::target::copy(targets, "python", &targets.join("bad")).unwrap();
        let file = targets.join("bad/target.txt");
        let text = std::fs::read_to_string(&file).unwrap();
        // The two branches of `If` change places.
        let text = text.replace(
            "{1}(e) if T[{i}].truth({0}(e)) else {2}(e)",
            "{2}(e) if T[{i}].truth({0}(e)) else {1}(e)",
        );
        std::fs::write(&file, text).unwrap();
        let target = Target::load(targets, "bad").unwrap();
        let error = check(Some(&target), folder().path())
            .unwrap_err()
            .to_string();
        assert!(
            error.starts_with("25 of 2453 cases differ:\nFn "),
            "{error}"
        );
    }
}
