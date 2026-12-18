//! The `devon` command-line tool.

mod json;

use clap::{Parser, Subcommand};
use devon_core::{Hash, Kind, Node};
use devon_store::{Drevo, GraphIndex, Name, NameStore, NodeStore, Result, save};
use serde_json::json;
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

/// A name or a hash, as the user typed it.
fn resolve(store: &impl NameStore, text: &str) -> Result<Hash> {
    match store.name(text)? {
        Some(name) => Ok(name.hash),
        None => Ok(text
            .parse()
            .map_err(|_| format!("\"{text}\" is not a name or a hash"))?),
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

/// Run one command and give the text to print.
fn run<S: NodeStore + GraphIndex + NameStore>(store: &mut S, command: Command) -> Result<String> {
    match command {
        Command::AddNode { json } => {
            let node = json::to_node(&serde_json::from_str(&json)?, |text| resolve(store, text))?;
            Ok(save(store, &node)?.to_string())
        }
        Command::Name { name, node, params } => {
            let hash = resolve(store, &node)?;
            let count = param_count(store, &stored(store, hash)?)?;
            if !params.is_empty() && count != Some(params.len()) {
                let have = count.map_or("is not a function".into(), |n| format!("has {n}"));
                let given = params.len();
                return Err(format!("{given} parameter names given, but the node {have}").into());
            }
            let text = format!("{name} -> {hash}");
            store.set(Name { name, hash, params })?;
            Ok(text)
        }
        Command::Show { node } => {
            let hash = resolve(store, &node)?;
            let mut json = json::from_node(&stored(store, hash)?, |hash| hash.to_string());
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
        assert_eq!(five, Node::new(Kind::Int(5), []).hash().to_string());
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
            let json = serde_json::from_str(&shown).unwrap();
            let node = json::to_node(&json, |text| Ok(text.parse()?)).unwrap();
            assert_eq!(node.hash().to_string(), hash, "{shown}");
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
                r#""max" is not a name or a hash"#,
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
        assert_eq!(store.name("max").unwrap().unwrap().hash.to_string(), five);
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
                format!("node {gone} is not in the store"),
            ),
            (
                vec!["name", "x", "y"],
                r#""y" is not a name or a hash"#.into(),
            ),
        ];
        for (args, want) in cases {
            assert_eq!(error(&mut store, &args), want);
        }
        assert_eq!(store.names().unwrap(), []);
    }

    #[test]
    fn show_needs_a_stored_node() {
        let mut store = Memory::default();
        let gone = "ab".repeat(32);
        let text = error(&mut store, &["show", &gone]);
        assert_eq!(text, format!("node {gone} is not in the store"));
        assert_eq!(
            error(&mut store, &["show", "max"]),
            r#""max" is not a name or a hash"#
        );
    }
}
