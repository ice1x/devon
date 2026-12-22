//! The stores on drevo, an embedded graph database on disk.
//!
//! A Devon node is a drevo node with the label `Node`. Its `hash` and
//! its canonical `bytes` are hex text, because drevo has no byte type.
//! `kind` and `data` say the same for people and agents that read the
//! graph with Cypher, like drevo-mcp; Devon reads only `bytes`.
//! The graph index is `READS` edges from a node to its inputs. The
//! property `at` is the place of the input. A node with no `bytes` is
//! known to the index only. One version of a record is a drevo node
//! with the label `Record` and the properties `kind`, `key`, `time` and
//! `fields`. A name is a record of the kind `name`.

use crate::{GraphIndex, NodeStore, Record, RecordStore, Result};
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
            ("kind", text(node.kind.name())),
            ("data", text(format!("{:?}", node.kind))),
        ];
        let query =
            "MERGE (n:Node {hash: $hash}) SET n.bytes = $bytes, n.kind = $kind, n.data = $data";
        self.run(query, params)?;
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

fn record(kind: &str, row: &[Value]) -> Result<Record> {
    let [_, Value::Integer(time), Value::List(fields)] = row else {
        return Err(format!("drevo gave {row:?}, not a record").into());
    };
    let fields = (0..fields.len()).map(|i| Ok(column(fields, i)?.to_owned()));
    Ok(Record {
        kind: kind.to_owned(),
        key: column(row, 0)?.to_owned(),
        time: *time,
        fields: fields.collect::<Result<_>>()?,
    })
}

impl RecordStore for Drevo {
    fn append(&mut self, record: &Record) -> Result<()> {
        let params = [
            ("kind", text(&record.kind)),
            ("key", text(&record.key)),
            ("time", Value::Integer(record.time)),
            (
                "fields",
                Value::List(record.fields.iter().map(text).collect()),
            ),
        ];
        let query = "CREATE (:Record {kind: $kind, key: $key, time: $time, fields: $fields})";
        self.run(query, params).map(drop)
    }

    fn versions(&self, kind: &str, key: &str) -> Result<Vec<Record>> {
        let query = "MATCH (r:Record {kind: $kind, key: $key}) \
                     RETURN r.key, r.time, r.fields ORDER BY r.time";
        let rows = self.run(query, [("kind", text(kind)), ("key", text(key))])?;
        rows.iter().map(|row| record(kind, row)).collect()
    }

    fn current(&self, kind: &str) -> Result<Vec<Record>> {
        let query = "MATCH (r:Record {kind: $kind}) \
                     RETURN r.key, r.time, r.fields ORDER BY r.key, r.time";
        let mut current: Vec<Record> = vec![];
        for row in self.run(query, [("kind", text(kind))])? {
            let record = record(kind, &row)?;
            // A later version of the same key takes its place.
            current.pop_if(|last| last.key == record.key);
            current.push(record);
        }
        current.retain(|record| !record.fields.is_empty());
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Name, NameStore, contract, save};
    use devon_core::Kind;
    use tempfile::TempDir;

    /// A new empty folder for one test. It is removed when `TempDir` is dropped.
    fn folder() -> TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn drevo_is_a_node_store() {
        let dir = folder();
        contract::node_store(Drevo::open(dir.path().join("db")).unwrap());
    }

    #[test]
    fn drevo_is_a_graph_index() {
        let dir = folder();
        contract::graph_index(Drevo::open(dir.path().join("db")).unwrap());
    }

    #[test]
    fn a_saved_program_is_a_graph_in_drevo() {
        let dir = folder();
        let mut store = Drevo::open(dir.path().join("db")).unwrap();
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
        let dir = folder();
        let mut store = Drevo::open(dir.path().join("db")).unwrap();
        let [a, b] = [1, 2].map(|n| Hash([n; 32]));
        store.add(a, &[b]).unwrap();
        assert_eq!(store.node(a).unwrap(), None);
        assert_eq!(store.hashes().unwrap(), []);
    }

    #[test]
    fn drevo_can_be_indexed_again() {
        let dir = folder();
        contract::reindex_gives_the_same_index(Drevo::open(dir.path().join("db")).unwrap());
    }

    #[test]
    fn an_agent_can_read_a_node_with_cypher() {
        let dir = folder();
        let mut store = Drevo::open(dir.path().join("db")).unwrap();
        let five = save(&mut store, &Node::new(Kind::Int(5), [])).unwrap();
        let sum = save(&mut store, &Node::new(Kind::Add, [five, five])).unwrap();
        store
            .set(Name {
                name: "ten".into(),
                hash: sum,
                params: vec![],
            })
            .unwrap();
        // The queries of README.md, part "AI context".
        let query = "MATCH (r:Record {kind: 'name', key: $name}) \
                     RETURN r.fields[0] ORDER BY r.time DESC LIMIT 1";
        let rows = store.run(query, [("name", text("ten"))]).unwrap();
        assert_eq!(rows, [[text(sum)]]);
        let query = "MATCH (n:Node {hash: $hash})-[r:READS]->(i:Node) \
                     RETURN r.at, i.kind, i.data, i.hash ORDER BY r.at";
        let rows = store.run(query, [("hash", text(sum))]).unwrap();
        let input = |at| vec![Value::Integer(at), text("Int"), text("Int(5)"), text(five)];
        assert_eq!(rows, [input(0), input(1)]);
        let query =
            "MATCH (u:Node)-[:READS]->(n:Node {hash: $hash}) RETURN DISTINCT u.kind, u.hash";
        let rows = store.run(query, [("hash", text(five))]).unwrap();
        assert_eq!(rows, [[text("Add"), text(sum)]]);
    }

    #[test]
    fn drevo_is_a_record_store() {
        let dir = folder();
        contract::record_store(Drevo::open(dir.path().join("db")).unwrap());
    }

    #[test]
    fn drevo_is_a_name_store() {
        let dir = folder();
        contract::name_store(Drevo::open(dir.path().join("db")).unwrap());
    }

    #[test]
    fn everything_stays_on_disk() {
        let dir = folder();
        let path = dir.path().join("db");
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
        assert_eq!(store.history("ten").unwrap().len(), 1);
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
