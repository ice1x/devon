//! A store whose new records wait until `commit`.

use crate::{GraphIndex, NodeStore, Record, RecordStore, Result};
use devon_core::{Hash, Node};
use std::collections::BTreeMap;

/// Reads see the records that wait. Nodes go to the store at once: they
/// are never changed, and a node without a name does nothing.
pub struct Draft<'a, S> {
    store: &'a mut S,
    records: Vec<Record>,
}

impl<'a, S: RecordStore> Draft<'a, S> {
    pub fn new(store: &'a mut S) -> Self {
        let records = vec![];
        Draft { store, records }
    }

    /// Write the records to the store. A dropped draft writes nothing.
    pub fn commit(self) -> Result<()> {
        self.records
            .iter()
            .try_for_each(|record| self.store.append(record))
    }
}

impl<S: NodeStore> NodeStore for Draft<'_, S> {
    fn put(&mut self, node: &Node) -> Result<Hash> {
        self.store.put(node)
    }

    fn node(&self, hash: Hash) -> Result<Option<Node>> {
        self.store.node(hash)
    }

    fn hashes(&self) -> Result<Vec<Hash>> {
        self.store.hashes()
    }
}

impl<S: GraphIndex> GraphIndex for Draft<'_, S> {
    fn add(&mut self, hash: Hash, inputs: &[Hash]) -> Result<()> {
        self.store.add(hash, inputs)
    }

    fn inputs(&self, hash: Hash) -> Result<Vec<Hash>> {
        self.store.inputs(hash)
    }

    fn dependents(&self, hash: Hash) -> Result<Vec<Hash>> {
        self.store.dependents(hash)
    }

    fn clear(&mut self) -> Result<()> {
        self.store.clear()
    }
}

impl<S: RecordStore> RecordStore for Draft<'_, S> {
    fn append(&mut self, record: &Record) -> Result<()> {
        self.records.push(record.clone());
        Ok(())
    }

    fn versions(&self, kind: &str, key: &str) -> Result<Vec<Record>> {
        let mut versions = self.store.versions(kind, key)?;
        let of_key = |record: &&Record| record.kind == kind && record.key == key;
        versions.extend(self.records.iter().filter(of_key).cloned());
        versions.sort_by_key(|record| record.time);
        Ok(versions)
    }

    fn current(&self, kind: &str) -> Result<Vec<Record>> {
        let saved = self.store.current(kind)?.into_iter();
        let waiting = self.records.iter().filter(|record| record.kind == kind);
        let mut newest: BTreeMap<String, Record> = BTreeMap::new();
        for record in saved.chain(waiting.cloned()) {
            let last = newest.get(&record.key);
            if last.is_none_or(|last| last.time < record.time) {
                newest.insert(record.key.clone(), record);
            }
        }
        let live = newest
            .into_values()
            .filter(|record| !record.fields.is_empty());
        Ok(live.collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Memory, contract};

    #[test]
    fn a_draft_is_a_store() {
        contract::record_store(Draft::new(&mut Memory::default()));
        contract::name_store(Draft::new(&mut Memory::default()));
        contract::node_store(Draft::new(&mut Memory::default()));
        contract::graph_index(Draft::new(&mut Memory::default()));
    }

    #[test]
    fn records_wait_for_commit() {
        let mut store = Memory::default();
        let fields = |text: &str| vec![text.to_string()];
        store.write("review", "a", fields("old")).unwrap();
        let mut draft = Draft::new(&mut store);
        draft.write("review", "a", fields("new")).unwrap();
        assert_eq!(draft.current("review").unwrap()[0].fields, ["new"]);
        assert_eq!(draft.versions("review", "a").unwrap().len(), 2);
        drop(draft);
        assert_eq!(store.current("review").unwrap()[0].fields, ["old"]);

        let mut draft = Draft::new(&mut store);
        draft.write("review", "a", vec![]).unwrap();
        assert_eq!(draft.current("review").unwrap(), []);
        draft.commit().unwrap();
        assert_eq!(store.current("review").unwrap(), []);
        assert_eq!(store.versions("review", "a").unwrap().len(), 2);
    }
}
