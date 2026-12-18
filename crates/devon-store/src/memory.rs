//! All three stores in memory, for tests.

use crate::{GraphIndex, Name, NameStore, NodeStore, Result};
use devon_core::{Hash, Node};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
pub struct Memory {
    nodes: HashMap<Hash, Vec<u8>>,
    inputs: HashMap<Hash, Vec<Hash>>,
    dependents: HashMap<Hash, BTreeSet<Hash>>,
    names: BTreeMap<String, Name>,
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

impl NameStore for Memory {
    fn set(&mut self, name: Name) -> Result<()> {
        self.names.insert(name.name.clone(), name);
        Ok(())
    }

    fn name(&self, name: &str) -> Result<Option<Name>> {
        Ok(self.names.get(name).cloned())
    }

    fn names(&self) -> Result<Vec<Name>> {
        Ok(self.names.values().cloned().collect())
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
    fn memory_is_a_name_store() {
        contract::name_store(Memory::default());
    }
}
