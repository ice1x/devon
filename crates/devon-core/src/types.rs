//! The types of values.

use std::fmt;

/// The type of a value.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Type {
    /// A 64-bit signed integer.
    Int,
    Bool,
    Fn(Box<Signature>),
}

/// The contract of a function: parameter types and a result type.
/// It has no names, so renaming never changes it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Signature {
    pub params: Vec<Type>,
    pub result: Type,
}

impl Type {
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
            Self::Int => f.write_str("Int"),
            Self::Bool => f.write_str("Bool"),
            Self::Fn(signature) => signature.fmt(f),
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
