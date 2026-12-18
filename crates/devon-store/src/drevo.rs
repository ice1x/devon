//! The stores on drevo, an embedded graph database on disk.
//!
//! A Devon node is a drevo node with the label `Node`. Its `hash` and
//! its canonical `bytes` are hex text, because drevo has no byte type.

use crate::{NodeStore, Result};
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
            "MATCH (n:Node {hash: $hash}) RETURN n.bytes",
            [("hash", text(hash))],
        )?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(Node::from_bytes(&from_hex(column(row, 0)?)?)?))
    }

    fn hashes(&self) -> Result<Vec<Hash>> {
        let rows = self.run("MATCH (n:Node) RETURN n.hash ORDER BY n.hash", [])?;
        rows.iter()
            .map(|row| Ok(column(row, 0)?.parse()?))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract;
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
    fn nodes_stay_on_disk() {
        let path = folder("on-disk").join("db");
        let five = Node::new(Kind::Int(5), []);
        let sum = Node::new(Kind::Add, [five.hash(), five.hash()]);
        {
            let mut store = Drevo::open(&path).unwrap();
            store.put(&five).unwrap();
            store.put(&sum).unwrap();
        }
        let store = Drevo::open(&path).unwrap();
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
