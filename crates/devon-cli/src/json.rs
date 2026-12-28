//! Nodes as JSON, the text form of the command line.
//!
//! `{"kind": "Int", "value": 5}`
//! `{"kind": "Bool", "value": true}`
//! `{"kind": "Add", "inputs": ["<hash>", "<hash>"]}`
//! `{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}`
//! `{"kind": "Self", "depth": 0, "type": {"params": ["Int"], "result": "Int"}}`
//! `{"kind": "Signature", "params": ["Int"], "result": "Bool"}`
//!
//! `{"kind": "Decimal", "value": "12.50"}`: also `Text`, `Date`,
//! `DateTime` and `Duration`, always with the value as text.
//! `{"kind": "Money", "currency": "USD", "inputs": ["<decimal>"]}`
//! `{"kind": "Round", "places": 2, "mode": "half_even", "inputs": [...]}`,
//! also `Div`
//! `{"kind": "None", "type": "Int"}`, `{"kind": "Ok", "error": "Text", ...}`,
//! `{"kind": "Err", "ok": "Int", ...}`
//!
//! `{"kind": "External", "package": "requests", "version": "2.32.3",
//! "symbol": "get", "lock": "<64 hex>", "inputs": ["<signature>"]}`
//!
//! `{"kind": "Binding", "target": "interpreter", "function": "text.length",
//! "inputs": ["<external>"]}`
//!
//! `{"kind": "Route", "method": "GET", "path": "/orders/{}", "query": ["page"],
//! "body": false, "inputs": ["<handler>"]}`
//!
//! A type is a name like `"Int"`, or `{"params": [...], "result": ...}`
//! for a function, `{"option": ...}`, `{"list": ...}`, `{"tuple": [...]}`,
//! `{"enum": [...]}`, or `{"ok": ..., "error": ...}`.
//!
//! `{"kind": "Case", "index": 1, "type": {"enum": ["Int", "Text"]}, "inputs": [...]}`

use crate::syntax::var;
use devon_core::{External, Hash, Kind, Node, Route, Signature, Type};
use devon_store::Result;
use serde_json::{Value, json};

/// Read a node. `resolve` turns the text of an input into a hash.
pub fn to_node(json: &Value, resolve: impl Fn(&str) -> Result<Hash>) -> Result<Node> {
    let kind = match json["kind"].as_str().ok_or("a node needs a \"kind\"")? {
        "Int" => Kind::Int(
            json["value"]
                .as_i64()
                .ok_or("Int needs a whole number \"value\"")?,
        ),
        "Bool" => Kind::Bool(
            json["value"]
                .as_bool()
                .ok_or("Bool needs true or false as \"value\"")?,
        ),
        "Add" => Kind::Add,
        "Sub" => Kind::Sub,
        "Mul" => Kind::Mul,
        "Less" => Kind::Less,
        "If" => Kind::If,
        "Loop" => Kind::Loop,
        "Call" => Kind::Call,
        "Fn" => Kind::Fn,
        "Equal" => Kind::Equal,
        "Not" => Kind::Not,
        "And" => Kind::And,
        "Or" => Kind::Or,
        "DateOf" => Kind::DateOf,
        "Year" => Kind::Year,
        "Month" => Kind::Month,
        "Day" => Kind::Day,
        "Weekday" => Kind::Weekday,
        "AddMonths" => Kind::AddMonths,
        "Length" => Kind::Length,
        "Slice" => Kind::Slice,
        "Contains" => Kind::Contains,
        "Show" => Kind::Show,
        "Parse" => Kind::Parse(to_type(&json["type"])?),
        "List" => Kind::List(to_type(&json["type"])?),
        "Size" => Kind::Size,
        "Sort" => Kind::Sort,
        "Map" => Kind::Map(to_type(&json["type"])?),
        "Put" => Kind::Put,
        "Lookup" => Kind::Lookup,
        "Keys" => Kind::Keys,
        "Get" => Kind::Get,
        "Append" => Kind::Append,
        "Fold" => Kind::Fold,
        "Split" => Kind::Split,
        "Join" => Kind::Join,
        "Tuple" => Kind::Tuple,
        "ToDecimal" => Kind::ToDecimal,
        "ToInt" => Kind::ToInt,
        "Amount" => Kind::Amount,
        "Currency" => Kind::Currency,
        "Field" => Kind::Field(number(json, "index")?),
        "Case" => Kind::Case {
            index: number(json, "index")?,
            ty: to_type(&json["type"])?,
        },
        "Switch" => Kind::Switch,
        "Some" => Kind::Some,
        "Match" => Kind::Match,
        "Text" => Kind::Text(text(json, "value")?.into()),
        "Decimal" => Kind::Decimal(text(json, "value")?.parse()?),
        "Date" => Kind::Date(text(json, "value")?.parse()?),
        "DateTime" => Kind::DateTime(text(json, "value")?.parse()?),
        "Duration" => Kind::Duration(text(json, "value")?.parse()?),
        "Money" => Kind::Money(text(json, "currency")?.parse()?),
        name @ ("Round" | "Div") => {
            let places = json["places"]
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(format!("{name} needs \"places\" from 0 to 255"))?;
            let mode = text(json, "mode")?.parse()?;
            match name {
                "Round" => Kind::Round { places, mode },
                _ => Kind::Div { places, mode },
            }
        }
        "External" => Kind::External(Box::new(External {
            package: text(json, "package")?.into(),
            version: text(json, "version")?.into(),
            symbol: text(json, "symbol")?.into(),
            lock: text(json, "lock")?
                .parse::<Hash>()
                .map_err(|_| "\"lock\" is the hash of the lock file: 64 hex characters")?
                .0,
        })),
        "Binding" => Kind::Binding {
            target: text(json, "target")?.into(),
            function: text(json, "function")?.into(),
        },
        "Route" => Kind::Route(Box::new(Route {
            method: text(json, "method")?.into(),
            path: text(json, "path")?.into(),
            query: match &json["query"] {
                Value::Null => vec![],
                keys => serde_json::from_value(keys.clone())
                    .map_err(|_| "\"query\" is a list of texts")?,
            },
            body: json["body"].as_bool().unwrap_or(false),
        })),
        "None" => Kind::None(to_type(&json["type"])?),
        "Ok" => Kind::Ok(to_type(&json["error"])?),
        "Err" => Kind::Err(to_type(&json["ok"])?),
        "Signature" => Kind::Signature(signature(json)?),
        "Param" => Kind::Param {
            depth: number(json, "depth")?,
            index: number(json, "index")?,
            ty: to_type(&json["type"])?,
        },
        "Self" => Kind::Recur {
            depth: number(json, "depth")?,
            ty: to_type(&json["type"])?,
        },
        other => return Err(format!("unknown kind \"{other}\"").into()),
    };
    let inputs = match &json["inputs"] {
        Value::Null => vec![],
        Value::Array(inputs) => {
            let input = |input: &Value| resolve(input.as_str().ok_or("an input is text")?);
            inputs.iter().map(input).collect::<Result<_>>()?
        }
        _ => return Err("\"inputs\" is a list".into()),
    };
    Ok(Node { kind, inputs })
}

/// The text under a key.
fn text<'a>(json: &'a Value, key: &str) -> Result<&'a str> {
    let kind = json["kind"].as_str().unwrap_or("the node");
    Ok(json[key]
        .as_str()
        .ok_or_else(|| format!("{kind} needs a text \"{key}\""))?)
}

fn number(json: &Value, key: &str) -> Result<u32> {
    let number = json[key].as_u64().and_then(|n| u32::try_from(n).ok());
    let kind = json["kind"].as_str().unwrap_or_default();
    Ok(number.ok_or_else(|| format!("{kind} needs a small whole number \"{key}\""))?)
}

fn signature(json: &Value) -> Result<Signature> {
    let params = json["params"]
        .as_array()
        .ok_or("a signature needs a \"params\" list")?;
    Ok(Signature {
        params: params.iter().map(to_type).collect::<Result<_>>()?,
        result: to_type(&json["result"])?,
    })
}

const SIMPLE: [Type; 8] = [
    Type::Int,
    Type::Bool,
    Type::Text,
    Type::Decimal,
    Type::Money,
    Type::Date,
    Type::DateTime,
    Type::Duration,
];

fn to_type(json: &Value) -> Result<Type> {
    let simple = |name: &str| SIMPLE.into_iter().find(|ty| ty.to_string() == name);
    match json {
        Value::Object(parts) if parts.contains_key("option") => {
            Ok(Type::option(to_type(&json["option"])?))
        }
        Value::Object(parts) if parts.contains_key("list") => {
            Ok(Type::list(to_type(&json["list"])?))
        }
        Value::Object(parts) if parts.contains_key("tuple") => {
            Ok(Type::Tuple(types(json, "tuple")?))
        }
        Value::Object(parts) if parts.contains_key("enum") => {
            Ok(Type::Enum(types(json, "enum")?.into()))
        }
        Value::Object(parts) if parts.contains_key("key") => {
            Ok(Type::map(to_type(&json["key"])?, to_type(&json["value"])?))
        }
        Value::Object(parts) if parts.contains_key("ok") => Ok(Type::result(
            to_type(&json["ok"])?,
            to_type(&json["error"])?,
        )),
        Value::Object(_) => Ok(Type::Fn(Box::new(signature(json)?))),
        Value::String(name) => Ok(simple(name)
            .or_else(|| var(name))
            .ok_or_else(|| format!("\"{name}\" is not a type"))?),
        other => Err(format!("{other} is not a type").into()),
    }
}

/// The list of types in field `key`.
fn types(json: &Value, key: &str) -> Result<Vec<Type>> {
    let list = json[key]
        .as_array()
        .ok_or(format!("\"{key}\" must be a list of types"))?;
    list.iter().map(to_type).collect()
}

/// Write a node with its hash. `show` turns a hash into text.
pub fn from_node(node: &Node, show: impl Fn(Hash) -> String) -> Value {
    let mut json = match &node.kind {
        Kind::Int(value) => json!({ "value": value }),
        Kind::Bool(value) => json!({ "value": value }),
        Kind::Param { depth, index, ty } => {
            json!({ "depth": depth, "index": index, "type": from_type(ty) })
        }
        Kind::Recur { depth, ty } => json!({ "depth": depth, "type": from_type(ty) }),
        Kind::Signature(signature) => from_signature(signature),
        Kind::Text(text) => json!({ "value": text }),
        Kind::Decimal(decimal) => json!({ "value": decimal.to_string() }),
        Kind::Date(date) => json!({ "value": date.to_string() }),
        Kind::DateTime(moment) => json!({ "value": moment.to_string() }),
        Kind::Duration(duration) => json!({ "value": duration.to_string() }),
        Kind::Money(currency) => json!({ "currency": currency.to_string() }),
        Kind::Round { places, mode } | Kind::Div { places, mode } => {
            json!({ "places": places, "mode": mode.to_string() })
        }
        Kind::External(external) => json!({
            "package": external.package,
            "version": external.version,
            "symbol": external.symbol,
            "lock": Hash(external.lock).to_string(),
        }),
        Kind::Binding { target, function } => json!({ "target": target, "function": function }),
        Kind::Route(route) => json!({
            "method": route.method,
            "path": route.path,
            "query": route.query,
            "body": route.body,
        }),
        Kind::None(ty) | Kind::Parse(ty) | Kind::List(ty) | Kind::Map(ty) => {
            json!({ "type": from_type(ty) })
        }
        Kind::Field(index) => json!({ "index": index }),
        Kind::Case { index, ty } => json!({ "index": index, "type": from_type(ty) }),
        Kind::Ok(error) => json!({ "error": from_type(error) }),
        Kind::Err(ok) => json!({ "ok": from_type(ok) }),
        _ => json!({}),
    };
    json["hash"] = show(node.hash()).into();
    json["kind"] = node.kind.name().into();
    if !node.inputs.is_empty() {
        json["inputs"] = node.inputs.iter().map(|input| show(*input)).collect();
    }
    json
}

fn from_signature(signature: &Signature) -> Value {
    let params: Vec<_> = signature.params.iter().map(from_type).collect();
    json!({ "params": params, "result": from_type(&signature.result) })
}

pub fn from_type(ty: &Type) -> Value {
    match ty {
        Type::Fn(signature) => from_signature(signature),
        Type::Option(value) => json!({ "option": from_type(value) }),
        Type::List(item) => json!({ "list": from_type(item) }),
        Type::Tuple(items) => json!({ "tuple": items.iter().map(from_type).collect::<Vec<_>>() }),
        Type::Enum(cases) => json!({ "enum": cases.iter().map(from_type).collect::<Vec<_>>() }),
        Type::Result(ok, error) => json!({ "ok": from_type(ok), "error": from_type(error) }),
        Type::Map(key, value) => json!({ "key": from_type(key), "value": from_type(value) }),
        simple => simple.to_string().into(),
    }
}
