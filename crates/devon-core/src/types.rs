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
}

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
