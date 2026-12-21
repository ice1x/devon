//! The binding runtime of the interpreter: real Rust functions that an
//! external node can be bound to, by name.

use crate::Value;
use devon_core::{Decimal, Signature, Type};
use std::rc::Rc;

/// A real function. It gets checked arguments and gives a value, or
/// the text of an error.
pub type HostFn = fn(&[Value]) -> Result<Value, String>;

/// The target name of the interpreter in a binding.
pub const TARGET: &str = "interpreter";

/// The host function with this name, with its signature.
pub fn host(function: &str) -> Option<(Signature, HostFn)> {
    use Type::{Int, Text};
    let (params, result, call): (Vec<Type>, Type, HostFn) = match function {
        "text.length" => (vec![Text], Int, |args| match args {
            [Value::Text(text)] => Ok(Value::Int(text.chars().count() as i64)),
            _ => Err(WRONG.into()),
        }),
        "text.upper" => (vec![Text], Text, |args| match args {
            [Value::Text(text)] => Ok(Value::Text(text.to_uppercase().into())),
            _ => Err(WRONG.into()),
        }),
        "int.parse" => (vec![Text], Type::result(Int, Text), |args| match args {
            [Value::Text(text)] => Ok(Value::Result(match text.parse() {
                Ok(number) => Ok(Rc::new(Value::Int(number))),
                Err(_) => Err(Rc::new(Value::Text(
                    format!("\"{text}\" is not a whole number").into(),
                ))),
            })),
            _ => Err(WRONG.into()),
        }),
        "decimal.from_int" => (vec![Int], Type::Decimal, |args| match args {
            [Value::Int(number)] => Ok(Value::Decimal(
                Decimal::new((*number).into(), 0).ok_or(WRONG)?,
            )),
            _ => Err(WRONG.into()),
        }),
        _ => return None,
    };
    Some((Signature { params, result }, call))
}

const WRONG: &str = "wrong arguments";

/// The names of all host functions.
pub const FUNCTIONS: [&str; 4] = ["text.length", "text.upper", "int.parse", "decimal.from_int"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_host_function_is_listed_and_rejects_wrong_arguments() {
        for name in FUNCTIONS {
            let (_, call) = host(name).unwrap();
            assert_eq!(call(&[]), Err(WRONG.to_string()), "{name}");
        }
        assert!(host("text.reverse").is_none());
    }

    #[test]
    fn host_functions_work() {
        let call = |name: &str, arg: Value| host(name).unwrap().1(&[arg]).unwrap().to_string();
        let text = |text: &str| Value::Text(text.into());
        assert_eq!(call("text.length", text("привет")), "6");
        assert_eq!(call("text.upper", text("straße")), "STRASSE");
        assert_eq!(call("int.parse", text("-42")), "Ok(-42)");
        assert_eq!(
            call("int.parse", text("4x")),
            r#"Err("\"4x\" is not a whole number")"#
        );
        assert_eq!(call("decimal.from_int", Value::Int(-7)), "-7");
        let (signature, _) = host("int.parse").unwrap();
        assert_eq!(signature.to_string(), "Fn(Text) -> Result<Int, Text>");
    }
}
