//! Canonical bytes of a node: one node has exactly one byte form.
//!
//! Layout: version, kind tag, input count (u32), inputs (32 bytes each),
//! then the data of the kind. All numbers are little-endian.
//!
//! A type is one tag byte: 0 `Int`, 1 `Bool`, 2 `Fn`, 3 `Text`, 4 `Decimal`,
//! 5 `Money`, 6 `Date`, 7 `DateTime`, 8 `Duration`, 9 `Option`, 10 `Result`.
//! After `Fn` comes its signature: parameter count (u32), parameter types,
//! result type. After `Option` comes one type, after `Result` two.
//!
//! Data: text is its length (u32) and UTF-8 bytes; a decimal is its units
//! (i128) and scale (u8); a date is days (i32); a moment is milliseconds
//! (i64) and offset minutes (i16); a duration is milliseconds (i64).

use crate::{
    Currency, Date, DateTime, Decimal, Duration, External, Hash, Kind, Node, Rounding, Route,
    Signature, Type,
};
use std::fmt;

/// The version of the byte format. It is part of every hash.
pub const VERSION: u8 = 1;

/// Why bytes are not a node.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Version(u8),
    Kind(u8),
    Type(u8),
    /// Too few or too many bytes.
    Length,
    /// The data is not in its one allowed form.
    Data,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Version(v) => write!(f, "unknown format version {v}"),
            Self::Kind(k) => write!(f, "unknown kind tag {k}"),
            Self::Type(t) => write!(f, "unknown type tag {t}"),
            Self::Length => write!(f, "wrong number of bytes"),
            Self::Data => write!(f, "data that is not allowed"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Node {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(14 + 32 * self.inputs.len());
        out.extend([VERSION, tag(&self.kind)]);
        out.extend((self.inputs.len() as u32).to_le_bytes());
        self.inputs.iter().for_each(|h| out.extend(h.0));
        match &self.kind {
            Kind::Int(n) => out.extend(n.to_le_bytes()),
            Kind::Bool(b) => out.push(u8::from(*b)),
            Kind::Param { depth, index, ty } => {
                out.extend(depth.to_le_bytes());
                out.extend(index.to_le_bytes());
                write_type(&mut out, ty);
            }
            Kind::Recur { depth, ty } => {
                out.extend(depth.to_le_bytes());
                write_type(&mut out, ty);
            }
            Kind::Case { index, ty } => {
                out.extend(index.to_le_bytes());
                write_type(&mut out, ty);
            }
            Kind::Signature(signature) => write_signature(&mut out, signature),
            Kind::Text(text) => write_text(&mut out, text),
            Kind::Binding { target, function } => {
                write_text(&mut out, target);
                write_text(&mut out, function);
            }
            Kind::Route(route) => {
                write_text(&mut out, &route.method);
                write_text(&mut out, &route.path);
                out.extend((route.query.len() as u32).to_le_bytes());
                route.query.iter().for_each(|key| write_text(&mut out, key));
                out.push(route.body.into());
            }
            Kind::External(external) => {
                let External {
                    package,
                    version,
                    symbol,
                    lock,
                } = &**external;
                [package, version, symbol]
                    .iter()
                    .for_each(|text| write_text(&mut out, text));
                out.extend(lock);
            }
            Kind::Decimal(decimal) => {
                out.extend(decimal.units().to_le_bytes());
                out.push(decimal.scale());
            }
            Kind::Date(date) => out.extend(date.days().to_le_bytes()),
            Kind::DateTime(moment) => {
                out.extend(moment.millis().to_le_bytes());
                out.extend(moment.offset().to_le_bytes());
            }
            Kind::Duration(duration) => out.extend(duration.0.to_le_bytes()),
            Kind::Money(currency) => out.extend(currency.code()),
            Kind::Field(index) => out.extend(index.to_le_bytes()),
            Kind::Round { places, mode } | Kind::Div { places, mode } => {
                out.extend([*places, *mode as u8])
            }
            Kind::None(ty)
            | Kind::Ok(ty)
            | Kind::Err(ty)
            | Kind::Parse(ty)
            | Kind::List(ty)
            | Kind::Map(ty) => write_type(&mut out, ty),
            _ => {}
        }
        out
    }

    pub fn from_bytes(mut bytes: &[u8]) -> Result<Self, DecodeError> {
        let b = &mut bytes;
        let [version, tag] = take(b)?;
        if version != VERSION {
            return Err(DecodeError::Version(version));
        }
        let inputs = (0..u32::from_le_bytes(take(b)?))
            .map(|_| take(b).map(Hash))
            .collect::<Result<_, _>>()?;
        let kind = match tag {
            0 => Kind::Int(i64::from_le_bytes(take(b)?)),
            1 => Kind::Add,
            2 => Kind::Mul,
            3 => Kind::Less,
            4 => Kind::If,
            5 => Kind::Loop,
            6 => Kind::Call,
            7 => Kind::Fn,
            8 => Kind::Param {
                depth: u32::from_le_bytes(take(b)?),
                index: u32::from_le_bytes(take(b)?),
                ty: read_type(b)?,
            },
            9 => Kind::Signature(read_signature(b)?),
            10 => Kind::Text(read_text(b)?),
            11 => {
                let (units, [scale]) = (i128::from_le_bytes(take(b)?), take(b)?);
                // Only the one form without zeros at the end is allowed.
                let decimal = Decimal::new(units, scale).filter(|d| d.scale() == scale);
                Kind::Decimal(decimal.ok_or(DecodeError::Data)?)
            }
            12 => Kind::Date(Date::new(i32::from_le_bytes(take(b)?)).ok_or(DecodeError::Data)?),
            13 => {
                let (millis, offset) = (i64::from_le_bytes(take(b)?), i16::from_le_bytes(take(b)?));
                Kind::DateTime(DateTime::new(millis, offset).ok_or(DecodeError::Data)?)
            }
            14 => Kind::Duration(Duration(i64::from_le_bytes(take(b)?))),
            15 => Kind::Money(Currency::new(take(b)?).ok_or(DecodeError::Data)?),
            16 | 27 => {
                let [places, mode] = take(b)?;
                let mode = Rounding::ALL
                    .get(usize::from(mode))
                    .ok_or(DecodeError::Data)?
                    .0;
                match tag {
                    16 => Kind::Round { places, mode },
                    _ => Kind::Div { places, mode },
                }
            }
            17 => Kind::Equal,
            18 => Kind::Some,
            19 => Kind::None(read_type(b)?),
            20 => Kind::Ok(read_type(b)?),
            21 => Kind::Err(read_type(b)?),
            22 => Kind::Match,
            23 => Kind::External(Box::new(External {
                package: read_text(b)?,
                version: read_text(b)?,
                symbol: read_text(b)?,
                lock: take(b)?,
            })),
            24 => Kind::Binding {
                target: read_text(b)?,
                function: read_text(b)?,
            },
            25 => Kind::Route(Box::new(Route {
                method: read_text(b)?,
                path: read_text(b)?,
                query: (0..u32::from_le_bytes(take(b)?))
                    .map(|_| read_text(b))
                    .collect::<Result<_, _>>()?,
                body: match take(b)? {
                    [0] => false,
                    [1] => true,
                    _ => return Err(DecodeError::Data),
                },
            })),
            26 => Kind::Sub,
            28 => Kind::Not,
            29 => Kind::And,
            30 => Kind::Or,
            31 => Kind::DateOf,
            32 => Kind::Year,
            33 => Kind::Month,
            34 => Kind::Day,
            35 => Kind::Weekday,
            36 => Kind::AddMonths,
            37 => Kind::Length,
            38 => Kind::Slice,
            39 => Kind::Contains,
            40 => Kind::Show,
            41 => Kind::Parse(read_type(b)?),
            42 => Kind::List(read_type(b)?),
            43 => Kind::Size,
            44 => Kind::Get,
            45 => Kind::Append,
            46 => Kind::Fold,
            47 => Kind::Split,
            48 => Kind::Join,
            49 => Kind::Tuple,
            50 => Kind::Field(u32::from_le_bytes(take(b)?)),
            51 => Kind::ToDecimal,
            52 => Kind::ToInt,
            53 => Kind::Amount,
            54 => Kind::Currency,
            55 => Kind::Sort,
            56 => Kind::Map(read_type(b)?),
            57 => Kind::Put,
            58 => Kind::Lookup,
            59 => Kind::Keys,
            60 => Kind::Recur {
                depth: u32::from_le_bytes(take(b)?),
                ty: read_type(b)?,
            },
            61 => Kind::Case {
                index: u32::from_le_bytes(take(b)?),
                ty: read_type(b)?,
            },
            62 => Kind::Switch,
            63 => Kind::Bool(match take(b)? {
                [0] => false,
                [1] => true,
                _ => return Err(DecodeError::Data),
            }),
            other => return Err(DecodeError::Kind(other)),
        };
        if b.is_empty() {
            Ok(Self { kind, inputs })
        } else {
            Err(DecodeError::Length)
        }
    }
}

fn tag(kind: &Kind) -> u8 {
    match kind {
        Kind::Int(_) => 0,
        Kind::Bool(_) => 63,
        Kind::Add => 1,
        Kind::Mul => 2,
        Kind::Less => 3,
        Kind::If => 4,
        Kind::Loop => 5,
        Kind::Call => 6,
        Kind::Fn => 7,
        Kind::Param { .. } => 8,
        Kind::Signature(_) => 9,
        Kind::Text(_) => 10,
        Kind::Decimal(_) => 11,
        Kind::Date(_) => 12,
        Kind::DateTime(_) => 13,
        Kind::Duration(_) => 14,
        Kind::Money(_) => 15,
        Kind::Round { .. } => 16,
        Kind::Equal => 17,
        Kind::Some => 18,
        Kind::None(_) => 19,
        Kind::Ok(_) => 20,
        Kind::Err(_) => 21,
        Kind::Match => 22,
        Kind::External(_) => 23,
        Kind::Binding { .. } => 24,
        Kind::Route(_) => 25,
        Kind::Sub => 26,
        Kind::Div { .. } => 27,
        Kind::Not => 28,
        Kind::And => 29,
        Kind::Or => 30,
        Kind::DateOf => 31,
        Kind::Year => 32,
        Kind::Month => 33,
        Kind::Day => 34,
        Kind::Weekday => 35,
        Kind::AddMonths => 36,
        Kind::Length => 37,
        Kind::Slice => 38,
        Kind::Contains => 39,
        Kind::Show => 40,
        Kind::Parse(_) => 41,
        Kind::List(_) => 42,
        Kind::Size => 43,
        Kind::Get => 44,
        Kind::Append => 45,
        Kind::Fold => 46,
        Kind::Split => 47,
        Kind::Join => 48,
        Kind::Tuple => 49,
        Kind::Field(_) => 50,
        Kind::ToDecimal => 51,
        Kind::ToInt => 52,
        Kind::Amount => 53,
        Kind::Currency => 54,
        Kind::Sort => 55,
        Kind::Map(_) => 56,
        Kind::Put => 57,
        Kind::Lookup => 58,
        Kind::Keys => 59,
        Kind::Recur { .. } => 60,
        Kind::Case { .. } => 61,
        Kind::Switch => 62,
    }
}

fn write_text(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text.as_bytes());
}

fn read_text(b: &mut &[u8]) -> Result<String, DecodeError> {
    let length = u32::from_le_bytes(take(b)?) as usize;
    let (text, rest) = b.split_at_checked(length).ok_or(DecodeError::Length)?;
    *b = rest;
    String::from_utf8(text.to_vec()).map_err(|_| DecodeError::Data)
}

fn write_signature(out: &mut Vec<u8>, signature: &Signature) {
    out.extend((signature.params.len() as u32).to_le_bytes());
    let types = signature.params.iter().chain([&signature.result]);
    types.for_each(|ty| write_type(out, ty));
}

fn write_type(out: &mut Vec<u8>, ty: &Type) {
    match ty {
        Type::Int => out.push(0),
        Type::Bool => out.push(1),
        Type::Fn(signature) => {
            out.push(2);
            write_signature(out, signature);
        }
        Type::Text => out.push(3),
        Type::Decimal => out.push(4),
        Type::Money => out.push(5),
        Type::Date => out.push(6),
        Type::DateTime => out.push(7),
        Type::Duration => out.push(8),
        Type::Option(value) => {
            out.push(9);
            write_type(out, value);
        }
        Type::Result(ok, error) => {
            out.push(10);
            write_type(out, ok);
            write_type(out, error);
        }
        Type::List(item) => {
            out.push(11);
            write_type(out, item);
        }
        Type::Tuple(items) => {
            out.push(12);
            out.extend((items.len() as u32).to_le_bytes());
            items.iter().for_each(|item| write_type(out, item));
        }
        Type::Map(key, value) => {
            out.push(13);
            write_type(out, key);
            write_type(out, value);
        }
        Type::Enum(cases) => {
            out.push(14);
            out.extend((cases.len() as u32).to_le_bytes());
            cases.iter().for_each(|case| write_type(out, case));
        }
        Type::Var(at) => out.extend([15, *at]),
    }
}

fn read_signature(b: &mut &[u8]) -> Result<Signature, DecodeError> {
    let params = (0..u32::from_le_bytes(take(b)?))
        .map(|_| read_type(b))
        .collect::<Result<_, _>>()?;
    let result = read_type(b)?;
    Ok(Signature { params, result })
}

fn read_type(b: &mut &[u8]) -> Result<Type, DecodeError> {
    Ok(match take(b)? {
        [0] => Type::Int,
        [1] => Type::Bool,
        [2] => Type::Fn(Box::new(read_signature(b)?)),
        [3] => Type::Text,
        [4] => Type::Decimal,
        [5] => Type::Money,
        [6] => Type::Date,
        [7] => Type::DateTime,
        [8] => Type::Duration,
        [9] => Type::option(read_type(b)?),
        [10] => Type::result(read_type(b)?, read_type(b)?),
        [11] => Type::list(read_type(b)?),
        [12] => Type::Tuple(
            (0..u32::from_le_bytes(take(b)?))
                .map(|_| read_type(b))
                .collect::<Result<_, _>>()?,
        ),
        [13] => Type::map(read_type(b)?, read_type(b)?),
        [14] => Type::Enum(
            (0..u32::from_le_bytes(take(b)?))
                .map(|_| read_type(b))
                .collect::<Result<Vec<_>, _>>()?
                .into(),
        ),
        [15] => Type::Var(take::<1>(b)?[0]),
        [other] => return Err(DecodeError::Type(other)),
    })
}

/// Cut the next `N` bytes off the front.
fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], DecodeError> {
    let (head, tail) = bytes.split_first_chunk().ok_or(DecodeError::Length)?;
    *bytes = tail;
    Ok(*head)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ty() -> impl Strategy<Value = Type> {
        use Type::*;
        let leaf = proptest::sample::select(vec![
            Int,
            Bool,
            Text,
            Decimal,
            Money,
            Date,
            DateTime,
            Duration,
            Var(0),
            Var(3),
        ]);
        leaf.prop_recursive(3, 12, 3, |inner| {
            prop_oneof![
                (
                    proptest::collection::vec(inner.clone(), 0..3),
                    inner.clone()
                )
                    .prop_map(|(params, result)| Type::function(params, result)),
                inner.clone().prop_map(Type::option),
                inner.clone().prop_map(Type::list),
                proptest::collection::vec(inner.clone(), 0..3).prop_map(Type::Tuple),
                proptest::collection::vec(inner.clone(), 0..3)
                    .prop_map(|cases| Type::Enum(cases.into())),
                (inner.clone(), inner.clone()).prop_map(|(ok, error)| Type::result(ok, error)),
                (inner.clone(), inner).prop_map(|(key, value)| Type::map(key, value)),
            ]
        })
    }

    fn signature() -> impl Strategy<Value = Signature> {
        (proptest::collection::vec(ty(), 0..3), ty())
            .prop_map(|(params, result)| Signature { params, result })
    }

    fn kind() -> impl Strategy<Value = Kind> {
        prop_oneof![
            any::<i64>().prop_map(Kind::Int),
            any::<bool>().prop_map(Kind::Bool),
            signature().prop_map(Kind::Signature),
            (any::<u32>(), ty()).prop_map(|(depth, ty)| Kind::Recur { depth, ty }),
            (any::<u32>(), ty()).prop_map(|(index, ty)| Kind::Case { index, ty }),
            (any::<(u32, u32)>(), ty()).prop_map(|((depth, index), ty)| Kind::Param {
                depth,
                index,
                ty
            }),
            proptest::sample::select(vec![
                Kind::Add,
                Kind::Sub,
                Kind::Mul,
                Kind::Less,
                Kind::Not,
                Kind::And,
                Kind::Or,
                Kind::DateOf,
                Kind::Year,
                Kind::Month,
                Kind::Day,
                Kind::Weekday,
                Kind::AddMonths,
                Kind::Length,
                Kind::Slice,
                Kind::Contains,
                Kind::Size,
                Kind::Get,
                Kind::Append,
                Kind::Fold,
                Kind::Split,
                Kind::Join,
                Kind::Tuple,
                Kind::ToDecimal,
                Kind::ToInt,
                Kind::Amount,
                Kind::Currency,
                Kind::Sort,
                Kind::Put,
                Kind::Lookup,
                Kind::Keys,
                Kind::Switch,
                Kind::Show,
                Kind::If,
                Kind::Loop,
                Kind::Call,
                Kind::Fn,
                Kind::Equal,
                Kind::Some,
                Kind::Match,
            ]),
            ".{0,12}".prop_map(Kind::Text),
            (any::<i128>(), 0..=38u8)
                .prop_map(|(units, scale)| Kind::Decimal(Decimal::new(units, scale).unwrap())),
            (-719_162..=2_932_896).prop_map(|days| Kind::Date(Date::new(days).unwrap())),
            (-62_000_000_000_000..253_000_000_000_000i64, -1439..1440i16).prop_map(
                |(millis, offset)| Kind::DateTime(DateTime::new(millis, offset).unwrap())
            ),
            any::<i64>().prop_map(|millis| Kind::Duration(Duration(millis))),
            "[A-Z]{3}".prop_map(|code| Kind::Money(code.parse().unwrap())),
            (any::<u8>(), 0..3usize).prop_map(|(places, mode)| Kind::Round {
                places,
                mode: Rounding::ALL[mode].0
            }),
            (any::<u8>(), 0..3usize).prop_map(|(places, mode)| Kind::Div {
                places,
                mode: Rounding::ALL[mode].0
            }),
            ty().prop_map(Kind::None),
            ty().prop_map(Kind::Map),
            ty().prop_map(Kind::Parse),
            ty().prop_map(Kind::List),
            any::<u32>().prop_map(Kind::Field),
            ty().prop_map(Kind::Ok),
            ty().prop_map(Kind::Err),
            (
                ".{0,6}",
                ".{0,8}",
                proptest::collection::vec(".{0,4}", 0..3),
                any::<bool>()
            )
                .prop_map(|(method, path, query, body)| {
                    Kind::Route(Box::new(Route {
                        method,
                        path,
                        query,
                        body,
                    }))
                }),
            (".{0,8}", ".{0,8}").prop_map(|(target, function)| Kind::Binding { target, function }),
            (".{0,8}", ".{0,8}", ".{0,8}", any::<[u8; 32]>()).prop_map(
                |(package, version, symbol, lock)| {
                    Kind::External(Box::new(External {
                        package,
                        version,
                        symbol,
                        lock,
                    }))
                }
            ),
        ]
    }

    fn node() -> impl Strategy<Value = Node> {
        let inputs = proptest::collection::vec(any::<[u8; 32]>().prop_map(Hash), 0..4);
        (kind(), inputs).prop_map(|(kind, inputs)| Node { kind, inputs })
    }

    proptest! {
        #[test]
        fn bytes_give_the_same_node_back(node in node()) {
            prop_assert_eq!(Node::from_bytes(&node.to_bytes()), Ok(node));
        }

        #[test]
        fn a_node_has_only_one_byte_form(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
            if let Ok(node) = Node::from_bytes(&bytes) {
                prop_assert_eq!(node.to_bytes(), bytes);
            }
        }
    }

    #[test]
    fn business_data_has_a_fixed_layout() {
        let bytes = |kind| Node::new(kind, []).to_bytes();
        let text = [1, 10, 0, 0, 0, 0, 3, 0, 0, 0, b'h', 0xc3, 0xa9];
        assert_eq!(bytes(Kind::Text("hé".into())), text);
        assert_eq!(bytes(Kind::Bool(true)), [1, 63, 0, 0, 0, 0, 1]);
        assert_eq!(bytes(Kind::Bool(false)), [1, 63, 0, 0, 0, 0, 0]);
        // 12.50 is 125 units with scale 1.
        let mut want = vec![1, 11, 0, 0, 0, 0, 125];
        want.extend([0; 15]);
        want.push(1);
        assert_eq!(bytes(Kind::Decimal("12.50".parse().unwrap())), want);
        assert_eq!(
            bytes(Kind::Date("1970-01-02".parse().unwrap())),
            [1, 12, 0, 0, 0, 0, 1, 0, 0, 0]
        );
        let moment = "1970-01-01T03:00:01+03:00".parse().unwrap();
        assert_eq!(
            bytes(Kind::DateTime(moment)),
            [1, 13, 0, 0, 0, 0, 0xe8, 3, 0, 0, 0, 0, 0, 0, 180, 0]
        );
        assert_eq!(
            bytes(Kind::Duration(Duration(-1))),
            [[1, 14, 0, 0, 0, 0].as_slice(), &[255; 8]].concat()
        );
        assert_eq!(
            bytes(Kind::Money("USD".parse().unwrap())),
            [1, 15, 0, 0, 0, 0, b'U', b'S', b'D']
        );
        let round = Kind::Round {
            places: 2,
            mode: Rounding::Down,
        };
        assert_eq!(bytes(round), [1, 16, 0, 0, 0, 0, 2, 2]);
        assert_eq!(
            bytes(Kind::None(Type::option(Type::Text))),
            [1, 19, 0, 0, 0, 0, 9, 3]
        );
        assert_eq!(
            bytes(Kind::Ok(Type::result(Type::Money, Type::Date))),
            [1, 20, 0, 0, 0, 0, 10, 5, 6]
        );
    }

    #[test]
    fn an_external_node_has_a_fixed_layout() {
        let external = External {
            package: "http".into(),
            version: "1.2".into(),
            symbol: "get".into(),
            lock: [7; 32],
        };
        let node = Node::new(Kind::External(Box::new(external)), [Hash([9; 32])]);
        let mut want = vec![1, 23, 1, 0, 0, 0];
        want.extend([9; 32]);
        want.extend([4, 0, 0, 0]);
        want.extend(b"http");
        want.extend([3, 0, 0, 0]);
        want.extend(b"1.2");
        want.extend([3, 0, 0, 0]);
        want.extend(b"get");
        want.extend([7; 32]);
        assert_eq!(node.to_bytes(), want);
        assert_eq!(Node::from_bytes(&want), Ok(node));
        assert_eq!(
            Node::from_bytes(&want[..want.len() - 1]),
            Err(DecodeError::Length)
        );
    }

    #[test]
    fn data_in_a_second_form_is_rejected() {
        let node = |tag: u8, data: &[u8]| Node::from_bytes(&[&[1, tag, 0, 0, 0, 0], data].concat());
        let decimal =
            |units: i128, scale: u8| node(11, &[&units.to_le_bytes()[..], &[scale]].concat());
        assert!(decimal(125, 1).is_ok());
        // 12.50 must be stored as 12.5.
        assert_eq!(decimal(1250, 2), Err(DecodeError::Data));
        assert_eq!(decimal(1, 39), Err(DecodeError::Data));
        assert_eq!(
            node(10, &[2, 0, 0, 0, 0xff, 0xfe]),
            Err(DecodeError::Data),
            "not UTF-8"
        );
        assert_eq!(node(10, &[9, 0, 0, 0, b'a']), Err(DecodeError::Length));
        assert_eq!(node(12, &i32::MAX.to_le_bytes()), Err(DecodeError::Data));
        assert_eq!(
            node(
                13,
                &[&0i64.to_le_bytes()[..], &1440i16.to_le_bytes()].concat()
            ),
            Err(DecodeError::Data)
        );
        assert_eq!(node(15, b"usd"), Err(DecodeError::Data));
        assert_eq!(node(16, &[2, 3]), Err(DecodeError::Data));
        assert_eq!(node(19, &[16]), Err(DecodeError::Type(16)));
        assert_eq!(node(27, &[2, 3]), Err(DecodeError::Data));
        assert_eq!(node(63, &[2]), Err(DecodeError::Data));
        assert_eq!(node(64, &[]), Err(DecodeError::Kind(64)));
        let route = Route {
            method: "GET".into(),
            path: "/a".into(),
            query: vec!["q".into()],
            body: true,
        };
        let mut bytes = Node::new(Kind::Route(Box::new(route)), []).to_bytes();
        let want = [
            1, 25, 0, 0, 0, 0, 3, 0, 0, 0, b'G', b'E', b'T', 2, 0, 0, 0, b'/', b'a', 1, 0, 0, 0, 1,
            0, 0, 0, b'q', 1,
        ];
        assert_eq!(bytes, want);
        *bytes.last_mut().unwrap() = 2;
        assert_eq!(Node::from_bytes(&bytes), Err(DecodeError::Data));
        let binding = Kind::Binding {
            target: "py".into(),
            function: "f".into(),
        };
        let bytes = Node::new(binding, []).to_bytes();
        assert_eq!(
            bytes,
            [1, 24, 0, 0, 0, 0, 2, 0, 0, 0, b'p', b'y', 1, 0, 0, 0, b'f']
        );
    }

    #[test]
    fn the_layout_is_fixed() {
        let int = Node::new(Kind::Int(5), []);
        assert_eq!(int.to_bytes(), [1, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0]);

        let add = Node::new(Kind::Add, [Hash([7; 32]), Hash([9; 32])]);
        let mut want = vec![1, 1, 2, 0, 0, 0];
        want.extend([7; 32]);
        want.extend([9; 32]);
        assert_eq!(add.to_bytes(), want);

        let ty = Type::Bool;
        let param = Node::new(
            Kind::Param {
                depth: 1,
                index: 2,
                ty,
            },
            [],
        );
        assert_eq!(
            param.to_bytes(),
            [1, 8, 0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 1]
        );

        // Fn(Int, Fn() -> Bool) -> Int
        let signature = Signature {
            params: vec![Type::Int, Type::function([], Type::Bool)],
            result: Type::Int,
        };
        let node = Node::new(Kind::Signature(signature), []);
        let want = [1, 9, 0, 0, 0, 0, 2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 1, 0];
        assert_eq!(node.to_bytes(), want);
    }

    #[test]
    fn bad_bytes_are_rejected() {
        let good = Node::new(Kind::Int(5), []).to_bytes();
        let with = |i: usize, v: u8| {
            let mut bytes = good.clone();
            bytes[i] = v;
            Node::from_bytes(&bytes)
        };
        assert_eq!(with(0, 2), Err(DecodeError::Version(2)));
        assert_eq!(with(1, 200), Err(DecodeError::Kind(200)));
        assert_eq!(with(2, 1), Err(DecodeError::Length));
        assert_eq!(Node::from_bytes(&good[..5]), Err(DecodeError::Length));
        assert_eq!(
            Node::from_bytes(&[good.clone(), vec![0]].concat()),
            Err(DecodeError::Length)
        );
        assert_eq!(Node::from_bytes(&[]), Err(DecodeError::Length));
        let bad_type = [1, 9, 0, 0, 0, 0, 0, 0, 0, 0, 16];
        assert_eq!(Node::from_bytes(&bad_type), Err(DecodeError::Type(16)));
    }
}
