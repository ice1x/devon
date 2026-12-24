//! The types of values.

use std::fmt;

/// The type of a value.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Type {
    /// A 64-bit signed integer.
    Int,
    Bool,
    Fn(Box<Signature>),
    /// UTF-8 text.
    Text,
    /// An exact decimal number.
    Decimal,
    /// A decimal amount with a currency.
    Money,
    Date,
    /// A moment with its offset from UTC.
    DateTime,
    Duration,
    /// A value that may be missing.
    Option(Box<Type>),
    /// A good value, or an error value.
    Result(Box<Type>, Box<Type>),
    /// Values of one type, in order.
    List(Box<Type>),
    /// Values of these types, read by place.
    Tuple(Vec<Type>),
    /// Values found by keys, with the keys in `Less` order.
    Map(Box<Type>, Box<Type>),
    /// One value of one of these types, a case, known by its place.
    /// A box, not a `Vec`, so `Type` stays small.
    Enum(Box<[Type]>),
    /// A type parameter of a function, by place: `A` is 0, `B` is 1.
    /// Inside the function it is only equal to itself; a call puts a
    /// real type in its place.
    Var(u8),
}

/// The real types that a call puts in place of type parameters.
pub type Found = std::collections::BTreeMap<u8, Type>;

/// The contract of a function: parameter types and a result type.
/// It has no names, so renaming never changes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Signature {
    pub params: Vec<Type>,
    pub result: Type,
}

impl Type {
    pub fn option(value: Type) -> Self {
        Self::Option(Box::new(value))
    }

    pub fn list(item: Type) -> Self {
        Self::List(Box::new(item))
    }

    pub fn result(ok: Type, error: Type) -> Self {
        Self::Result(Box::new(ok), Box::new(error))
    }

    pub fn map(key: Type, value: Type) -> Self {
        Self::Map(Box::new(key), Box::new(value))
    }

    pub fn function(params: impl Into<Vec<Type>>, result: Type) -> Self {
        Self::Fn(Box::new(Signature {
            params: params.into(),
            result,
        }))
    }

    /// The types right inside this one, in text order.
    pub fn inner(&self) -> Vec<&Type> {
        match self {
            Self::Fn(signature) => signature.params.iter().chain([&signature.result]).collect(),
            Self::Option(inner) | Self::List(inner) => vec![inner],
            Self::Result(a, b) | Self::Map(a, b) => vec![a, b],
            Self::Tuple(items) => items.iter().collect(),
            Self::Enum(cases) => cases.iter().collect(),
            _ => vec![],
        }
    }

    /// Does this type, or a type inside it, pass the test?
    pub fn any(&self, test: &impl Fn(&Type) -> bool) -> bool {
        test(self) || self.inner().into_iter().any(|inner| inner.any(test))
    }

    /// Find the types that make `self` equal to `real`, for each type
    /// parameter in `self`. The first one found for a parameter wins.
    pub fn bind(&self, real: &Type, found: &mut Found) {
        match (self, real) {
            (Self::Var(at), _) => drop(found.entry(*at).or_insert_with(|| real.clone())),
            (Self::Fn(a), Self::Fn(b)) if a.params.len() == b.params.len() => {
                let pairs = a.params.iter().zip(&b.params);
                pairs.for_each(|(a, b)| a.bind(b, found));
                a.result.bind(&b.result, found);
            }
            (Self::Option(a), Self::Option(b)) | (Self::List(a), Self::List(b)) => a.bind(b, found),
            (Self::Result(a, b), Self::Result(c, d)) | (Self::Map(a, b), Self::Map(c, d)) => {
                a.bind(c, found);
                b.bind(d, found);
            }
            (Self::Tuple(a), Self::Tuple(b)) if a.len() == b.len() => {
                a.iter().zip(b).for_each(|(a, b)| a.bind(b, found));
            }
            (Self::Enum(a), Self::Enum(b)) if a.len() == b.len() => {
                a.iter().zip(b).for_each(|(a, b)| a.bind(b, found));
            }
            _ => {}
        }
    }

    /// This type with the found types in place of its type parameters.
    pub fn put(&self, found: &Found) -> Type {
        let all = |items: &[Type]| items.iter().map(|item| item.put(found)).collect::<Vec<_>>();
        match self {
            Self::Var(at) => found.get(at).cloned().unwrap_or(Self::Var(*at)),
            Self::Fn(signature) => {
                Self::function(all(&signature.params), signature.result.put(found))
            }
            Self::Option(inner) => Self::option(inner.put(found)),
            Self::List(inner) => Self::list(inner.put(found)),
            Self::Result(ok, error) => Self::result(ok.put(found), error.put(found)),
            Self::Map(key, value) => Self::map(key.put(found), value.put(found)),
            Self::Tuple(items) => Self::Tuple(all(items)),
            Self::Enum(cases) => Self::Enum(all(cases).into()),
            simple => simple.clone(),
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Fn(signature) => signature.fmt(f),
            Self::Option(value) => write!(f, "Option<{value}>"),
            Self::List(item) => write!(f, "List<{item}>"),
            Self::Tuple(items) => {
                f.write_str("(")?;
                for (i, item) in items.iter().enumerate() {
                    write!(f, "{}{item}", if i == 0 { "" } else { ", " })?;
                }
                f.write_str(")")
            }
            Self::Result(ok, error) => write!(f, "Result<{ok}, {error}>"),
            Self::Map(key, value) => write!(f, "Map<{key}, {value}>"),
            Self::Enum(cases) => {
                f.write_str("Enum<")?;
                for (i, case) in cases.iter().enumerate() {
                    write!(f, "{}{case}", if i == 0 { "" } else { ", " })?;
                }
                f.write_str(">")
            }
            Self::Var(at) => write!(f, "{}", char::from(b'A'.saturating_add(*at))),
            // The other types are printed by their names.
            simple => fmt::Debug::fmt(simple, f),
        }
    }
}

/// Printed as `Fn(Int, Bool) -> Int`.
impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Fn(")?;
        for (i, param) in self.params.iter().enumerate() {
            write!(f, "{}{param}", if i == 0 { "" } else { ", " })?;
        }
        write!(f, ") -> {}", self.result)
    }
}

#[cfg(test)]
mod tests {
    use super::Type::{self, *};

    #[test]
    fn types_are_printed_in_a_short_form() {
        assert_eq!(Int.to_string(), "Int");
        assert_eq!(Bool.to_string(), "Bool");
        assert_eq!(Type::function([], Int).to_string(), "Fn() -> Int");
        assert_eq!(
            Type::function([Int, Bool], Int).to_string(),
            "Fn(Int, Bool) -> Int"
        );
        let body = Type::function([Int, Int], Int);
        assert_eq!(
            Type::function([body], Bool).to_string(),
            "Fn(Fn(Int, Int) -> Int) -> Bool"
        );
    }

    #[test]
    fn business_types_are_printed_by_name() {
        let simple = [Text, Decimal, Money, Date, DateTime, Duration];
        let names = ["Text", "Decimal", "Money", "Date", "DateTime", "Duration"];
        assert_eq!(simple.map(|ty| ty.to_string()), names);
        assert_eq!(Type::option(Money).to_string(), "Option<Money>");
        assert_eq!(Type::list(Type::list(Int)).to_string(), "List<List<Int>>");
        assert_eq!(
            Tuple(vec![Int, Type::list(Text)]).to_string(),
            "(Int, List<Text>)"
        );
        let result = Type::result(Type::option(Int), Text);
        assert_eq!(result.to_string(), "Result<Option<Int>, Text>");
        assert_eq!(
            Type::function([result], Date).to_string(),
            "Fn(Result<Option<Int>, Text>) -> Date"
        );
    }

    #[test]
    fn a_call_puts_real_types_in_place_of_type_parameters() {
        let pair = Tuple(vec![Var(0), Var(1)]);
        assert_eq!(
            Type::function([pair.clone()], Var(0)).to_string(),
            "Fn((A, B)) -> A"
        );
        let mut found = super::Found::new();
        pair.bind(&Tuple(vec![Int, Type::list(Text)]), &mut found);
        assert_eq!(
            found.values().cloned().collect::<Vec<_>>(),
            [Int, Type::list(Text)]
        );
        let swap = Tuple(vec![Var(1), Var(0)]);
        assert_eq!(swap.put(&found).to_string(), "(List<Text>, Int)");
        // The first type found wins; a parameter not found stays.
        Var(0).bind(&Bool, &mut found);
        assert_eq!(Type::option(Var(2)).put(&found), Type::option(Var(2)));
        assert_eq!(Var(0).put(&found), Int);
        assert!(Type::list(Type::function([], Int)).any(&|ty| matches!(ty, Fn(_))));
        assert!(!pair.any(&|ty| matches!(ty, Fn(_))));
    }

    #[test]
    fn types_are_equal_by_structure() {
        assert_eq!(Type::function([Int], Bool), Type::function([Int], Bool));
        assert_ne!(Type::function([Int], Bool), Type::function([Bool], Bool));
        assert_ne!(
            Type::function([Int], Bool),
            Type::function([Int, Int], Bool)
        );
        assert_ne!(Type::function([Int], Bool), Type::function([Int], Int));
    }
}
