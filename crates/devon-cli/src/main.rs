//! The `devon` command-line tool.

mod json;
mod short;

use clap::{Parser, Subcommand};
use devon_core::{Checker, Hash, Kind, Node, Type};
use devon_eval::{Interpreter, Value};
use devon_store::{Drevo, GraphIndex, Name, NameStore, NodeStore, Result, reindex, save};
use serde_json::json;
use short::Hashes;
use std::collections::{BTreeSet, HashSet};
use std::{path::PathBuf, process::ExitCode};

#[derive(Parser)]
#[command(about = "Programs as a graph of nodes")]
struct Cli {
    /// Where the store is on disk.
    #[arg(long, global = true, default_value = ".devon/db")]
    store: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check a node, save it, print its hash
    AddNode { json: String },
    /// Type-check a node and everything under it, print its type
    Check { node: String },
    /// Run a program and print the result
    Run {
        node: String,
        /// Arguments of the function: whole numbers, `true` or `false`
        #[arg(allow_negative_numbers = true)]
        args: Vec<String>,
    },
    /// Print a node and what it depends on
    Deps {
        node: String,
        /// How many steps down to go
        #[arg(long, default_value_t = 1)]
        depth: usize,
    },
    /// Print the nodes that use this node
    Dependents { node: String },
    /// Build the graph index again from the node store
    Reindex,
    /// Show which named nodes would change if `old` became `new`
    Replace { old: String, new: String },
    /// Set or move a name
    Name {
        name: String,
        node: String,
        /// Names of the function parameters, like `a,b`
        #[arg(long, value_delimiter = ',')]
        params: Vec<String>,
    },
    /// Print one node
    Show { node: String },
}

/// A name or the start of a hash, as the user typed it.
fn resolve(store: &impl NameStore, known: &Hashes, text: &str) -> Result<Hash> {
    match store.name(text)? {
        Some(name) => Ok(name.hash),
        None => known.find(text),
    }
}

/// The node with this hash, or an error.
fn stored(store: &impl NodeStore, hash: Hash) -> Result<Node> {
    Ok(store
        .node(hash)?
        .ok_or_else(|| format!("node {hash} is not in the store"))?)
}

/// How many parameters a node has: `None` if it is not a function.
fn param_count(store: &impl NodeStore, node: &Node) -> Result<Option<usize>> {
    let [signature, _] = node.inputs[..] else {
        return Ok(None);
    };
    Ok(match (&node.kind, stored(store, signature)?.kind) {
        (Kind::Fn, Kind::Signature(signature)) => Some(signature.params.len()),
        _ => None,
    })
}

/// One line about a node: hash, kind, data and names.
fn line(store: &(impl NodeStore + NameStore), known: &Hashes, hash: Hash) -> Result<String> {
    let node = stored(store, hash)?;
    let mut line = format!("{} {}", known.short(hash), node.kind.name());
    match node.kind {
        Kind::Int(value) => line += &format!(" {value}"),
        Kind::Param { depth, index, ty } => line += &format!(" {depth}.{index}: {ty}"),
        Kind::Signature(signature) => line += &format!(" {}", Type::Fn(Box::new(signature))),
        _ => {}
    }
    for name in store.names()?.iter().filter(|name| name.hash == hash) {
        line += &format!(" = {}", name.name);
        if !name.params.is_empty() {
            line += &format!("({})", name.params.join(", "));
        }
    }
    Ok(line)
}

/// Add the lines of a node and its inputs, `depth` steps down.
/// A node that was printed before is not opened again.
fn deps<S: NodeStore + GraphIndex + NameStore>(
    (store, known): (&S, &Hashes),
    hash: Hash,
    (level, depth): (usize, usize),
    seen: &mut HashSet<Hash>,
    out: &mut Vec<String>,
) -> Result<()> {
    out.push(format!(
        "{}{}",
        "  ".repeat(level),
        line(store, known, hash)?
    ));
    if level < depth && seen.insert(hash) {
        for input in store.inputs(hash)? {
            deps((store, known), input, (level + 1, depth), seen, out)?;
        }
    }
    Ok(())
}

/// Run one command and give the text to print.
fn run<S: NodeStore + GraphIndex + NameStore>(store: &mut S, command: Command) -> Result<String> {
    let mut known = Hashes(store.hashes()?);
    match command {
        Command::AddNode { json } => {
            let node = json::to_node(&serde_json::from_str(&json)?, |text| {
                resolve(store, &known, text)
            })?;
            let hash = save(store, &node)?;
            known.add(hash);
            Ok(known.short(hash))
        }
        Command::Check { node } => {
            let hash = resolve(store, &known, &node)?;
            Ok(Checker::new(&|hash| store.node(hash))
                .check(hash)?
                .to_string())
        }
        Command::Run { node, args } => {
            let hash = resolve(store, &known, &node)?;
            let arg = |text: &String| match text.parse() {
                Ok(flag) => Ok(Value::Bool(flag)),
                Err(_) => Ok(Value::Int(text.parse().map_err(|_| {
                    format!("argument \"{text}\" is not a whole number, true or false")
                })?)),
            };
            let args = args.iter().map(arg).collect::<Result<_>>()?;
            let get = |hash| store.node(hash);
            Ok(Interpreter::new(&get).run_program(hash, args)?.to_string())
        }
        Command::Deps { node, depth } => {
            let mut lines = vec![];
            let hash = resolve(store, &known, &node)?;
            deps(
                (store, &known),
                hash,
                (0, depth),
                &mut HashSet::new(),
                &mut lines,
            )?;
            Ok(lines.join("\n"))
        }
        Command::Dependents { node } => {
            let hash = resolve(store, &known, &node)?;
            let users = store.dependents(hash)?;
            let lines = users.iter().map(|user| line(store, &known, *user));
            Ok(lines.collect::<Result<Vec<_>>>()?.join("\n"))
        }
        Command::Reindex => Ok(format!("{} nodes", reindex(store)?)),
        // A preview: nothing is stored.
        Command::Replace { old, new } => {
            let (old, new) = (resolve(store, &known, &old)?, resolve(store, &known, &new)?);
            let get = |hash| store.node(hash);
            let mut checker = Checker::new(&get);
            let (was, will) = (checker.check_part(old)?, checker.check_part(new)?);
            if was != will {
                let text = format!("the types differ: {} and {}", was.ty, will.ty);
                return Err(text.into());
            }
            // Every node above `old` would get a new hash.
            let (mut changed, mut todo) = (HashSet::from([old]), vec![old]);
            while let Some(hash) = todo.pop() {
                let users = store.dependents(hash)?;
                todo.extend(users.into_iter().filter(|user| changed.insert(*user)));
            }
            let names = store.names()?;
            let named = names.iter().filter(|name| changed.contains(&name.hash));
            let (count, named) = (named.clone().count(), named.map(|name| name.hash));
            let mut lines = vec![format!(
                "{} nodes and {count} names would change",
                changed.len()
            )];
            for hash in named.collect::<BTreeSet<_>>() {
                lines.push(line(store, &known, hash)?);
            }
            Ok(lines.join("\n"))
        }
        Command::Name { name, node, params } => {
            let hash = resolve(store, &known, &node)?;
            let count = param_count(store, &stored(store, hash)?)?;
            if !params.is_empty() && count != Some(params.len()) {
                let have = count.map_or("is not a function".into(), |n| format!("has {n}"));
                let given = params.len();
                return Err(format!("{given} parameter names given, but the node {have}").into());
            }
            let text = format!("{name} -> {}", known.short(hash));
            store.set(Name { name, hash, params })?;
            Ok(text)
        }
        Command::Show { node } => {
            let hash = resolve(store, &known, &node)?;
            let mut json = json::from_node(&stored(store, hash)?, |hash| known.short(hash));
            // Names are labels next to the node, not a part of it.
            let names = store.names()?.into_iter().filter(|name| name.hash == hash);
            let names: Vec<_> = names
                .map(|name| json!({ "name": name.name, "params": name.params }))
                .collect();
            if !names.is_empty() {
                json["names"] = names.into();
            }
            Ok(json.to_string())
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match Drevo::open(&cli.store).and_then(|mut store| run(&mut store, cli.command)) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devon_store::Memory;

    /// Run `devon` with these words on a store.
    fn devon(store: &mut Memory, args: &[&str]) -> Result<String> {
        let cli = Cli::try_parse_from([&["devon"], args].concat())?;
        run(store, cli.command)
    }

    fn error(store: &mut Memory, args: &[&str]) -> String {
        devon(store, args).unwrap_err().to_string()
    }

    #[test]
    fn add_node_saves_a_node_and_prints_its_hash() {
        let mut store = Memory::default();
        let five = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 5}"#]).unwrap();
        assert_eq!(five, Node::new(Kind::Int(5), []).hash().to_string()[..8]);
        // The same node again gives the same hash and is stored once.
        let again = devon(&mut store, &["add-node", r#"{"value": 5, "kind": "Int"}"#]).unwrap();
        assert_eq!(again, five);
        assert_eq!(store.hashes().unwrap().len(), 1);

        let sum = format!(r#"{{"kind": "Add", "inputs": ["{five}", "{five}"]}}"#);
        let sum = devon(&mut store, &["add-node", &sum]).unwrap();
        let shown = devon(&mut store, &["show", &sum]).unwrap();
        let want = format!(r#"{{"hash":"{sum}","inputs":["{five}","{five}"],"kind":"Add"}}"#);
        assert_eq!(shown, want);
    }

    #[test]
    fn every_kind_goes_to_json_and_back() {
        let mut store = Memory::default();
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let int = r#""Int""#;
        let step = format!(r#"{{"params": [{int}, {int}], "result": {int}}}"#);
        let value = add(&format!(
            r#"{{"kind": "Param", "depth": 0, "index": 0, "type": {int}}}"#
        ));
        let n = add(&format!(
            r#"{{"kind": "Param", "depth": 1, "index": 0, "type": {int}}}"#
        ));
        let body = add(&format!(
            r#"{{"kind": "Param", "depth": 0, "index": 1, "type": {step}}}"#
        ));
        let one = add(r#"{"kind": "Int", "value": -1}"#);
        let less = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{value}", "{one}"]}}"#
        ));
        let call = add(&format!(
            r#"{{"kind": "Call", "inputs": ["{body}", "{value}", "{one}"]}}"#
        ));
        let mul = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{value}", "{one}"]}}"#
        ));
        let pick = add(&format!(
            r#"{{"kind": "If", "inputs": ["{less}", "{call}", "{mul}"]}}"#
        ));
        let looped = add(&format!(
            r#"{{"kind": "Loop", "inputs": ["{n}", "{pick}", "{body}"]}}"#
        ));
        let signature = add(&format!(
            r#"{{"kind": "Signature", "params": [{int}, {step}], "result": {int}}}"#
        ));
        let function = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{looped}"]}}"#
        ));

        for hash in [
            value, n, body, one, less, call, mul, pick, looped, signature, function,
        ] {
            let shown = devon(&mut store, &["show", &hash]).unwrap();
            assert_eq!(
                devon(&mut store, &["add-node", &shown]).unwrap(),
                hash,
                "{shown}"
            );
        }
    }

    #[test]
    fn a_bad_node_is_rejected_with_a_clear_error() {
        let mut store = Memory::default();
        let five = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 5}"#]).unwrap();
        let cases = [
            (r#"{"kind": "Sub"}"#, r#"unknown kind "Sub""#),
            (r#"{"value": 5}"#, r#"a node needs a "kind""#),
            (
                r#"{"kind": "Int", "value": 1.5}"#,
                r#"Int needs a whole number "value""#,
            ),
            (
                r#"{"kind": "Add", "inputs": ["max", "max"]}"#,
                r#""max" is not a name or the start of a stored hash"#,
            ),
            (
                r#"{"kind": "Add", "inputs": "max"}"#,
                r#""inputs" is a list"#,
            ),
            (
                r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Text"}"#,
                r#""Text" is not a type"#,
            ),
            (
                r#"{"kind": "Param", "depth": -1, "index": 0, "type": "Int"}"#,
                r#"Param needs a small whole number "depth""#,
            ),
            (
                r#"{"kind": "Signature", "result": "Int"}"#,
                r#"a signature needs a "params" list"#,
            ),
            ("{", "EOF"),
        ];
        for (json, want) in cases {
            let text = error(&mut store, &["add-node", json]);
            assert!(text.contains(want), "{json}: {text}");
        }
        let text = error(
            &mut store,
            &[
                "add-node",
                &format!(r#"{{"kind": "Add", "inputs": ["{five}"]}}"#),
            ],
        );
        assert!(text.ends_with("needs 2 inputs, but has 1"), "{text}");
        assert_eq!(store.hashes().unwrap().len(), 1, "nothing bad is stored");
    }

    /// Save `max(a, b)` and give the hashes of the function and of `Int(5)`.
    fn max(store: &mut Memory) -> (String, String) {
        let mut add = |json: &str| devon(store, &["add-node", json]).unwrap();
        let a = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#);
        let b = add(r#"{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}"#);
        let less = add(&format!(r#"{{"kind": "Less", "inputs": ["{a}", "{b}"]}}"#));
        let pick = add(&format!(
            r#"{{"kind": "If", "inputs": ["{less}", "{b}", "{a}"]}}"#
        ));
        let signature = add(r#"{"kind": "Signature", "params": ["Int", "Int"], "result": "Int"}"#);
        let function = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{pick}"]}}"#
        ));
        (function, add(r#"{"kind": "Int", "value": 5}"#))
    }

    #[test]
    fn a_name_points_to_a_node_and_can_move() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        let said = devon(&mut store, &["name", "max", &function, "--params", "a,b"]).unwrap();
        assert_eq!(said, format!("max -> {function}"));
        let shown = devon(&mut store, &["show", "max"]).unwrap();
        assert!(
            shown.contains(r#""names":[{"name":"max","params":["a","b"]}]"#),
            "{shown}"
        );
        assert!(
            shown.contains(&format!(r#""hash":"{function}""#)),
            "{shown}"
        );

        // A name works where a hash works.
        devon(&mut store, &["name", "five", &five]).unwrap();
        let call = r#"{"kind": "Call", "inputs": ["max", "five", "five"]}"#;
        let call = devon(&mut store, &["add-node", call]).unwrap();
        let shown = devon(&mut store, &["show", &call]).unwrap();
        assert!(
            shown.contains(&format!(r#""inputs":["{function}","{five}","{five}"]"#)),
            "{shown}"
        );

        devon(&mut store, &["name", "max", "five"]).unwrap();
        assert!(
            store
                .name("max")
                .unwrap()
                .unwrap()
                .hash
                .to_string()
                .starts_with(&five)
        );
    }

    #[test]
    fn names_change_no_hash() {
        let mut store = Memory::default();
        let (function, _) = max(&mut store);
        let before = store.hashes().unwrap();
        devon(&mut store, &["name", "max", &function, "--params", "a,b"]).unwrap();
        devon(
            &mut store,
            &["name", "biggest", &function, "--params", "left,right"],
        )
        .unwrap();
        devon(&mut store, &["name", "max", &function, "--params", "x,y"]).unwrap();
        assert_eq!(store.hashes().unwrap(), before);
        // The shown node, with its names, still has the same hash.
        let shown = devon(&mut store, &["show", "biggest"]).unwrap();
        assert_eq!(devon(&mut store, &["add-node", &shown]).unwrap(), function);
    }

    #[test]
    fn a_wrong_name_command_is_rejected() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        let gone = "ab".repeat(32);
        let cases = [
            (
                vec!["name", "max", &function, "--params", "a"],
                "1 parameter names given, but the node has 2".to_string(),
            ),
            (
                vec!["name", "five", &five, "--params", "a"],
                "1 parameter names given, but the node is not a function".into(),
            ),
            (
                vec!["name", "x", &gone],
                format!(r#""{gone}" is not a name or the start of a stored hash"#),
            ),
            (
                vec!["name", "x", "y"],
                r#""y" is not a name or the start of a stored hash"#.into(),
            ),
        ];
        for (args, want) in cases {
            assert_eq!(error(&mut store, &args), want);
        }
        assert_eq!(store.names().unwrap(), []);
    }

    /// Save `(2 + 3) * (2 + 3)` and give the hashes of 2, 3, sum, product.
    fn square(store: &mut Memory) -> [String; 4] {
        let mut add = |json: &str| devon(store, &["add-node", json]).unwrap();
        let two = add(r#"{"kind": "Int", "value": 2}"#);
        let three = add(r#"{"kind": "Int", "value": 3}"#);
        let sum = add(&format!(
            r#"{{"kind": "Add", "inputs": ["{two}", "{three}"]}}"#
        ));
        let product = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{sum}", "{sum}"]}}"#
        ));
        [two, three, sum, product]
    }

    #[test]
    fn deps_prints_a_node_and_its_inputs_to_a_depth() {
        let mut store = Memory::default();
        let [two, three, sum, product] = square(&mut store);
        // Depth 1: only the node and its direct inputs.
        let want = format!("{product} Mul\n  {sum} Add\n  {sum} Add");
        assert_eq!(devon(&mut store, &["deps", &product]).unwrap(), want);
        assert_eq!(
            devon(&mut store, &["deps", &product, "--depth", "1"]).unwrap(),
            want
        );
        assert_eq!(
            devon(&mut store, &["deps", &product, "--depth", "0"]).unwrap(),
            format!("{product} Mul")
        );
        // A node that is used twice is opened once.
        let want =
            format!("{product} Mul\n  {sum} Add\n    {two} Int 2\n    {three} Int 3\n  {sum} Add");
        for depth in ["2", "9"] {
            assert_eq!(
                devon(&mut store, &["deps", &product, "--depth", depth]).unwrap(),
                want
            );
        }
    }

    #[test]
    fn dependents_lists_every_node_that_uses_a_hash() {
        let mut store = Memory::default();
        let [two, _, sum, product] = square(&mut store);
        let double = format!(r#"{{"kind": "Add", "inputs": ["{two}", "{two}"]}}"#);
        let double = devon(&mut store, &["add-node", &double]).unwrap();
        let mut want = [format!("{sum} Add"), format!("{double} Add")];
        want.sort();
        assert_eq!(
            devon(&mut store, &["dependents", &two]).unwrap(),
            want.join("\n")
        );
        assert_eq!(
            devon(&mut store, &["dependents", &sum]).unwrap(),
            format!("{product} Mul")
        );
        assert_eq!(devon(&mut store, &["dependents", &product]).unwrap(), "");
        let gone = "ab".repeat(32);
        assert_eq!(
            error(&mut store, &["dependents", &gone]),
            format!(r#""{gone}" is not a name or the start of a stored hash"#)
        );
    }

    #[test]
    fn a_line_shows_data_and_names() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        devon(&mut store, &["name", "max", &function, "--params", "a,b"]).unwrap();
        devon(&mut store, &["name", "biggest", &function]).unwrap();
        let call = r#"{"kind": "Call", "inputs": ["max", "max", "max"]}"#;
        assert!(devon(&mut store, &["add-node", call]).is_err());
        let call = format!(r#"{{"kind": "Call", "inputs": ["max", "{five}", "{five}"]}}"#);
        let call = devon(&mut store, &["add-node", &call]).unwrap();

        let lines = devon(&mut store, &["deps", &call, "--depth", "3"]).unwrap();
        let lines: Vec<_> = lines.lines().collect();
        assert_eq!(lines[0], format!("{call} Call"));
        assert_eq!(lines[1], format!("  {function} Fn = biggest = max(a, b)"));
        assert!(
            lines[2].ends_with(" Signature Fn(Int, Int) -> Int"),
            "{}",
            lines[2]
        );
        assert!(lines[3].ends_with(" If"), "{}", lines[3]);
        assert!(lines[4].ends_with(" Less"), "{}", lines[4]);
        assert!(lines[5].ends_with(" Param 0.1: Int"), "{}", lines[5]);
        assert_eq!(lines[7], format!("  {five} Int 5"));
        assert_eq!(devon(&mut store, &["dependents", "max"]).unwrap(), lines[0]);
    }

    #[test]
    fn check_prints_the_type() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        devon(&mut store, &["name", "max", &function]).unwrap();
        assert_eq!(
            devon(&mut store, &["check", "max"]).unwrap(),
            "Fn(Int, Int) -> Int"
        );
        assert_eq!(devon(&mut store, &["check", &five]).unwrap(), "Int");

        // A parameter outside every function can be stored, but it is not a program.
        let open = r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#;
        let open = devon(&mut store, &["add-node", open]).unwrap();
        let text = error(&mut store, &["check", &open]);
        assert!(
            text.ends_with("parameter (0, 0) is outside every Fn"),
            "{text}"
        );
    }

    #[test]
    fn run_prints_the_result() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        devon(&mut store, &["name", "max", &function]).unwrap();
        assert_eq!(devon(&mut store, &["run", "max", "2", "3"]).unwrap(), "3");
        assert_eq!(
            devon(&mut store, &["run", "max", "-2", "-3"]).unwrap(),
            "-2"
        );
        assert_eq!(
            devon(&mut store, &["run", &function, "7", "7"]).unwrap(),
            "7"
        );
        assert_eq!(devon(&mut store, &["run", &five]).unwrap(), "5");

        let less = format!(r#"{{"kind": "Less", "inputs": ["{five}", "{five}"]}}"#);
        let less = devon(&mut store, &["add-node", &less]).unwrap();
        assert_eq!(devon(&mut store, &["run", &less]).unwrap(), "false");
    }

    #[test]
    fn a_wrong_run_gives_a_clear_error() {
        let mut store = Memory::default();
        let (function, _) = max(&mut store);
        let wrong = "the arguments do not match the program type Fn(Int, Int) -> Int";
        assert_eq!(error(&mut store, &["run", &function, "2"]), wrong);
        assert_eq!(error(&mut store, &["run", &function, "2", "true"]), wrong);
        let text = error(&mut store, &["run", &function, "2", "x"]);
        assert_eq!(text, r#"argument "x" is not a whole number, true or false"#);

        let big = format!(r#"{{"kind": "Int", "value": {}}}"#, i64::MAX);
        let big = devon(&mut store, &["add-node", &big]).unwrap();
        let sum = format!(r#"{{"kind": "Add", "inputs": ["{big}", "{big}"]}}"#);
        let sum = devon(&mut store, &["add-node", &sum]).unwrap();
        let text = error(&mut store, &["run", &sum]);
        assert_eq!(
            text,
            format!("Add #{}: the result does not fit in 64 bits", &sum[..8])
        );
    }

    #[test]
    fn replace_shows_the_names_that_would_change() {
        let mut store = Memory::default();
        let [two, three, sum, product] = square(&mut store);
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let other = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{three}", "{three}"]}}"#
        ));
        let flag = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{two}", "{three}"]}}"#
        ));
        for (name, hash) in [
            ("sum", &sum),
            ("square", &product),
            ("total", &product),
            ("nine", &other),
        ] {
            devon(&mut store, &["name", name, hash]).unwrap();
        }
        let before = (store.hashes().unwrap(), store.names().unwrap());

        // `two` is under the sum, the product and the flag; not under `nine`.
        let text = devon(&mut store, &["replace", &two, &three]).unwrap();
        let mut want = [
            format!("{product} Mul = square = total"),
            format!("{sum} Add = sum"),
        ];
        want.sort();
        let want = format!("4 nodes and 3 names would change\n{}", want.join("\n"));
        assert_eq!(text, want);
        // Names work too. Only the node itself and what is above it change.
        let text = devon(&mut store, &["replace", "square", "nine"]).unwrap();
        assert_eq!(
            text,
            format!("1 nodes and 2 names would change\n{product} Mul = square = total")
        );
        let text = devon(&mut store, &["replace", &flag, &flag]).unwrap();
        assert_eq!(text, "1 nodes and 0 names would change");

        let text = error(&mut store, &["replace", &two, &flag]);
        assert_eq!(text, "the types differ: Int and Bool");
        assert_eq!(
            (store.hashes().unwrap(), store.names().unwrap()),
            before,
            "only a preview"
        );
    }

    #[test]
    fn hashes_are_short_in_output_and_any_unique_start_works_in_input() {
        let mut store = Memory::default();
        let mut shorts = vec![];
        for n in 0..40 {
            let json = format!(r#"{{"kind": "Int", "value": {n}}}"#);
            shorts.push(devon(&mut store, &["add-node", &json]).unwrap());
        }
        assert!(shorts.iter().all(|short| short.len() == 8), "{shorts:?}");
        let full = Node::new(Kind::Int(7), []).hash().to_string();
        for start in [
            &full[..],
            &full[..20],
            &full[..8],
            &full[..8].to_uppercase(),
        ] {
            let shown = devon(&mut store, &["show", start]).unwrap();
            assert_eq!(
                shown,
                format!(r#"{{"hash":"{}","kind":"Int","value":7}}"#, shorts[7])
            );
        }

        // 40 hashes and 16 first characters: some start is not unique.
        let first = |short: &String| short[..1].to_string();
        let start = shorts.iter().map(first).find(|start| {
            shorts
                .iter()
                .filter(|short| short.starts_with(start))
                .count()
                > 1
        });
        let start = start.unwrap();
        for command in ["show", "run", "check", "deps", "dependents"] {
            let text = error(&mut store, &[command, &start]);
            assert!(
                text.starts_with(&format!(r#""{start}" is the start of "#)),
                "{text}"
            );
            assert!(text.ends_with("give more characters"), "{text}");
        }
        let json = format!(r#"{{"kind": "Add", "inputs": ["{start}", "{start}"]}}"#);
        assert!(error(&mut store, &["add-node", &json]).ends_with("give more characters"));
        assert_eq!(store.hashes().unwrap().len(), 40);
    }

    #[test]
    fn reindex_builds_the_index_again() {
        let mut store = Memory::default();
        let [two, _, _, product] = square(&mut store);
        let ask = |store: &mut Memory| {
            let deps = devon(store, &["deps", &product, "--depth", "9"]).unwrap();
            (deps, devon(store, &["dependents", &two]).unwrap())
        };
        let before = ask(&mut store);
        store.clear().unwrap();
        assert_ne!(ask(&mut store), before);
        assert_eq!(devon(&mut store, &["reindex"]).unwrap(), "4 nodes");
        assert_eq!(ask(&mut store), before);
    }

    #[test]
    fn show_needs_a_stored_node() {
        let mut store = Memory::default();
        let gone = "ab".repeat(32);
        let text = error(&mut store, &["show", &gone]);
        assert_eq!(
            text,
            format!(r#""{gone}" is not a name or the start of a stored hash"#)
        );
        assert_eq!(
            error(&mut store, &["show", "max"]),
            r#""max" is not a name or the start of a stored hash"#
        );
    }
}
