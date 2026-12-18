//! All three stores in memory, for tests.

use crate::{GraphIndex, NodeStore, Record, RecordStore, Result};
use devon_core::{Hash, Node};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
pub struct Memory {
    nodes: HashMap<Hash, Vec<u8>>,
    inputs: HashMap<Hash, Vec<Hash>>,
    dependents: HashMap<Hash, BTreeSet<Hash>>,
    records: Vec<Record>,
}

impl NodeStore for Memory {
    fn put(&mut self, node: &Node) -> Result<Hash> {
        let hash = node.hash();
        self.nodes.entry(hash).or_insert_with(|| node.to_bytes());
        Ok(hash)
    }

    fn node(&self, hash: Hash) -> Result<Option<Node>> {
        Ok(self
            .nodes
            .get(&hash)
            .map(|b| Node::from_bytes(b))
            .transpose()?)
    }

    fn hashes(&self) -> Result<Vec<Hash>> {
        Ok(self.nodes.keys().copied().collect())
    }
}

impl GraphIndex for Memory {
    fn add(&mut self, hash: Hash, inputs: &[Hash]) -> Result<()> {
        for input in inputs {
            self.dependents.entry(*input).or_default().insert(hash);
        }
        self.inputs.insert(hash, inputs.to_vec());
        Ok(())
    }

    fn inputs(&self, hash: Hash) -> Result<Vec<Hash>> {
        Ok(self.inputs.get(&hash).cloned().unwrap_or_default())
    }

    fn dependents(&self, hash: Hash) -> Result<Vec<Hash>> {
        Ok(self
            .dependents
            .get(&hash)
            .into_iter()
            .flatten()
            .copied()
            .collect())
    }

    fn clear(&mut self) -> Result<()> {
        self.inputs.clear();
        self.dependents.clear();
        Ok(())
    }
}

impl RecordStore for Memory {
    fn append(&mut self, record: &Record) -> Result<()> {
        self.records.push(record.clone());
        Ok(())
    }

    fn versions(&self, kind: &str, key: &str) -> Result<Vec<Record>> {
        let of_key = |record: &&Record| record.kind == kind && record.key == key;
        let mut versions: Vec<_> = self.records.iter().filter(of_key).cloned().collect();
        versions.sort_by_key(|record| record.time);
        Ok(versions)
    }

    fn current(&self, kind: &str) -> Result<Vec<Record>> {
        let mut newest = BTreeMap::new();
        for record in self.records.iter().filter(|record| record.kind == kind) {
            let kept = newest.entry(&record.key).or_insert(record);
            if kept.time < record.time {
                *kept = record;
            }
        }
        let live = newest
            .into_values()
            .filter(|record| !record.fields.is_empty());
        Ok(live.cloned().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::Memory;
    use crate::contract;

    #[test]
    fn memory_is_a_node_store() {
        contract::node_store(Memory::default());
    }

    #[test]
    fn memory_is_a_graph_index() {
        contract::graph_index(Memory::default());
    }

    #[test]
    fn memory_can_be_indexed_again() {
        contract::reindex_gives_the_same_index(Memory::default());
    }

    #[test]
    fn memory_is_a_record_store() {
        contract::record_store(Memory::default());
    }

    #[test]
    fn memory_is_a_name_store() {
        contract::name_store(Memory::default());
    }
}
