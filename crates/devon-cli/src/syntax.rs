//! A short text form of functions, one function on a line:
//!
//! `fn max(a: Int, b: Int) -> Int = if a < b then b else a`
//!
//! `+ - * < == && || !` are `Add`, `Sub`, `Mul`, `Less`, `Equal`, `And`,
//! `Or` and `Not`. `name(args)` calls a named function or a parameter.
//! `fn(x: Int) -> Int = ...` is a function inside a body. A function
//! calls itself by its own name (a `Self` node). Every other node is
//! `Kind[data](inputs)`, like `Round[2, half_even](x)`.
//!
//! Names are labels outside the hash. The parameter names of a function
//! and of the functions inside it are kept with its name, in the order
//! of the text, so `print` gives back the text that `add` read.

use crate::json as nodes;
use devon_core::{Hash, Kind, Node, Type};
use devon_store::{GraphIndex, Name, NameStore, NodeStore, Result, save};
use serde_json::{Value as Json, json};
use std::collections::HashMap;

/// Infix operators: text, kind and how strongly they bind.
const INFIX: [(&str, &str, u8); 7] = [
    ("||", "Or", 1),
    ("&&", "And", 2),
    ("==", "Equal", 3),
    ("<", "Less", 3),
    ("+", "Add", 4),
    ("-", "Sub", 4),
    ("*", "Mul", 5),
];
/// How strongly `!` binds.
const NOT: u8 = 6;
/// How strongly a name, a literal or `Kind(...)` binds.
const ATOM: u8 = 7;

/// Read the functions of a text, save them and their names. Gives each
/// name and hash.
pub fn add<S>(store: &mut S, text: &str) -> Result<Vec<(String, Hash)>>
where
    S: NodeStore + GraphIndex + NameStore,
{
    let mut reader = Reader {
        text,
        at: 0,
        store,
        scopes: vec![],
        names: vec![],
    };
    let mut added = vec![];
    while reader.more() {
        reader.word("fn")?;
        let name = reader
            .ident()
            .ok_or_else(|| reader.error("a function name"))?;
        let hash = reader.function(Some(name.clone()))?;
        let params = std::mem::take(&mut reader.names);
        reader.store.set(Name {
            name: name.clone(),
            hash,
            params,
        })?;
        added.push((name, hash));
    }
    Ok(added)
}

/// The parameters of a function, and its own name and type if it has a name.
type Scope = (Vec<(String, Type)>, Option<(String, Type)>);

struct Reader<'a, S> {
    text: &'a str,
    at: usize,
    store: &'a mut S,
    /// The functions around, the nearest last.
    scopes: Vec<Scope>,
    /// Every parameter name so far, in the order of the text.
    names: Vec<String>,
}

impl<'a, S: NodeStore + GraphIndex + NameStore> Reader<'a, S> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn more(&mut self) -> bool {
        self.at = self.text.len() - self.rest().trim_start().len();
        self.at < self.text.len()
    }

    fn error(&self, want: &str) -> devon_store::Error {
        let line = self.text[..self.at].lines().count().max(1);
        let near: String = self.rest().chars().take(20).collect();
        format!("line {line}: want {want} at \"{near}\"").into()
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

    fn ty(&mut self) -> Result<Type> {
        self.more();
        let (ty, rest) = read_type(self.rest()).ok_or_else(|| self.error("a type"))?;
        self.at = self.text.len() - rest.len();
        Ok(ty)
    }

    fn node(&mut self, json: Json) -> Result<Hash> {
        let node: Node = nodes::to_node(&json, |text| Ok(text.parse()?))?;
        save(self.store, &node)
    }

    fn kind(&mut self, kind: &str, inputs: &[Hash]) -> Result<Hash> {
        let inputs: Vec<_> = inputs.iter().map(Hash::to_string).collect();
        self.node(json!({ "kind": kind, "inputs": inputs }))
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
            params.push((name, self.ty()?));
        }
        self.expect("->")?;
        let result = self.ty()?;
        self.expect("=")?;
        let types: Vec<_> = params.iter().map(|(_, ty)| nodes::from_type(ty)).collect();
        self.names
            .extend(params.iter().map(|(name, _)| name.clone()));
        let ty = Type::function(
            params.iter().map(|(_, ty)| ty.clone()).collect::<Vec<_>>(),
            result.clone(),
        );
        self.scopes.push((params, own.map(|own| (own, ty))));
        let body = self.expr(0);
        self.scopes.pop();
        let signature =
            json!({ "kind": "Signature", "params": types, "result": nodes::from_type(&result) });
        let signature = self.node(signature)?;
        self.kind("Fn", &[signature, body?])
    }

    /// An expression whose operators bind at least as strongly as `level`.
    fn expr(&mut self, level: u8) -> Result<Hash> {
        let mut left = self.unary()?;
        'more: loop {
            for (text, kind, strength) in INFIX {
                if strength >= level && self.eat(text) {
                    let right = self.expr(strength + 1)?;
                    left = self.kind(kind, &[left, right])?;
                    continue 'more;
                }
            }
            return Ok(left);
        }
    }

    fn unary(&mut self) -> Result<Hash> {
        if self.eat("!") {
            let value = self.unary()?;
            return self.kind("Not", &[value]);
        }
        self.atom()
    }

    fn atom(&mut self) -> Result<Hash> {
        self.more();
        let rest = self.rest();
        if self.eat("(") {
            let inner = self.expr(0)?;
            self.expect(")")?;
            return Ok(inner);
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
            return self.node(json!({ "kind": "Int", "value": number }));
        }
        let start = self.at;
        let name = self.ident().ok_or_else(|| self.error("a value"))?;
        match name.as_str() {
            "if" => {
                let cond = self.expr(0)?;
                self.word("then")?;
                let then = self.expr(0)?;
                self.word("else")?;
                let other = self.expr(0)?;
                return self.kind("If", &[cond, then, other]);
            }
            "fn" => return self.function(None),
            _ => {}
        }
        // A parameter, or the function itself, the nearest first.
        let local = self
            .scopes
            .iter()
            .rev()
            .enumerate()
            .find_map(|(depth, (params, own))| {
                if let Some(index) = params.iter().position(|(param, _)| *param == name) {
                    let ty = nodes::from_type(&params[index].1);
                    return Some(
                        json!({ "kind": "Param", "depth": depth, "index": index, "type": ty }),
                    );
                }
                let (_, ty) = own.as_ref().filter(|(own, _)| *own == name)?;
                Some(json!({ "kind": "Self", "depth": depth, "type": nodes::from_type(ty) }))
            });
        let callee = match local {
            Some(json) => self.node(json)?,
            None => match self.store.name(&name)? {
                Some(named) => named.hash,
                None => return self.generic(&name, start),
            },
        };
        if !self.rest().starts_with('(') {
            return Ok(callee);
        }
        let mut inputs = vec![callee];
        inputs.extend(self.args()?);
        self.kind("Call", &inputs)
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
        self.node(json).map_err(|error| {
            self.at = start;
            self.error(&format!("a known name or kind ({error})"))
        })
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
        self.node(json!({ "kind": "Text", "value": text }))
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
fn list(mut rest: &str, close: char) -> Option<(Vec<Type>, &str)> {
    let mut items = vec![];
    while !rest.starts_with(close) {
        if !items.is_empty() {
            rest = rest.strip_prefix(", ")?;
        }
        let (item, after) = read_type(rest)?;
        items.push(item);
        rest = after;
    }
    Some((items, &rest[1..]))
}

/// A type parameter: one capital letter, `A` for the first.
pub fn var(name: &str) -> Option<Type> {
    match name.as_bytes() {
        [letter @ b'A'..=b'Z'] => Some(Type::Var(letter - b'A')),
        _ => None,
    }
}

/// A type at the start of the text, and the rest of the text.
pub fn read_type(text: &str) -> Option<(Type, &str)> {
    if let Some(rest) = text.strip_prefix('(') {
        let (items, rest) = list(rest, ')')?;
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
    if name == "Fn" {
        let (params, rest) = list(rest.strip_prefix('(')?, ')')?;
        let (result, rest) = read_type(rest.strip_prefix(" -> ")?)?;
        return Some((Type::function(params, result), rest));
    }
    let (mut items, rest) = list(rest.strip_prefix('<')?, '>')?;
    let ty = match (name, items.len()) {
        ("Option", 1) => Type::option(items.remove(0)),
        ("List", 1) => Type::list(items.remove(0)),
        ("Result", 2) => Type::result(items.remove(0), items.remove(0)),
        ("Map", 2) => Type::map(items.remove(0), items.remove(0)),
        ("Enum", _) => Type::Enum(items.into()),
        _ => return None,
    };
    Some((ty, rest))
}

/// Write a named function as text, the way `add` reads it.
pub fn print<S: NodeStore + NameStore>(store: &S, name: &str) -> Result<String> {
    let root = store
        .name(name)?
        .ok_or_else(|| format!("no name \"{name}\""))?;
    let mut named = HashMap::new();
    for other in store.names()? {
        let kind = store.node(other.hash)?.map(|node| node.kind);
        if other.hash != root.hash && matches!(kind, Some(Kind::Fn | Kind::External(_))) {
            named.entry(other.hash).or_insert(other.name);
        }
    }
    let mut writer = Writer {
        store,
        named,
        names: root.params.into_iter(),
        scopes: vec![],
        fresh: 0,
    };
    Ok(format!(
        "fn {name}{}",
        writer.function(root.hash, Some(name.into()))?
    ))
}

struct Writer<'a, S> {
    store: &'a S,
    /// Named functions, printed by name.
    named: HashMap<Hash, String>,
    /// The parameter names kept with the name, in the order of the text.
    names: std::vec::IntoIter<String>,
    /// The parameter names of the functions around, and their own names.
    scopes: Vec<(Vec<String>, Option<String>)>,
    /// The number of the last made-up parameter name.
    fresh: usize,
}

impl<S: NodeStore> Writer<'_, S> {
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
            let name = self.names.next().unwrap_or_else(|| {
                self.fresh += 1;
                format!("p{}", self.fresh)
            });
            params.push(format!("{name}: {ty}"));
            names.push(name);
        }
        self.scopes.push((names, own));
        let body = self.expr(*body, 0);
        self.scopes.pop();
        let result = &signature.result;
        Ok(format!("({}) -> {result} = {}", params.join(", "), body?))
    }

    /// The own name of the function `depth` functions out, if it has one.
    fn own(&self, depth: u32) -> Option<String> {
        let scope = self.scopes.len().checked_sub(depth as usize + 1)?;
        self.scopes[scope].1.clone()
    }

    fn list(&mut self, inputs: &[Hash]) -> Result<String> {
        let items: Result<Vec<_>> = inputs.iter().map(|input| self.expr(*input, 0)).collect();
        Ok(items?.join(", "))
    }

    /// The text of a node, in brackets if it binds less than `level`.
    fn expr(&mut self, hash: Hash, level: u8) -> Result<String> {
        let node = self.node(hash)?;
        let inputs = &node.inputs[..];
        let infix = INFIX.iter().find(|(_, kind, _)| *kind == node.kind.name());
        let (text, strength) = match (&node.kind, inputs) {
            _ if self.named.contains_key(&hash) => (self.named[&hash].clone(), ATOM),
            (Kind::Int(n), _) => (n.to_string(), ATOM),
            (Kind::Text(text), _) => (quote(text), ATOM),
            (Kind::Param { depth, index, .. }, _) => {
                let scope = self.scopes.len().checked_sub(*depth as usize + 1);
                let name = scope.and_then(|scope| self.scopes[scope].0.get(*index as usize));
                let name = name.ok_or("a parameter outside every function")?;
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
            (Kind::Not, [value]) => (format!("!{}", self.expr(*value, NOT)?), NOT),
            (_, [a, b]) if infix.is_some() => {
                let (text, _, strength) = infix.unwrap();
                let left = self.expr(*a, *strength)?;
                let right = self.expr(*b, strength + 1)?;
                (format!("{left} {text} {right}"), *strength)
            }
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
    }

    #[test]
    fn names_do_not_change_hashes() {
        let mut a = Memory::default();
        let mut b = Memory::default();
        let one = add(&mut a, "fn f(x: Int) -> Int = x + 1").unwrap();
        let two = add(&mut b, "fn g(y: Int) -> Int = y + 1").unwrap();
        assert_eq!(one[0].1, two[0].1);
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
    }
}
