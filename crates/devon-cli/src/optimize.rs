//! Level O1: rewrite a graph into a smaller one that gives the same
//! values and the same errors.

use crate::stored;
use devon_core::{Checker, Hash, Kind, Node};
use devon_eval::{Interpreter, Value};
use devon_store::{GraphIndex, NodeStore, RecordStore, Result, save};
use std::collections::HashMap;

/// The optimized form of `hash`, saved in the store. Two rules:
/// - a node that reads no parameters becomes its value, if the value is
///   an `Int`, a `Text` or a `Decimal`;
/// - `If`, `And` and `Or` with a known first input keep one input.
///
/// A rule is used only if the value it needs is computed without an
/// error, so an error is never hidden. Nodes that run functions (`Call`,
/// `Loop`, `Fold`, `Switch`, `Match`) and the nodes above them are never
/// run: they could run for ever.
pub fn optimize<S: NodeStore + GraphIndex>(store: &mut S, hash: Hash) -> Result<Hash> {
    rewrite(store, hash, &mut HashMap::new())
}

/// Like `optimize`, but the result is kept as a record, so a hash is
/// optimized only once.
pub fn kept<S: NodeStore + GraphIndex + RecordStore>(store: &mut S, hash: Hash) -> Result<Hash> {
    let key = hash.to_string();
    if let Some(record) = store.versions("optimized", &key)?.pop() {
        return Ok(record.fields[0].parse()?);
    }
    let new = optimize(store, hash)?;
    store.write("optimized", &key, vec![new.to_string()])?;
    Ok(new)
}

/// The new hash of each node, and whether it may be run.
type Done = HashMap<Hash, (Hash, bool)>;

fn rewrite<S: NodeStore + GraphIndex>(store: &mut S, hash: Hash, done: &mut Done) -> Result<Hash> {
    if let Some((new, _)) = done.get(&hash) {
        return Ok(*new);
    }
    let node = stored(store, hash)?;
    let mut inputs = vec![];
    let mut safe = !matches!(
        node.kind,
        Kind::Call
            | Kind::Loop
            | Kind::Fold
            | Kind::Switch
            | Kind::Match
            | Kind::External(_)
            | Kind::Binding { .. }
    );
    for input in &node.inputs {
        inputs.push(rewrite(store, *input, done)?);
        safe &= done[input].1;
    }
    let new = match inputs == node.inputs {
        true => hash,
        false => save(store, &Node::new(node.kind.clone(), inputs.clone()))?,
    };
    // The first input of `If`, `And` and `Or`, if it is known.
    let first = match node.kind {
        Kind::If | Kind::And | Kind::Or if done[&node.inputs[0]].1 => value(store, inputs[0])?,
        _ => None,
    };
    let new = match (&node.kind, first) {
        (Kind::If, Some(Value::Bool(yes))) => inputs[if yes { 1 } else { 2 }],
        (Kind::And, Some(Value::Bool(yes))) => inputs[usize::from(yes)],
        (Kind::Or, Some(Value::Bool(yes))) => inputs[usize::from(!yes)],
        _ if !safe => new,
        _ => match value(store, new)? {
            Some(Value::Int(n)) => save(store, &Node::new(Kind::Int(n), []))?,
            Some(Value::Bool(b)) => save(store, &Node::new(Kind::Bool(b), []))?,
            Some(Value::Text(text)) => save(store, &Node::new(Kind::Text(text.to_string()), []))?,
            Some(Value::Decimal(d)) => save(store, &Node::new(Kind::Decimal(d), []))?,
            _ => new,
        },
    };
    done.insert(hash, (new, safe));
    done.entry(new).or_insert((new, safe));
    Ok(new)
}

/// The value of a node that reads no parameters; `None` if it reads
/// some, is not a value, or fails.
fn value(store: &impl NodeStore, hash: Hash) -> Result<Option<Value>> {
    let get = |hash| store.node(hash);
    let closed = Checker::new(&get).check_part(hash);
    if !closed.is_ok_and(|checked| checked.free.is_empty()) {
        return Ok(None);
    }
    Ok(Interpreter::new(&get).eval(hash).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax;
    use devon_store::{Memory, Name, NameStore};

    /// The text of `source` (one function `f`) after it is optimized.
    fn optimized(source: &str) -> String {
        let mut store = Memory::default();
        syntax::add(&mut store, source).unwrap();
        let name = store.name("f").unwrap().unwrap();
        let hash = optimize(&mut store, name.hash).unwrap();
        // Optimizing again changes nothing.
        assert_eq!(optimize(&mut store, hash).unwrap(), hash);
        store.set(Name { hash, ..name }).unwrap();
        syntax::print(&store, "f").unwrap().trim_end().to_owned()
    }

    #[test]
    fn constants_are_computed() {
        assert_eq!(
            optimized("fn f(x: Int) -> Int = x + 2 * 3"),
            "fn f(x: Int) -> Int = x + 6"
        );
        assert_eq!(
            optimized(r#"fn f(x: Text) -> Int = Length(x) + Length("abc")"#),
            "fn f(x: Text) -> Int = Length(x) + 3"
        );
    }

    #[test]
    fn a_known_condition_keeps_one_branch() {
        assert_eq!(
            optimized("fn f(x: Int) -> Int = if 1 < 2 then x else 0"),
            "fn f(x: Int) -> Int = x"
        );
        assert_eq!(
            optimized("fn f(x: Int) -> Bool = 1 < 2 && x < 3"),
            "fn f(x: Int) -> Bool = x < 3"
        );
        assert_eq!(
            optimized("fn f(x: Int) -> Bool = 2 < 1 && x < 3"),
            "fn f(x: Int) -> Bool = false"
        );
    }

    #[test]
    fn an_error_is_never_hidden() {
        let source = "fn f(x: Int) -> Int = x + (9223372036854775807 + 1)";
        assert_eq!(optimized(source), source);
        let source = "fn f(x: Int) -> Int = if 1 < 2 then x else 1 * (9223372036854775807 + 1)";
        assert_eq!(optimized(source), "fn f(x: Int) -> Int = x");
    }

    #[test]
    fn calls_and_loops_are_not_run() {
        let source = "fn inc(n: Int) -> Int = n + 1\nfn f(x: Int) -> Int = x + inc(1)";
        assert_eq!(optimized(source), "fn f(x: Int) -> Int = x + inc(1)");
        let source = "fn f(x: Int) -> Int = x + Loop(3, 0, fn(t: Int, i: Int) -> Int = t + i)";
        assert_eq!(optimized(source), source);
    }
}
