//! The stores on drevo, an embedded graph database on disk.
//!
//! A Devon node is a drevo node with the label `Node`. Its `hash` and
//! its canonical `bytes` are hex text, because drevo has no byte type.
//! The graph index is `READS` edges from a node to its inputs. The
//! property `at` is the place of the input. A node with no `bytes` is
//! known to the index only. A name is a drevo node with the label
//! `Name` and the properties `name`, `hash` and `params`.

use crate::{GraphIndex, Name, NameStore, NodeStore, Result};
use devon_core::{Hash, Node};
use drevo::cypher::{executor::Value, parser::parse};
use drevo::native_service::NativeService;
use std::{fmt::Write, path::Path};

pub struct Drevo(NativeService);

impl Drevo {
    /// Open the store at `path`, or make a new one there.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(folder) = path.as_ref().parent() {
            std::fs::create_dir_all(folder)?;
        }
        Ok(Self(NativeService::open(path)?))
    }

    /// Run one query and give its rows.
    fn run<const N: usize>(
        &self,
        query: &str,
        params: [(&str, Value); N],
    ) -> Result<Vec<Vec<Value>>> {
        let params = params
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value));
        Ok(self.0.execute(&parse(query)?, params.collect())?.rows)
    }
}

fn text(value: impl ToString) -> Value {
    Value::String(value.to_string())
}

/// The text in column `index` of a row.
fn column(row: &[Value], index: usize) -> Result<&str> {
    match row.get(index) {
        Some(Value::String(text)) => Ok(text),
        other => Err(format!("drevo gave {other:?}, not text").into()),
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

fn from_hex(hex: &str) -> Result<Vec<u8>> {
    let pairs = (0..hex.len()).step_by(2);
    let bytes = pairs.map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok());
    Ok(bytes
        .collect::<Option<_>>()
        .ok_or("stored bytes are not hex")?)
}

impl NodeStore for Drevo {
    fn put(&mut self, node: &Node) -> Result<Hash> {
        let hash = node.hash();
        let params = [
            ("hash", text(hash)),
            ("bytes", text(to_hex(&node.to_bytes()))),
        ];
        self.run("MERGE (n:Node {hash: $hash}) SET n.bytes = $bytes", params)?;
        Ok(hash)
    }

    fn node(&self, hash: Hash) -> Result<Option<Node>> {
        let rows = self.run(
            "MATCH (n:Node {hash: $hash}) WHERE n.bytes IS NOT NULL RETURN n.bytes",
            [("hash", text(hash))],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(Node::from_bytes(&from_hex(column(row, 0)?)?)?))
    }

    fn hashes(&self) -> Result<Vec<Hash>> {
        let rows = self.run(
            "MATCH (n:Node) WHERE n.bytes IS NOT NULL RETURN n.hash ORDER BY n.hash",
            [],
        )?;
        rows.iter()
            .map(|row| Ok(column(row, 0)?.parse()?))
            .collect()
    }
}

impl Drevo {
    /// Run a query that gives one hash in each row.
    fn hashes_of(&self, query: &str, hash: Hash) -> Result<Vec<Hash>> {
        let rows = self.run(query, [("hash", text(hash))])?;
        rows.iter()
            .map(|row| Ok(column(row, 0)?.parse()?))
            .collect()
    }
}

impl GraphIndex for Drevo {
    fn add(&mut self, hash: Hash, inputs: &[Hash]) -> Result<()> {
        for (at, input) in inputs.iter().enumerate() {
            let params = [
                ("from", text(hash)),
                ("to", text(input)),
                ("at", Value::Integer(at as i64)),
            ];
            self.run(
                "MERGE (a:Node {hash: $from}) MERGE (b:Node {hash: $to}) \
                 MERGE (a)-[:READS {at: $at}]->(b)",
                params,
            )?;
        }
        Ok(())
    }

    fn inputs(&self, hash: Hash) -> Result<Vec<Hash>> {
        let query = "MATCH (:Node {hash: $hash})-[r:READS]->(b) RETURN b.hash ORDER BY r.at";
        self.hashes_of(query, hash)
    }

    fn dependents(&self, hash: Hash) -> Result<Vec<Hash>> {
        let query =
            "MATCH (a)-[:READS]->(:Node {hash: $hash}) RETURN DISTINCT a.hash ORDER BY a.hash";
        self.hashes_of(query, hash)
    }

    fn clear(&mut self) -> Result<()> {
        self.run("MATCH ()-[r:READS]->() DELETE r", []).map(drop)
    }
}

const NAME: &str = "MATCH (n:Name {name: $name}) RETURN n.name, n.hash, n.params";
const NAMES: &str = "MATCH (n:Name) RETURN n.name, n.hash, n.params ORDER BY n.name";

fn name(row: &[Value]) -> Result<Name> {
    let Some(Value::List(params)) = row.get(2) else {
        return Err("drevo gave a name without a parameter list".into());
    };
    let params = (0..params.len()).map(|i| Ok(column(params, i)?.to_owned()));
    Ok(Name {
        name: column(row, 0)?.to_owned(),
        hash: column(row, 1)?.parse()?,
        params: params.collect::<Result<_>>()?,
    })
}

impl NameStore for Drevo {
    fn set(&mut self, name: Name) -> Result<()> {
        let names = Value::List(name.params.iter().map(text).collect());
        let params = [
            ("name", text(name.name)),
            ("hash", text(name.hash)),
            ("params", names),
        ];
        let query = "MERGE (n:Name {name: $name}) SET n.hash = $hash, n.params = $params";
        self.run(query, params).map(drop)
    }

    fn name(&self, label: &str) -> Result<Option<Name>> {
        let rows = self.run(NAME, [("name", text(label))])?;
        rows.first().map(|row| name(row)).transpose()
    }

    fn names(&self) -> Result<Vec<Name>> {
        self.run(NAMES, [])?.iter().map(|row| name(row)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{contract, save};
    use devon_core::Kind;
    use std::path::PathBuf;

    /// A new empty folder for one test.
    fn folder(test: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("devon-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn drevo_is_a_node_store() {
        contract::node_store(Drevo::open(folder("node-store").join("db")).unwrap());
    }

    #[test]
    fn drevo_is_a_graph_index() {
        contract::graph_index(Drevo::open(folder("graph-index").join("db")).unwrap());
    }

    #[test]
    fn a_saved_program_is_a_graph_in_drevo() {
        let mut store = Drevo::open(folder("saved").join("db")).unwrap();
        let mut add = |kind, inputs: &[Hash]| save(&mut store, &Node::new(kind, inputs)).unwrap();
        let (two, three) = (add(Kind::Int(2), &[]), add(Kind::Int(3), &[]));
        let sum = add(Kind::Add, &[two, three]);
        let product = add(Kind::Mul, &[sum, two]);

        assert_eq!(store.inputs(product).unwrap(), [sum, two]);
        let mut both = [sum, product];
        both.sort();
        assert_eq!(store.dependents(two).unwrap(), both);
        assert_eq!(store.hashes().unwrap().len(), 4);

        // The index can be thrown away; the nodes stay.
        store.clear().unwrap();
        assert_eq!(store.dependents(two).unwrap(), []);
        assert_eq!(store.hashes().unwrap().len(), 4);
        assert!(store.node(product).unwrap().is_some());
    }

    #[test]
    fn a_hash_only_the_index_knows_is_not_a_stored_node() {
        let mut store = Drevo::open(folder("index-only").join("db")).unwrap();
        let [a, b] = [1, 2].map(|n| Hash([n; 32]));
        store.add(a, &[b]).unwrap();
        assert_eq!(store.node(a).unwrap(), None);
        assert_eq!(store.hashes().unwrap(), []);
    }

    #[test]
    fn drevo_can_be_indexed_again() {
        contract::reindex_gives_the_same_index(Drevo::open(folder("reindex").join("db")).unwrap());
    }

    #[test]
    fn drevo_is_a_name_store() {
        contract::name_store(Drevo::open(folder("name-store").join("db")).unwrap());
    }

    #[test]
    fn everything_stays_on_disk() {
        let path = folder("on-disk").join("db");
        let five = Node::new(Kind::Int(5), []);
        let sum = Node::new(Kind::Add, [five.hash(), five.hash()]);
        let name = |hash| Name {
            name: "ten".into(),
            hash,
            params: vec![],
        };
        {
            let mut store = Drevo::open(&path).unwrap();
            save(&mut store, &five).unwrap();
            save(&mut store, &sum).unwrap();
            store.set(name(sum.hash())).unwrap();
        }
        let store = Drevo::open(&path).unwrap();
        assert_eq!(store.name("ten").unwrap(), Some(name(sum.hash())));
        assert_eq!(store.inputs(sum.hash()).unwrap(), [five.hash(); 2]);
        assert_eq!(store.node(sum.hash()).unwrap(), Some(sum));
        assert_eq!(store.hashes().unwrap().len(), 2);
    }

    #[test]
    fn hex_goes_both_ways() {
        let bytes = [0, 1, 0x7f, 0xff];
        assert_eq!(to_hex(&bytes), "00017fff");
        assert_eq!(from_hex("00017fff").unwrap(), bytes);
        for bad in ["0", "zz", "0g", "é"] {
            assert!(from_hex(bad).is_err(), "{bad}");
        }
    }
}
