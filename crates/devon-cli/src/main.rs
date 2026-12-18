//! The `devon` command-line tool.

mod json;

use clap::{Parser, Subcommand};
use devon_core::Hash;
use devon_store::{Drevo, GraphIndex, NameStore, NodeStore, Result, save};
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

/// Run one command and give the text to print.
fn run<S: NodeStore + GraphIndex + NameStore>(store: &mut S, command: Command) -> Result<String> {
    match command {
        Command::AddNode { json } => {
            let node = json::to_node(&serde_json::from_str(&json)?, |text| resolve(store, text))?;
            Ok(save(store, &node)?.to_string())
        }
        Command::Show { node } => {
            let hash = resolve(store, &node)?;
            let node = store
                .node(hash)?
                .ok_or_else(|| format!("node {hash} is not in the store"))?;
            Ok(json::from_node(&node, |hash| hash.to_string()).to_string())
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
    use devon_core::{Kind, Node};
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

    #[test]
    fn show_needs_a_stored_node() {
        let mut store = Memory::default();
        let gone = Node::new(Kind::Int(9), []).hash();
        let text = error(&mut store, &["show", &gone.to_string()]);
        assert_eq!(text, format!("node {gone} is not in the store"));
        assert_eq!(
            error(&mut store, &["show", "max"]),
            r#""max" is not a name or a hash"#
        );
    }
}
