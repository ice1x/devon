//! Nodes as JSON, the text form of the command line.
//!
//! `{"kind": "Int", "value": 5}`
//! `{"kind": "Add", "inputs": ["<hash>", "<hash>"]}`
//! `{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}`
//! `{"kind": "Signature", "params": ["Int"], "result": "Bool"}`
//!
//! A function type is `{"params": [...], "result": ...}`.

use devon_core::{Hash, Kind, Node, Signature, Type};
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
        "Add" => Kind::Add,
        "Mul" => Kind::Mul,
        "Less" => Kind::Less,
        "If" => Kind::If,
        "Loop" => Kind::Loop,
        "Call" => Kind::Call,
        "Fn" => Kind::Fn,
        "Signature" => Kind::Signature(signature(json)?),
        "Param" => Kind::Param {
            depth: number(json, "depth")?,
            index: number(json, "index")?,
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

fn number(json: &Value, key: &str) -> Result<u32> {
    let number = json[key].as_u64().and_then(|n| u32::try_from(n).ok());
    Ok(number.ok_or_else(|| format!("Param needs a small whole number \"{key}\""))?)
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

fn to_type(json: &Value) -> Result<Type> {
    match json {
        Value::String(name) if name == "Int" => Ok(Type::Int),
        Value::String(name) if name == "Bool" => Ok(Type::Bool),
        Value::Object(_) => Ok(Type::Fn(Box::new(signature(json)?))),
        other => {
            Err(format!("{other} is not a type: use \"Int\", \"Bool\" or a function type").into())
        }
    }
}

/// Write a node with its hash. `show` turns a hash into text.
pub fn from_node(node: &Node, show: impl Fn(Hash) -> String) -> Value {
    let mut json = match &node.kind {
        Kind::Int(value) => json!({ "value": value }),
        Kind::Param { depth, index, ty } => {
            json!({ "depth": depth, "index": index, "type": from_type(ty) })
        }
        Kind::Signature(signature) => from_signature(signature),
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

fn from_type(ty: &Type) -> Value {
    match ty {
        Type::Fn(signature) => from_signature(signature),
        simple => simple.to_string().into(),
    }
}
