//! A short text form of functions, one function on a line:
//!
//! `fn max(a: Int, b: Int) -> Int = if a < b then b else a`
//!
//! `+ - * < == && || !` are `Add`, `Sub`, `Mul`, `Less`, `Equal`, `And`,
//! `Or` and `Not`. `a > b` is `b < a`, `a >= b` is `!(a < b)`, `a <= b` is
//! `!(b < a)` and `a != b` is `!(a == b)`. `name(args)` calls a named function or a parameter.
//! `fn(x: Int) -> Int = ...` is a function inside a body. A function
//! calls itself by its own name (a `Self` node). Every other node is
//! `Kind[data](inputs)`, like `Round[2, half_even](x)`.
//!
//! Names are labels outside the hash. The parameter names of a function
//! and of the functions inside it are kept with its name, in the order
//! of the text, so `print` gives back the text that `add` read. So are
//! field names: a tuple type may name its fields, `(total: Money, count:
//! Int)`, and `order.total` or `total(o).amount` reads a field.
//! `type Order = (price: Decimal, count: Int)` names such a tuple; the
//! name is a record, so the hash has only the structure. So is
//! `type State = Enum<open: Int, closed: Text>`: `closed(why)` makes a case.
//! `example price(10.555, 1.2) = 12.67 USD` saves an example that passes.

use crate::json as nodes;
use crate::records::{self, Example};
use devon_core::{Hash, Kind, Node, Problem, Type, TypeError};
use devon_eval::Value;
use devon_store::{Draft, GraphIndex, Name, NameStore, NodeStore, RecordStore, Result, save};
use serde_json::{Value as Json, json};
use std::collections::HashMap;

/// Infix operators: text, kind, how strongly they bind, then for a
/// comparison: is it under a `Not`, are its sides turned.
const INFIX: [(&str, &str, u8, bool, bool); 11] = [
    ("||", "Or", 1, false, false),
    ("&&", "And", 2, false, false),
    ("==", "Equal", 3, false, false),
    ("!=", "Equal", 3, true, false),
    // Before `<` and `>`, as they start with the same sign.
    ("<=", "Less", 3, true, true),
    (">=", "Less", 3, true, false),
    ("<", "Less", 3, false, false),
    (">", "Less", 3, false, true),
    ("+", "Add", 4, false, false),
    ("-", "Sub", 4, false, false),
    ("*", "Mul", 5, false, false),
];
/// How strongly `!` binds.
const NOT: u8 = 6;
/// How strongly a name, a literal or `Kind(...)` binds.
const ATOM: u8 = 7;

/// Read the functions of a text, save them and their names. Gives each
/// name and hash. A text with an error saves no names, types or examples.
pub fn add<S>(store: &mut S, text: &str) -> Result<Vec<(String, Hash)>>
where
    S: NodeStore + GraphIndex + RecordStore,
{
    let mut draft = Draft::new(store);
    let mut reader = Reader {
        text,
        at: 0,
        types: types(&draft)?,
        store: &mut draft,
        item: String::new(),
        scopes: vec![],
        names: vec![],
    };
    let mut added = vec![];
    while reader.more() {
        reader.item.clear();
        if reader.word("type").is_ok() {
            reader.type_name()?;
            continue;
        }
        if reader.word("example").is_ok() {
            reader.example()?;
            continue;
        }
        reader.word("fn")?;
        let name = reader
            .ident()
            .ok_or_else(|| reader.error("a function name"))?;
        reader.item = name.clone();
        let hash = reader.function(Some(name.clone()))?;
        let mut params = std::mem::take(&mut reader.names);
        if params
            .iter()
            .all(|param| !param.starts_with('(') || param == "()")
        {
            params.retain(|param| !param.starts_with('('));
        }
        reader.store.set(Name {
            name: name.clone(),
            hash,
            params,
        })?;
        added.push((name, hash));
    }
    draft.commit()?;
    Ok(added)
}

/// The kind of a type name record. Its fields: the type, then one entry
/// for each tuple in it, like the names kept with a function.
const TYPE: &str = "type";

/// A type name, its type and the entries of its tuples.
type TypeName = (String, Type, Vec<String>);

fn types<S: RecordStore>(store: &S) -> Result<Vec<TypeName>> {
    let records = store.current(TYPE)?.into_iter().map(|record| {
        let (text, entries) = record.fields.split_first().ok_or("an empty type record")?;
        let (ty, _) = read_type(text).ok_or("a bad type record")?;
        Ok((record.key, ty, entries.to_vec()))
    });
    records.collect()
}

/// The parameters of a function, its own name and type if it has a name,
/// and the field names of its result.
type Scope = (Vec<(String, Type, Fields)>, Option<(String, Type)>, Fields);

/// The index that asks `param` in `known` for the result of the
/// function itself, as `check::SELF` does.
const OWN: u32 = u32::MAX;

/// The field names of the tuples of a type. `inner` follows the types
/// inside it in text order; `names` is empty if a tuple has none.
#[derive(Clone, Default, PartialEq)]
struct Fields {
    names: Vec<String>,
    inner: Vec<Fields>,
}

static NO_FIELDS: Fields = Fields {
    names: vec![],
    inner: vec![],
};

/// Kept names in text order: parameter names, one entry for each
/// tuple, `(total, count)` or `()`, and one for each variant with case
/// names, `<open, closed>`.
type Names = std::iter::Peekable<std::vec::IntoIter<String>>;

/// An entry of field or case names, not a parameter name.
fn entry(name: &str) -> bool {
    name.starts_with(['(', '<'])
}

/// The variant type and place of a case name, if one type name has it.
fn case(types: &[TypeName], name: &str) -> Option<(Type, u32)> {
    let mut found = types.iter().filter_map(|(_, ty, entries)| {
        let Type::Enum(_) = ty else { return None };
        let cases = fields(ty, &mut entries.clone().into_iter().peekable()).names;
        Some((
            ty.clone(),
            cases.iter().position(|case| case == name)? as u32,
        ))
    });
    let one = found.next()?;
    found.next().is_none().then_some(one)
}

/// The field names of `ty`, from the tuple entries that come next.
fn fields(ty: &Type, names: &mut Names) -> Fields {
    let entry = match ty {
        Type::Tuple(_) => names.next_if(|entry| entry.starts_with('(')),
        Type::Enum(_) => names.next_if(|entry| entry.starts_with('<')),
        _ => None,
    };
    let inner: Vec<_> = ty.inner().into_iter().map(|ty| fields(ty, names)).collect();
    let names = entry.map_or(vec![], |entry| {
        let entry = &entry[1..entry.len() - 1];
        entry.split(", ").map(String::from).collect()
    });
    let names = if names.len() == inner.len() {
        names
    } else {
        vec![]
    };
    Fields { names, inner }
}

/// The field names of the value of a node, if the code tells them: a
/// parameter, a field, an `if`, or a call of a named function or of a
/// parameter or of the function itself. `param` gives the names of a
/// parameter by depth and index, or of the result for index `OWN`.
fn known<S: NodeStore + NameStore>(
    store: &S,
    hash: Hash,
    param: &dyn Fn(u32, u32) -> Option<Fields>,
) -> Result<Option<Fields>> {
    let Some(node) = store.node(hash)? else {
        return Ok(None);
    };
    let place = |fields: Option<Fields>, at: usize| fields.and_then(|f| f.inner.get(at).cloned());
    Ok(match (&node.kind, &node.inputs[..]) {
        (Kind::Param { depth, index, .. }, _) => param(*depth, *index),
        (Kind::Field(at), [input]) => place(known(store, *input, param)?, *at as usize),
        (Kind::If, [_, then, _]) => known(store, *then, param)?,
        (Kind::Call, [callee, args @ ..]) => match store.node(*callee)?.map(|node| node.kind) {
            Some(Kind::Param { .. }) => place(known(store, *callee, param)?, args.len()),
            Some(Kind::Fn) => result(store, *callee)?,
            Some(Kind::Recur { depth, .. }) => param(depth, OWN),
            _ => None,
        },
        _ => None,
    })
}

/// The field names of the result of a named function.
fn result<S: NodeStore + NameStore>(store: &S, hash: Hash) -> Result<Option<Fields>> {
    let name = store.names()?.into_iter().find(|name| name.hash == hash);
    let signature = match store
        .node(hash)?
        .and_then(|node| node.inputs.first().copied())
    {
        Some(signature) => store.node(signature)?.map(|node| node.kind),
        None => None,
    };
    let (Some(name), Some(Kind::Signature(signature))) = (name, signature) else {
        return Ok(None);
    };
    let mut names = name.params.into_iter().peekable();
    for ty in &signature.params {
        names.next_if(|name| !entry(name));
        fields(ty, &mut names);
    }
    Ok(Some(fields(&signature.result, &mut names)))
}

/// A type as text, with the names of its fields. A tuple with the type
/// and fields of a type name is the name.
fn show(ty: &Type, fields: &Fields, names: &[TypeName]) -> String {
    let same = |(_, other, entries): &&TypeName| {
        other == ty && self::fields(other, &mut entries.clone().into_iter().peekable()) == *fields
    };
    if let Some((name, ..)) = names.iter().find(same) {
        return name.clone();
    }
    let inner = |at: usize| fields.inner.get(at).unwrap_or(&NO_FIELDS);
    let list = |types: &[&Type]| {
        let items = types.iter().enumerate().map(|(at, ty)| {
            let text = show(ty, inner(at), names);
            match fields.names.get(at) {
                Some(name) => format!("{name}: {text}"),
                None => text,
            }
        });
        items.collect::<Vec<_>>().join(", ")
    };
    let types = ty.inner();
    match ty {
        Type::Tuple(_) => format!("({})", list(&types)),
        Type::Option(_) => format!("Option<{}>", list(&types)),
        Type::List(_) => format!("List<{}>", list(&types)),
        Type::Result(..) => format!("Result<{}>", list(&types)),
        Type::Map(..) => format!("Map<{}>", list(&types)),
        Type::Enum(_) => format!("Enum<{}>", list(&types)),
        Type::Fn(signature) => {
            let count = signature.params.len();
            let result = show(&signature.result, inner(count), names);
            format!("Fn({}) -> {result}", list(&types[..count]))
        }
        simple => simple.to_string(),
    }
}

struct Reader<'a, S> {
    text: &'a str,
    at: usize,
    store: &'a mut S,
    types: Vec<TypeName>,
    /// The name of the function being read, for errors.
    item: String,
    /// The functions around, the nearest last.
    scopes: Vec<Scope>,
    /// Every parameter name so far, in the order of the text.
    names: Vec<String>,
}

impl<'a, S: NodeStore + GraphIndex + RecordStore> Reader<'a, S> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn more(&mut self) -> bool {
        self.at = self.text.len() - self.rest().trim_start().len();
        self.at < self.text.len()
    }

    /// An error with the line of the place `at` and the function name.
    fn at(&self, at: usize, what: &str) -> devon_store::Error {
        let line = self.text[..at].matches('\n').count() + 1;
        let item = match &self.item[..] {
            "" => String::new(),
            name => format!(" in {name}"),
        };
        format!("line {line}: {what}{item}").into()
    }

    fn error(&self, want: &str) -> devon_store::Error {
        let near: String = self.rest().chars().take(20).collect();
        self.at(self.at, &format!("want {want} at \"{}\"", near.trim_end()))
    }

    /// An error of the check of a node, with its code: the text from
    /// `start` up to here.
    fn wrong(&self, start: usize, error: devon_store::Error) -> devon_store::Error {
        let Some(TypeError::Node { kind, problem, .. }) = error.downcast_ref() else {
            return error;
        };
        let what = match (*kind, problem) {
            ("Fn", Problem::Input { want, got, .. }) => {
                format!("the body must be {want}, but it is {got}")
            }
            _ => format!("{kind}: {problem}"),
        };
        let code = &self.text[start..self.at];
        let start = self.at - code.trim_start().len();
        self.at(start, &format!("{what}, at \"{}\"", code.trim()))
    }

    /// Take `token` if the text goes on with it.
    fn eat(&mut self, token: &str) -> bool {
        let found = self.more() && self.rest().starts_with(token);
        if found {
            self.at += token.len();
        }
        found
    }

    fn expect(&mut self, token: &str) -> Result<()> {
        match self.eat(token) {
            true => Ok(()),
            false => Err(self.error(&format!("\"{token}\""))),
        }
    }

    /// A word like `if`, not the start of a longer name.
    fn word(&mut self, word: &str) -> Result<()> {
        let at = self.at;
        match self.ident() {
            Some(found) if found == word => Ok(()),
            _ => {
                self.at = at;
                Err(self.error(&format!("\"{word}\"")))
            }
        }
    }

    fn ident(&mut self) -> Option<String> {
        self.more();
        let rest = self.rest();
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(rest.len());
        let starts = rest.starts_with(|c: char| c.is_alphabetic() || c == '_');
        let ident = rest[..end].to_string();
        self.at += end;
        starts.then_some(ident)
    }

    fn ty(&mut self, names: &mut Vec<String>) -> Result<Type> {
        self.more();
        let read = read_named(self.rest(), names, &self.types);
        let (ty, rest) = read.ok_or_else(|| self.error("a type"))?;
        self.at = self.text.len() - rest.len();
        Ok(ty)
    }

    /// Save the node of the text from `start` up to here.
    fn node(&mut self, start: usize, json: Json) -> Result<Hash> {
        let node: Node = nodes::to_node(&json, |text| Ok(text.parse()?)).map_err(|error| {
            self.at = start;
            self.error(&format!("a known name or kind ({error})"))
        })?;
        save(self.store, &node).map_err(|error| self.wrong(start, error))
    }

    fn kind(&mut self, start: usize, kind: &str, inputs: &[Hash]) -> Result<Hash> {
        let inputs: Vec<_> = inputs.iter().map(Hash::to_string).collect();
        self.node(start, json!({ "kind": kind, "inputs": inputs }))
    }

    /// `Order = (price: Decimal, count: Int)`, after `type`.
    fn type_name(&mut self) -> Result<()> {
        const GENERIC: [&str; 6] = ["Fn", "Option", "List", "Result", "Map", "Enum"];
        let name = self.ident().filter(|name| {
            read_type(name).is_none() && !GENERIC.contains(&name.as_str()) && !name.contains('.')
        });
        let name = name.ok_or_else(|| self.error("a new type name"))?;
        self.expect("=")?;
        let mut entries = vec![];
        let ty = self.ty(&mut entries)?;
        let named = match ty {
            Type::Tuple(_) => entries[0] != "()",
            Type::Enum(_) => entries.first().is_some_and(|entry| entry.starts_with('<')),
            _ => false,
        };
        if !named {
            return Err(self.error("a tuple with field names or a variant with case names"));
        }
        let fields = std::iter::once(ty.to_string()).chain(entries.clone());
        self.store.write(TYPE, &name, fields.collect())?;
        self.types.retain(|(other, ..)| *other != name);
        self.types.push((name, ty, entries));
        Ok(())
    }

    /// `price(10.555, 1.2) = 12.67 USD`, after `example`. The arguments
    /// are in the form of a tuple, so text is quoted. The example is
    /// saved only if it passes.
    fn example(&mut self) -> Result<()> {
        let name = self.ident().unwrap_or_default();
        self.item = name.clone();
        let Some(named) = self.store.name(&name)? else {
            return Err(self.error("a named function"));
        };
        let (_, types) = crate::params(&*self.store, named.hash)?;
        let line = self.rest().lines().next().unwrap_or_default();
        let tuple = Type::Tuple(types);
        let read = line.match_indices(" = ").find_map(|(at, _)| {
            let args = Value::parse(&tuple, &line[..at]).ok()?;
            Some((args, line[at + 3..].trim()))
        });
        let Some((Value::Tuple(args), gives)) = read else {
            return Err(self.error(&format!("arguments of type {tuple}, \" = \" and a result")));
        };
        self.at += line.len();
        let example = Example {
            function: named.hash,
            args: args.iter().map(Value::to_string).collect(),
            gives: gives.into(),
        };
        let got = crate::execute(&*self.store, named.hash, args.to_vec());
        match records::line(&example, got.map(|value| value.to_string())) {
            (true, _) => records::save_example(self.store, &example),
            (false, line) => Err(self.at(self.at, &format!("example {line}"))),
        }
    }

    /// `(a: Int, b: Int) -> Int = body`, after `fn` and the name.
    fn function(&mut self, own: Option<String>) -> Result<Hash> {
        self.expect("(")?;
        let mut params = vec![];
        while !self.eat(")") {
            if !params.is_empty() {
                self.expect(",")?;
            }
            let name = self.ident().ok_or_else(|| self.error("a parameter name"))?;
            self.expect(":")?;
            let mut entries = vec![];
            let ty = self.ty(&mut entries)?;
            let fields = fields(&ty, &mut entries.clone().into_iter().peekable());
            self.names.push(name.clone());
            self.names.extend(entries);
            params.push((name, ty, fields));
        }
        self.expect("->")?;
        let mut entries = vec![];
        let result = self.ty(&mut entries)?;
        let fields = fields(&result, &mut entries.clone().into_iter().peekable());
        self.names.extend(entries);
        self.expect("=")?;
        let types: Vec<_> = params
            .iter()
            .map(|(_, ty, _)| nodes::from_type(ty))
            .collect();
        let ty = Type::function(
            params
                .iter()
                .map(|(_, ty, _)| ty.clone())
                .collect::<Vec<_>>(),
            result.clone(),
        );
        self.scopes.push((params, own.map(|own| (own, ty)), fields));
        let start = self.at;
        let body = self.expr(0);
        self.scopes.pop();
        let body = body?;
        let signature =
            json!({ "kind": "Signature", "params": types, "result": nodes::from_type(&result) });
        let signature = self.node(start, signature)?;
        self.kind(start, "Fn", &[signature, body])
    }

    /// An expression whose operators bind at least as strongly as `level`.
    fn expr(&mut self, level: u8) -> Result<Hash> {
        let (start, names) = (self.at, self.names.len());
        let mut left = self.unary()?;
        'more: loop {
            for (text, kind, strength, not, turned) in INFIX {
                if strength >= level && self.eat(text) {
                    let middle = self.names.len();
                    let right = self.expr(strength + 1)?;
                    left = if turned {
                        // `print` meets the right side first.
                        self.names[names..].rotate_left(middle - names);
                        self.kind(start, kind, &[right, left])?
                    } else {
                        self.kind(start, kind, &[left, right])?
                    };
                    if not {
                        left = self.kind(start, "Not", &[left])?;
                    }
                    continue 'more;
                }
            }
            return match self.unknown_operator() {
                Some(error) => Err(error),
                None => Ok(left),
            };
        }
    }

    /// An error if the text goes on with an operator that is not in `INFIX`.
    fn unknown_operator(&mut self) -> Option<devon_store::Error> {
        self.more();
        let rest = self.rest();
        let end = rest.find(|c| !"/%^&|<>=!?~+-*:".contains(c));
        let operator = &rest[..end.unwrap_or(rest.len())];
        if operator.is_empty() || INFIX.iter().any(|(text, ..)| rest.starts_with(text)) {
            return None;
        }
        let hint = match operator {
            "/" => ", use Div[places, mode](a, b)",
            _ => "",
        };
        Some(self.error(&format!("an operator (\"{operator}\" is not one{hint})")))
    }

    fn unary(&mut self) -> Result<Hash> {
        let start = self.at;
        if self.eat("!") {
            let value = self.unary()?;
            return self.kind(start, "Not", &[value]);
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<Hash> {
        self.more();
        let rest = self.rest();
        let start = self.at;
        if self.eat("(") {
            let inner = self.expr(0)?;
            self.expect(")")?;
            return self.fields(inner, start);
        }
        if rest.starts_with('"') {
            return self.text_literal();
        }
        let digits = rest.strip_prefix('-').unwrap_or(rest);
        if digits.starts_with(|c: char| c.is_ascii_digit()) {
            let end = rest.len()
                - digits
                    .trim_start_matches(|c: char| c.is_ascii_digit())
                    .len();
            let number: i64 = rest[..end].parse().map_err(|_| self.error("an Int"))?;
            self.at += end;
            return self.node(start, json!({ "kind": "Int", "value": number }));
        }
        let name = self.ident().ok_or_else(|| self.error("a value"))?;
        // `order.total` is a parameter and then its fields.
        let first = name.split('.').next().unwrap_or_default();
        match name.as_str() {
            "if" => {
                let cond = self.expr(0)?;
                self.word("then")?;
                let then = self.expr(0)?;
                self.word("else")?;
                let other = self.expr(0)?;
                return self.kind(start, "If", &[cond, then, other]);
            }
            "fn" => return self.function(None),
            "true" | "false" => {
                let json = json!({ "kind": "Bool", "value": name == "true" });
                return self.node(start, json);
            }
            _ => {}
        }
        // A parameter, or the function itself, the nearest first.
        let local = self
            .scopes
            .iter()
            .rev()
            .enumerate()
            .find_map(|(depth, (params, own, _))| {
                if let Some(index) = params.iter().position(|(param, ..)| param == first) {
                    let ty = nodes::from_type(&params[index].1);
                    return Some(
                        json!({ "kind": "Param", "depth": depth, "index": index, "type": ty }),
                    );
                }
                let (_, ty) = own.as_ref().filter(|(own, _)| *own == name)?;
                Some(json!({ "kind": "Self", "depth": depth, "type": nodes::from_type(ty) }))
            });
        let callee = match local {
            Some(json) => {
                self.at = start + first.len();
                self.node(start, json)?
            }
            None => match self.store.name(&name)? {
                Some(named) => named.hash,
                None => match case(&self.types, &name) {
                    Some((ty, index)) => {
                        let inputs: Vec<_> = self.args()?.iter().map(Hash::to_string).collect();
                        let ty = nodes::from_type(&ty);
                        let json =
                            json!({ "kind": "Case", "index": index, "type": ty, "inputs": inputs });
                        return self.node(start, json);
                    }
                    None => {
                        let value = self.generic(&name, start)?;
                        return self.fields(value, start);
                    }
                },
            },
        };
        let mut value = callee;
        if self.rest().starts_with('(') {
            let mut inputs = vec![callee];
            inputs.extend(self.args()?);
            value = self.kind(start, "Call", &inputs)?;
        }
        self.fields(value, start)
    }

    /// `.total.count` after a value whose tuple names its fields. The
    /// value starts at `start`.
    fn fields(&mut self, mut hash: Hash, start: usize) -> Result<Hash> {
        while let Some(rest) = self.rest().strip_prefix('.') {
            let before = self.at;
            self.at = self.text.len() - rest.len();
            let path = self.ident().unwrap_or_default();
            let scopes = &self.scopes;
            let param = |depth: u32, index: u32| {
                let scope = scopes.len().checked_sub(depth as usize + 1)?;
                let (params, _, result) = &scopes[scope];
                match index {
                    OWN => Some(result.clone()),
                    _ => Some(params.get(index as usize)?.2.clone()),
                }
            };
            let mut fields = known(&*self.store, hash, &param)?.unwrap_or_default();
            for part in path.split('.') {
                let Some(at) = fields.names.iter().position(|field| field == part) else {
                    let value = self.text[start..before].trim().to_string();
                    self.at = start;
                    return Err(self.error(&format!("a field of {value}")));
                };
                let field = json!({ "kind": "Field", "index": at, "inputs": [hash.to_string()] });
                hash = self.node(start, field)?;
                fields = fields.inner.swap_remove(at);
            }
        }
        Ok(hash)
    }

    /// `(a, b)` right after a name.
    fn args(&mut self) -> Result<Vec<Hash>> {
        let mut args = vec![];
        if !self.rest().starts_with('(') {
            return Ok(args);
        }
        self.at += 1;
        while !self.eat(")") {
            if !args.is_empty() {
                self.expect(",")?;
            }
            args.push(self.expr(0)?);
        }
        Ok(args)
    }

    /// `Kind[data](inputs)`, both parts may be left out.
    fn generic(&mut self, kind: &str, start: usize) -> Result<Hash> {
        let mut json = json!({ "kind": kind });
        if self.rest().starts_with('[') {
            let end = self.rest().find(']').ok_or_else(|| self.error("\"]\""))?;
            let data = self.rest()[1..end].to_string();
            set_data(&mut json, kind, &data)
                .map_err(|error| self.error(&format!("data of {kind} ({error})")))?;
            self.at += end + 1;
        }
        let inputs: Vec<_> = self.args()?.iter().map(Hash::to_string).collect();
        json["inputs"] = inputs.into();
        self.node(start, json)
    }

    fn text_literal(&mut self) -> Result<Hash> {
        let mut text = String::new();
        let mut chars = self.rest().char_indices().skip(1);
        let end = loop {
            match chars
                .next()
                .ok_or_else(|| self.error("the end of the text"))?
            {
                (at, '"') => break at + 1,
                (_, '\\') => match chars.next() {
                    Some((_, 'n')) => text.push('\n'),
                    Some((_, c @ ('"' | '\\'))) => text.push(c),
                    _ => return Err(self.error("\\n, \\\" or \\\\")),
                },
                (_, c) => text.push(c),
            }
        };
        self.at += end;
        self.node(self.at, json!({ "kind": "Text", "value": text }))
    }
}

/// The data between `[` and `]` as the JSON fields of the kind.
fn set_data(json: &mut Json, kind: &str, data: &str) -> Result<()> {
    let ty = |text: &str| match read_type(text) {
        Some((ty, "")) => Ok(nodes::from_type(&ty)),
        _ => Err(format!("\"{text}\" is not a type")),
    };
    match kind {
        "Decimal" | "Date" | "DateTime" | "Duration" => json["value"] = data.into(),
        "Money" => json["currency"] = data.into(),
        "Field" => json["index"] = data.parse::<u32>()?.into(),
        "Parse" | "List" | "None" | "Map" => json["type"] = ty(data)?,
        "Ok" => json["error"] = ty(data)?,
        "Err" => json["ok"] = ty(data)?,
        "Self" | "Case" => {
            let (number, of) = data.split_once(", ").ok_or("want [number, type]")?;
            let key = if kind == "Self" { "depth" } else { "index" };
            json[key] = number.parse::<u32>()?.into();
            json["type"] = ty(of)?;
        }
        "Round" | "Div" => {
            let (places, mode) = data.split_once(", ").ok_or("want [places, mode]")?;
            json["places"] = places.parse::<u32>()?.into();
            json["mode"] = mode.into();
        }
        _ => return Err(format!("{kind} has no data").into()),
    }
    Ok(())
}

/// Types up to `close`, with ", " between them, and the rest after it.
/// Tuple items may have names before them, `total: Money`; then
/// `fields` gets them.
fn list<'t>(
    mut rest: &'t str,
    close: char,
    names: &mut Vec<String>,
    mut fields: Option<&mut Vec<String>>,
    types: &[TypeName],
) -> Option<(Vec<Type>, &'t str)> {
    let mut items = vec![];
    while !rest.starts_with(close) {
        if !items.is_empty() {
            rest = rest.strip_prefix(", ")?;
        }
        let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'));
        let named = end.and_then(|end| Some((&rest[..end], rest[end..].strip_prefix(": ")?)));
        if let (Some(fields), Some((name, after))) = (fields.as_deref_mut(), named) {
            fields.push(name.to_string());
            rest = after;
        }
        let (item, after) = read_named(rest, names, types)?;
        items.push(item);
        rest = after;
    }
    let all_or_none = fields.is_none_or(|fields| fields.is_empty() || fields.len() == items.len());
    all_or_none.then(|| (items, &rest[1..]))
}

/// A type parameter: one capital letter, `A` for the first.
pub fn var(name: &str) -> Option<Type> {
    match name.as_bytes() {
        [letter @ b'A'..=b'Z'] => Some(Type::Var(letter - b'A')),
        _ => None,
    }
}

/// A type at the start of the text, and the rest of the text. Its
/// tuples may not name their fields.
pub fn read_type(text: &str) -> Option<(Type, &str)> {
    let mut names = vec![];
    let read = read_named(text, &mut names, &[])?;
    names.iter().all(|entry| entry == "()").then_some(read)
}

/// The whole text as a type, with the type names of the store and
/// with field names, as a parameter type in the text syntax.
pub fn read_type_named<S: RecordStore>(store: &S, text: &str) -> Result<Option<Type>> {
    let read = read_named(text, &mut vec![], &types(store)?);
    Ok(read.and_then(|(ty, rest)| rest.is_empty().then_some(ty)))
}

/// A type whose tuples may name their fields. Each tuple adds one entry
/// to `names`, in text order: `(total, count)`, or `()` with no names.
/// A type name gives its type and the entries of its tuples.
fn read_named<'t>(
    text: &'t str,
    names: &mut Vec<String>,
    types: &[TypeName],
) -> Option<(Type, &'t str)> {
    if let Some(rest) = text.strip_prefix('(') {
        let at = names.len();
        names.push(String::new());
        let mut fields = vec![];
        let (items, rest) = list(rest, ')', names, Some(&mut fields), types)?;
        names[at] = format!("({})", fields.join(", "));
        return Some((Type::Tuple(items), rest));
    }
    let end = text
        .find(|c: char| !c.is_alphanumeric())
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let simple = [
        Type::Int,
        Type::Bool,
        Type::Text,
        Type::Decimal,
        Type::Money,
        Type::Date,
        Type::DateTime,
        Type::Duration,
    ];
    if let Some(ty) = simple.into_iter().find(|ty| ty.to_string() == name) {
        return Some((ty, rest));
    }
    if let Some(ty) = var(name) {
        return Some((ty, rest));
    }
    if let Some((_, ty, entries)) = types.iter().find(|(other, ..)| other == name) {
        names.extend(entries.iter().cloned());
        return Some((ty.clone(), rest));
    }
    if name == "Fn" {
        let (params, rest) = list(rest.strip_prefix('(')?, ')', names, None, types)?;
        let (result, rest) = read_named(rest.strip_prefix(" -> ")?, names, types)?;
        return Some((Type::function(params, result), rest));
    }
    if name == "Enum" {
        let at = names.len();
        names.push(String::new());
        let mut cases = vec![];
        let (items, rest) = list(rest.strip_prefix('<')?, '>', names, Some(&mut cases), types)?;
        match cases.is_empty() {
            true => _ = names.remove(at),
            false => names[at] = format!("<{}>", cases.join(", ")),
        }
        return Some((Type::Enum(items.into()), rest));
    }
    let (mut items, rest) = list(rest.strip_prefix('<')?, '>', names, None, types)?;
    let ty = match (name, items.len()) {
        ("Option", 1) => Type::option(items.remove(0)),
        ("List", 1) => Type::list(items.remove(0)),
        ("Result", 2) => Type::result(items.remove(0), items.remove(0)),
        ("Map", 2) => Type::map(items.remove(0), items.remove(0)),
        _ => return None,
    };
    Some((ty, rest))
}

/// Write a named function or a type name as text, the way `add` reads it.
pub fn print<S: NodeStore + RecordStore>(store: &S, name: &str) -> Result<String> {
    let mut types = types(store)?;
    let Some(root) = store.name(name)? else {
        let at = types.iter().position(|(other, ..)| other == name);
        let (_, ty, entries) = types.remove(at.ok_or_else(|| format!("no name \"{name}\""))?);
        let fields = fields(&ty, &mut entries.into_iter().peekable());
        return Ok(format!("type {name} = {}", show(&ty, &fields, &types)));
    };
    let mut named = HashMap::new();
    for other in store.names()? {
        let kind = store.node(other.hash)?.map(|node| node.kind);
        if other.hash != root.hash && matches!(kind, Some(Kind::Fn | Kind::External(_))) {
            named.entry(other.hash).or_insert(other.name);
        }
    }
    let mut writer = Writer {
        store,
        types,
        named,
        names: root.params.into_iter().peekable(),
        scopes: vec![],
        fresh: 0,
    };
    let mut text = format!(
        "fn {name}{}",
        writer.function(root.hash, Some(name.into()))?
    );
    for example in records::examples(store, root.hash)? {
        let args = records::arguments(store, root.hash, &example.args)?;
        let args = Value::Tuple(args.into());
        text += &format!("\nexample {name}{args} = {}", example.gives);
    }
    Ok(text)
}

/// Every type name and named function as text, in an order `add` reads:
/// the types, then each function after the functions it calls. A type
/// shows only the type names before it.
pub fn print_all<S: NodeStore + RecordStore>(store: &S) -> Result<String> {
    let types = types(store)?;
    let mut lines = vec![];
    for (at, (name, ty, entries)) in types.iter().enumerate() {
        let fields = fields(ty, &mut entries.clone().into_iter().peekable());
        lines.push(format!("type {name} = {}", show(ty, &fields, &types[..at])));
    }
    let mut named: HashMap<Hash, Vec<String>> = HashMap::new();
    for name in store.names()? {
        if let Some(Kind::Fn) = store.node(name.hash)?.map(|node| node.kind) {
            named.entry(name.hash).or_default().push(name.name);
        }
    }
    let mut roots: Vec<_> = named.keys().copied().collect();
    roots.sort();
    let (mut seen, mut order) = (std::collections::HashSet::new(), vec![]);
    for root in roots {
        after_calls(store, root, &mut seen, &mut order)?;
    }
    for hash in order {
        for name in named.get(&hash).into_iter().flatten() {
            lines.push(print(store, name)?);
        }
    }
    Ok(lines.join("\n"))
}

/// Put `hash` in `order` after every node under it.
fn after_calls<S: NodeStore>(
    store: &S,
    hash: Hash,
    seen: &mut std::collections::HashSet<Hash>,
    order: &mut Vec<Hash>,
) -> Result<()> {
    if !seen.insert(hash) {
        return Ok(());
    }
    let node = store
        .node(hash)?
        .ok_or_else(|| format!("node {hash} is not in the store"))?;
    for input in node.inputs.iter() {
        after_calls(store, *input, seen, order)?;
    }
    order.push(hash);
    Ok(())
}

/// The parameters of a function being printed, with the names of their
/// fields, its own name and the field names of its result.
type Shown = (Vec<(String, Fields)>, Option<String>, Fields);

struct Writer<'a, S> {
    store: &'a S,
    types: Vec<TypeName>,
    /// Named functions, printed by name.
    named: HashMap<Hash, String>,
    /// The names kept with the name, in the order of the text.
    names: Names,
    /// The parameters of the functions around, and their own names.
    scopes: Vec<Shown>,
    /// The number of the last made-up parameter name.
    fresh: usize,
}

impl<S: NodeStore + NameStore> Writer<'_, S> {
    fn node(&self, hash: Hash) -> Result<Node> {
        Ok(self
            .store
            .node(hash)?
            .ok_or_else(|| format!("node {hash} is not in the store"))?)
    }

    /// `(a: Int, b: Int) -> Int = body`
    fn function(&mut self, hash: Hash, own: Option<String>) -> Result<String> {
        let node = self.node(hash)?;
        let (Kind::Fn, [signature, body]) = (&node.kind, &node.inputs[..]) else {
            return Err(format!("{hash} is not a function").into());
        };
        let Kind::Signature(signature) = self.node(*signature)?.kind else {
            return Err("a function without a signature".into());
        };
        let mut names = vec![];
        let mut params = vec![];
        for ty in &signature.params {
            let name = self.names.next_if(|name| !entry(name));
            let name = name.unwrap_or_else(|| {
                self.fresh += 1;
                format!("p{}", self.fresh)
            });
            let fields = fields(ty, &mut self.names);
            params.push(format!("{name}: {}", show(ty, &fields, &self.types)));
            names.push((name, fields));
        }
        let fields = fields(&signature.result, &mut self.names);
        let result = show(&signature.result, &fields, &self.types);
        self.scopes.push((names, own, fields));
        let body = self.expr(*body, 0);
        self.scopes.pop();
        Ok(format!("({}) -> {result} = {}", params.join(", "), body?))
    }

    /// The own name of the function `depth` functions out, if it has one.
    fn own(&self, depth: u32) -> Option<String> {
        let scope = self.scopes.len().checked_sub(depth as usize + 1)?;
        self.scopes[scope].1.clone()
    }

    /// The name of a case, if `add` reads it back as this case.
    fn case(&self, index: u32, ty: &Type) -> Result<Option<String>> {
        let named = self.types.iter().find_map(|(_, other, entries)| {
            let cases = fields(other, &mut entries.clone().into_iter().peekable()).names;
            (other == ty).then(|| cases.get(index as usize).cloned())?
        });
        let Some(name) = named else { return Ok(None) };
        let local = self.scopes.iter().any(|(params, own, _)| {
            own.as_ref() == Some(&name) || params.iter().any(|(param, _)| *param == name)
        });
        let back = case(&self.types, &name) == Some((ty.clone(), index));
        Ok((back && !local && self.store.name(&name)?.is_none()).then_some(name))
    }

    fn list(&mut self, inputs: &[Hash]) -> Result<String> {
        let items: Result<Vec<_>> = inputs.iter().map(|input| self.expr(*input, 0)).collect();
        Ok(items?.join(", "))
    }

    /// `order(p).total` for fields of a value whose tuple names its fields.
    fn path(&mut self, hash: Hash) -> Result<Option<String>> {
        let (mut root, mut places) = (hash, vec![]);
        loop {
            let node = self.node(root)?;
            let (Kind::Field(place), [input]) = (&node.kind, &node.inputs[..]) else {
                break;
            };
            places.push(*place as usize);
            root = *input;
        }
        let scopes = &self.scopes;
        let param = |depth: u32, index: u32| {
            let scope = scopes.len().checked_sub(depth as usize + 1)?;
            let (params, _, result) = &scopes[scope];
            match index {
                OWN => Some(result.clone()),
                _ => Some(params.get(index as usize)?.1.clone()),
            }
        };
        let Some(mut fields) = known(self.store, root, &param)? else {
            return Ok(None);
        };
        let mut path = String::new();
        for place in places.into_iter().rev() {
            let Some(name) = fields.names.get(place) else {
                return Ok(None);
            };
            path = format!("{path}.{name}");
            fields = fields.inner.swap_remove(place);
        }
        Ok(Some(format!("{}{path}", self.expr(root, ATOM)?)))
    }

    /// The operator of a node and its two sides, as the text has them.
    fn infix(&self, node: &Node) -> Result<Option<(&'static str, u8, Hash, Hash)>> {
        let under = match (&node.kind, &node.inputs[..]) {
            (Kind::Not, [value]) => Some(self.node(*value)?),
            _ => None,
        };
        let not = under.is_some();
        let node = under.as_ref().unwrap_or(node);
        let [a, b] = node.inputs[..] else {
            return Ok(None);
        };
        let constant = |hash| {
            let node = self.node(hash)?;
            Ok::<_, devon_store::Error>(
                node.inputs.is_empty() && !matches!(node.kind, Kind::Param { .. }),
            )
        };
        // `a > 1`, not `1 < a`: the hash is the same.
        let turned = matches!(node.kind, Kind::Less) && constant(a)? && !constant(b)?;
        let found = INFIX
            .iter()
            .find(|infix| (infix.1, infix.3, infix.4) == (node.kind.name(), not, turned));
        Ok(found.map(|&(text, _, strength, ..)| match turned {
            true => (text, strength, b, a),
            false => (text, strength, a, b),
        }))
    }

    /// The text of a node, in brackets if it binds less than `level`.
    fn expr(&mut self, hash: Hash, level: u8) -> Result<String> {
        let node = self.node(hash)?;
        if let Kind::Field(_) = node.kind
            && let Some(path) = self.path(hash)?
        {
            return Ok(path);
        }
        let inputs = &node.inputs[..];
        if let Kind::Case { index, ty } = &node.kind
            && let Some(name) = self.case(*index, ty)?
        {
            return Ok(format!("{name}({})", self.list(inputs)?));
        }
        let infix = self.infix(&node)?;
        let (text, strength) = match (&node.kind, inputs) {
            _ if self.named.contains_key(&hash) => (self.named[&hash].clone(), ATOM),
            (Kind::Int(n), _) => (n.to_string(), ATOM),
            (Kind::Bool(b), _) => (b.to_string(), ATOM),
            (Kind::Text(text), _) => (quote(text), ATOM),
            (Kind::Param { depth, index, .. }, _) => {
                let scope = self.scopes.len().checked_sub(*depth as usize + 1);
                let name = scope.and_then(|scope| self.scopes[scope].0.get(*index as usize));
                let (name, _) = name.ok_or("a parameter outside every function")?;
                (name.clone(), ATOM)
            }
            (Kind::If, [cond, then, other]) => {
                let text = format!(
                    "if {} then {} else {}",
                    self.expr(*cond, 0)?,
                    self.expr(*then, 0)?,
                    self.expr(*other, 0)?
                );
                (text, 0)
            }
            (Kind::Recur { depth, .. }, _) if self.own(*depth).is_some() => {
                (self.own(*depth).unwrap(), ATOM)
            }
            (Kind::Fn, _) => (format!("fn{}", self.function(hash, None)?), 0),
            _ if let Some((text, strength, a, b)) = infix => {
                let left = self.expr(a, strength)?;
                let right = self.expr(b, strength + 1)?;
                (format!("{left} {text} {right}"), strength)
            }
            (Kind::Not, [value]) => (format!("!{}", self.expr(*value, NOT)?), NOT),
            (Kind::Call, [callee, args @ ..])
                if self.named.contains_key(callee)
                    || match self.node(*callee)?.kind {
                        Kind::Param { .. } => true,
                        Kind::Recur { depth, .. } => self.own(depth).is_some(),
                        _ => false,
                    } =>
            {
                let callee = self.expr(*callee, ATOM)?;
                (format!("{callee}({})", self.list(args)?), ATOM)
            }
            (kind, _) => {
                let data = data(kind).map_or(String::new(), |data| format!("[{data}]"));
                let args = match inputs {
                    [] => String::new(),
                    _ => format!("({})", self.list(inputs)?),
                };
                (format!("{}{data}{args}", kind.name()), ATOM)
            }
        };
        Ok(match strength < level {
            true => format!("({text})"),
            false => text,
        })
    }
}

/// The data of a kind, as `set_data` reads it.
fn data(kind: &Kind) -> Option<String> {
    Some(match kind {
        Kind::Decimal(value) => value.to_string(),
        Kind::Date(value) => value.to_string(),
        Kind::DateTime(value) => value.to_string(),
        Kind::Duration(value) => value.to_string(),
        Kind::Money(currency) => currency.to_string(),
        Kind::Field(index) => index.to_string(),
        Kind::Round { places, mode } | Kind::Div { places, mode } => format!("{places}, {mode}"),
        Kind::Parse(ty) | Kind::List(ty) | Kind::None(ty) | Kind::Map(ty) => ty.to_string(),
        Kind::Ok(ty) | Kind::Err(ty) => ty.to_string(),
        Kind::Recur { depth, ty } => format!("{depth}, {ty}"),
        Kind::Case { index, ty } => format!("{index}, {ty}"),
        _ => return None,
    })
}

fn quote(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!("\"{escaped}\"")
}

#[cfg(test)]
mod tests {
    use super::*;
    use devon_store::Memory;

    const FUNCTIONS: &str = r#"
fn max(a: Int, b: Int) -> Int = if a < b then b else a
fn sum_to(n: Int) -> Int = Loop(n, 0, fn(total: Int, i: Int) -> Int = total + i + n)
fn biggest(x: Int, y: Int, z: Int) -> Int = max(max(x, y), z)
fn price(amount: Decimal, rate: Decimal) -> Money = Round[2, half_even](Money[USD](amount) * rate)
fn words(text: Text) -> Int = Size(Split(text, "\"a, b\"\\\n"))
fn logic(a: Bool, b: Bool) -> Bool = !(a && b) || a == !b
fn math(a: Int, b: Int) -> Int = a - (b - 1) * (a + -5) - -9223372036854775808
fn moment(d: Duration) -> Option<Date> = Some(DateOf(DateTime[2026-12-21T09:00:00+03:00] + d + Duration[90s]))
fn tags(key: Text) -> List<Text> = Keys(Put(Map[Map<Text, Int>], key, 1))
fn apply(f: Fn(Int) -> Int, x: Int) -> Int = f(f(x))
fn twice(x: Int) -> Int = apply(fn(y: Int) -> Int = y * 2, x)
fn first(items: List<(Text, Int)>) -> Option<Int> = Match(Get(items, 0), fn(pair: (Text, Int)) -> Option<Int> = Some(Field[1](pair)), None[Int])
fn fact(n: Int) -> Int = if n < 1 then 1 else n * fact(n - 1)
fn count(n: Int) -> Int = Call(fn(k: Int) -> Int = if k < 1 then 0 else 1 + Call(Self[0, Fn(Int) -> Int], k - 1), n)
fn size(n: Int) -> Int = Switch(Case[0, Enum<Int, Text>](n), fn(x: Int) -> Int = x, fn(t: Text) -> Int = Length(t))
fn total(order: (total: Money, count: Int)) -> Money = order.total
fn city(user: (name: Text, home: (street: Text, city: Text))) -> Text = user.home.city
fn mixed(a: (Int, Int), b: (x: Int, y: Int)) -> Int = Field[0](a) + b.y
fn inner(p: (a: Int, b: Int)) -> Option<(n: Int, s: Text)> = Call(fn(q: (c: Int, d: Text)) -> Option<(n: Int, s: Text)> = Some(Tuple(q.c, q.d)), Tuple(p.b, "x"))
fn order(p: Decimal) -> (price: Decimal, count: Int) = Tuple(p, 1)
fn price_of(p: Decimal) -> Decimal = order(p).price + order(p).price
fn pick(c: Bool, a: (x: Int, y: Int), b: (x: Int, y: Int)) -> Int = (if c then a else b).y
fn via(f: Fn(Int) -> (n: Int, s: Text), k: Int) -> Text = f(k).s
fn walk(n: Int) -> (left: Int, done: Int) = if n < 1 then Tuple(0, 0) else Tuple(walk(n - 1).left + 1, walk(n - 1).done)
fn deep(n: Int) -> Int = Field[0](Call(fn(k: Int) -> (a: Int, b: Int) = if k < 1 then Tuple(1, 2) else Tuple(Call(Self[0, Fn(Int) -> (Int, Int)], k - 1).b, 0), n))
"#;

    fn added(store: &mut Memory) -> Vec<(String, Hash)> {
        add(store, FUNCTIONS).unwrap()
    }

    #[test]
    fn text_to_nodes_to_text_gives_the_same_text() {
        let mut store = Memory::default();
        let added = added(&mut store);
        let printed: Vec<_> = added
            .iter()
            .map(|(name, _)| print(&store, name).unwrap())
            .collect();
        assert_eq!(printed.join("\n"), FUNCTIONS.trim());
        // Reading the printed text again gives the same hashes.
        let mut again = Memory::default();
        assert_eq!(add(&mut again, &printed.join("\n")).unwrap(), added);
    }

    #[test]
    fn comparisons_are_made_from_less_equal_and_not() {
        let mut store = Memory::default();
        let mut hash = |body: &str| {
            let text = format!("fn f(a: Int, b: Int) -> Bool = {body}");
            let hash = add(&mut store, &text).unwrap()[0].1;
            (hash, print(&store, "f").unwrap()[31..].to_string())
        };
        // Text, the same nodes, and what `print` gives.
        for (text, nodes, printed) in [
            ("a > b", "Less(b, a)", "b < a"),
            ("a <= b", "Not(Less(b, a))", "b >= a"),
            ("a >= b", "Not(Less(a, b))", "a >= b"),
            ("a != b", "Not(Equal(a, b))", "a != b"),
            // A constant is on the right.
            ("a > 0", "Less(0, a)", "a > 0"),
            ("a <= 5", "Not(Less(5, a))", "a <= 5"),
            (
                "a + 1 >= b * 2 && !(a != b)",
                "And(Not(Less(Add(a, 1), Mul(b, 2))), Not(Not(Equal(a, b))))",
                "a + 1 >= b * 2 && !(a != b)",
            ),
            (
                "(a > 0) != (b > 0)",
                "Not(Equal(Less(0, a), Less(0, b)))",
                "a > 0 != (b > 0)",
            ),
        ] {
            let read = hash(text);
            assert_eq!(read, hash(nodes), "{text}");
            assert_eq!(read, (hash(printed).0, printed.to_string()), "{text}");
        }
    }

    #[test]
    fn true_and_false_are_constants() {
        let mut store = Memory::default();
        let text = "fn f(a: Bool) -> Bool = if a == true then false else true && a";
        let hash = add(&mut store, text).unwrap()[0].1;
        assert_eq!(print(&store, "f").unwrap(), text);
        let run = |a| crate::execute(&store, hash, vec![Value::Bool(a)]).unwrap();
        assert_eq!(run(true).to_string(), "false");
        assert_eq!(run(false).to_string(), "false");
    }

    #[test]
    fn a_turned_comparison_keeps_the_names_of_functions_inside() {
        let mut store = Memory::default();
        let text = "fn f(n: Int) -> Bool = Loop(n, 0, fn(x: Int, y: Int) -> Int = x + y) > Loop(n, 1, fn(p: Int, q: Int) -> Int = p * q)";
        let hash = add(&mut store, text).unwrap()[0].1;
        let printed = print(&store, "f").unwrap();
        assert_eq!(
            printed,
            "fn f(n: Int) -> Bool = Loop(n, 1, fn(p: Int, q: Int) -> Int = p * q) < Loop(n, 0, fn(x: Int, y: Int) -> Int = x + y)"
        );
        assert_eq!(add(&mut store, &printed).unwrap()[0].1, hash);
    }

    #[test]
    fn functions_from_text_run() {
        let mut store = Memory::default();
        let added: HashMap<_, _> = added(&mut store).into_iter().collect();
        let run = |name: &str, args| {
            let value = crate::execute(&store, added[name], args).unwrap();
            value.to_string()
        };
        use devon_eval::Value::Int;
        assert_eq!(run("biggest", vec![Int(3), Int(9), Int(4)]), "9");
        assert_eq!(run("sum_to", vec![Int(3)]), "12");
        assert_eq!(run("twice", vec![Int(5)]), "20");
        // A function calls itself by its own name.
        assert_eq!(run("fact", vec![Int(5)]), "120");
        assert_eq!(run("count", vec![Int(4)]), "4");
        assert_eq!(run("size", vec![Int(7)]), "7");
        // Fields of a call of the function itself.
        assert_eq!(run("walk", vec![Int(3)]), "(3, 0)");
        assert_eq!(run("deep", vec![Int(1)]), "2");
    }

    #[test]
    fn names_do_not_change_hashes() {
        let mut a = Memory::default();
        let mut b = Memory::default();
        let one = add(&mut a, "fn f(x: Int) -> Int = x + 1").unwrap();
        let two = add(&mut b, "fn g(y: Int) -> Int = y + 1").unwrap();
        assert_eq!(one[0].1, two[0].1);
        // Field names are labels too.
        let named = "fn h(o: (total: Money, count: Int)) -> Money = o.total";
        let plain = "fn h(o: (Money, Int)) -> Money = Field[0](o)";
        let (mut a, mut b) = (Memory::default(), Memory::default());
        assert_eq!(add(&mut a, named).unwrap(), add(&mut b, plain).unwrap());
        assert_eq!(print(&b, "h").unwrap(), plain);
    }

    #[test]
    fn type_names_are_records_outside_the_hash() {
        let typed = "type Order = (price: Decimal, count: Int)
fn cost(o: Order) -> Decimal = o.price
fn first(items: List<Order>) -> Option<Order> = Get(items, 0)";
        let plain = "fn cost(o: (Decimal, Int)) -> Decimal = Field[0](o)";
        let (mut a, mut b) = (Memory::default(), Memory::default());
        let added = add(&mut a, typed).unwrap();
        assert_eq!(added[..1], add(&mut b, plain).unwrap());
        let printed = ["Order", "cost", "first"].map(|name| print(&a, name).unwrap());
        assert_eq!(printed.join("\n"), typed);
        // A type with the same structure and other field names keeps them.
        add(
            &mut a,
            "fn other(o: (cost: Decimal, count: Int)) -> Int = o.count",
        )
        .unwrap();
        assert!(
            print(&a, "other")
                .unwrap()
                .contains("(cost: Decimal, count: Int)")
        );
        let mut error = |text| add(&mut a, text).unwrap_err().to_string();
        assert!(error("type Int = (a: Int, b: Int)").contains("want a new type name"));
        assert!(error("type Pair = (Int, Int)").contains("want a tuple with field names"));
        assert!(error("type Id = Int").contains("want a tuple with field names"));
    }

    #[test]
    fn case_names_are_labels_outside_the_hash() {
        let typed = "type Status = Enum<open: Int, closed: Text>
fn close(why: Text) -> Status = closed(why)
fn days(s: Status) -> Int = Switch(s, fn(n: Int) -> Int = n, fn(t: Text) -> Int = Length(t))
fn both(s: (a: Status, b: Int)) -> Int = days(s.a) + s.b";
        let plain = "fn close(why: Text) -> Enum<Int, Text> = Case[1, Enum<Int, Text>](why)";
        let (mut a, mut b) = (Memory::default(), Memory::default());
        let added = add(&mut a, typed).unwrap();
        assert_eq!(added[..1], add(&mut b, plain).unwrap());
        assert_eq!(print(&b, "close").unwrap(), plain);
        let printed = ["Status", "close", "days", "both"].map(|name| print(&a, name).unwrap());
        assert_eq!(printed.join("\n"), typed);
        let value = crate::execute(&a, added[0].1, vec![devon_eval::Value::Text("late".into())]);
        assert_eq!(value.unwrap().to_string(), "1(\"late\")");
        // A case name of two types is not known.
        add(&mut a, "type Other = Enum<open: Int, gone: Bool>").unwrap();
        let error = add(&mut a, "fn f(n: Int) -> Status = open(n)").unwrap_err();
        assert!(
            error.to_string().contains("a known name or kind"),
            "{error}"
        );
    }

    #[test]
    fn examples_in_text_are_saved_and_printed() {
        let text = r#"fn price(amount: Decimal, rate: Decimal) -> Money = Round[2, half_even](Money[USD](amount) * rate)
example price(10.555, 1.2) = 12.67 USD
example price(1, 0.5) = 0.5 USD
fn label(o: (name: Text, n: Int)) -> Text = o.name
example label(("a = b, c", 1)) = a = b, c"#;
        let mut store = Memory::default();
        let added = add(&mut store, text).unwrap();
        let examples = crate::records::examples(&store, added[0].1).unwrap();
        assert_eq!(examples[0].args, ["1", "0.5"]);
        let printed = ["price", "label"].map(|name| print(&store, name).unwrap());
        let sorted = text.replace(
            "example price(10.555, 1.2) = 12.67 USD\nexample price(1, 0.5) = 0.5 USD",
            "example price(1, 0.5) = 0.5 USD\nexample price(10.555, 1.2) = 12.67 USD",
        );
        assert_eq!(printed.join("\n"), sorted);
        let mut error = |text| add(&mut store, text).unwrap_err().to_string();
        let fails = error("fn f(x: Int) -> Int = x + 1\nexample f(1) = 3");
        assert!(
            fails.starts_with("line 2: example fail [\"1\"] -> 3, got 2"),
            "{fails}"
        );
        let bad = error("fn f(x: Int) -> Int = x + 1\nexample f(x) = 3");
        assert!(bad.starts_with("line 2: want arguments"), "{bad}");
        let none = error("example nope(1) = 3");
        assert!(none.starts_with("line 1: want a named function"), "{none}");
    }

    #[test]
    fn print_all_gives_text_that_add_reads_back() {
        let mut a = Memory::default();
        let typed = "type Item = (price: Decimal, count: Int)
type Cart = (items: List<Item>, owner: Text)
type State = Enum<open: Int, closed: Text>
fn close(why: Text) -> State = closed(why)
fn line(i: Item) -> Decimal = i.price * ToDecimal(i.count)
example line((2.5, 2)) = 5";
        add(&mut a, FUNCTIONS).unwrap();
        add(&mut a, typed).unwrap();
        let all = print_all(&a).unwrap();
        let mut b = Memory::default();
        add(&mut b, &all).unwrap();
        let names = |store: &Memory| {
            let mut names: Vec<_> = store
                .names()
                .unwrap()
                .into_iter()
                .map(|n| (n.name, n.hash))
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(&b), names(&a));
        assert_eq!(print_all(&b).unwrap(), all);
        assert!(
            all.starts_with(
                "type Cart = (items: List<(price: Decimal, count: Int)>, owner: Text)\ntype Item"
            ),
            "{all}"
        );
        assert!(all.contains("example line((2.5, 2)) = 5"), "{all}");
    }

    #[test]
    fn an_error_tells_the_line_the_code_and_the_function() {
        let mut store = Memory::default();
        let mut error = |text| add(&mut store, text).unwrap_err().to_string();
        assert_eq!(
            error("fn ok(a: Int) -> Int = a\nfn bad(a: Int, t: Text) -> Int =\n  a + (a * t)"),
            "line 3: Mul: input 1 must be Int, but it is Text, at \"a * t\" in bad"
        );
        assert_eq!(
            error("fn f(x: Int) -> Bool = x + 1"),
            "line 1: the body must be Bool, but it is Int, at \"x + 1\" in f"
        );
        assert_eq!(
            error("fn f(x: Int) -> Int = Length(x)"),
            "line 1: Length: input 0 must be Text, but it is Int, at \"Length(x)\" in f"
        );
        assert_eq!(
            error("fn half(a: Int) -> Int = a / 2"),
            "line 1: want an operator (\"/\" is not one, use Div[places, mode](a, b)) at \"/ 2\" in half"
        );
        let args = error("fn f(a: Int) -> Int = f(a % 2)");
        assert!(
            args.contains("want an operator (\"%\" is not one)"),
            "{args}"
        );
        let name = error("\nfn f(x: Int) -> Int = nope(x)");
        assert_eq!(
            name,
            "line 2: want a known name or kind (unknown kind \"nope\") at \"nope(x)\" in f"
        );
    }

    #[test]
    fn a_file_with_an_error_saves_no_records() {
        let mut store = Memory::default();
        let good = "type Order = (price: Decimal, count: Int)
fn id(n: Int) -> Int = n
example id(1) = 1
";
        for bad in ["fn dv(a: Int, b: Int) -> Int = a / b", "example id(1) = 2"] {
            add(&mut store, &format!("{good}{bad}")).unwrap_err();
            for kind in ["name", TYPE, "example"] {
                assert_eq!(store.current(kind).unwrap(), [], "{bad}");
            }
        }
        add(&mut store, good).unwrap();
        // An old name stays where it was.
        add(&mut store, "fn id(n: Int) -> Int = n + 1\nfn").unwrap_err();
        assert!(print(&store, "id").unwrap().contains("= n\n"));
    }

    #[test]
    fn bad_text_gives_the_line_and_what_was_wanted() {
        let mut store = Memory::default();
        let mut error = |text| add(&mut store, text).unwrap_err().to_string();
        assert!(error("fn f(x: Int) -> Int = x +\nfn").starts_with("line 2: want"));
        assert!(error("fn f(x: Int) -> Int = nope").contains("a known name or kind"));
        assert!(error("fn f(x: Nope) -> Int = x").starts_with("line 1: want a type"));
        let bad_data = error("fn f(x: (Int, Int)) -> Int =\n Field[é](x)");
        assert!(bad_data.starts_with("line 2: want"), "{bad_data}");
        assert!(error("fn f(x: Int) -> Bool = x + 1").contains("Bool"));
        let field = error("fn f(o: (total: Money, count: Int)) -> Int = o.size");
        assert!(field.starts_with("line 1: want a field of o"), "{field}");
        let unnamed = error("fn f(o: (Money, Int)) -> Int = o.count");
        assert!(
            unnamed.starts_with("line 1: want a field of o"),
            "{unnamed}"
        );
        add(&mut store, "fn g(x: Int) -> (a: Int, b: Int) = Tuple(x, x)").unwrap();
        let mut error = |text| add(&mut store, text).unwrap_err().to_string();
        let call = error("fn f(x: Int) -> Int = g(x).c");
        assert!(call.starts_with("line 1: want a field of g(x)"), "{call}");
        let data = error("fn f(t: Text) -> Option<(Int, Int)> = Parse[(a: Int, b: Int)](t)");
        assert!(data.starts_with("line 1: want"), "{data}");
    }
}
