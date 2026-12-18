//! Storage traits with in-memory and drevo versions.
//!
//! Three small roles. The node store is the source of truth. The graph
//! index is built from it and can be built again. The name store keeps
//! labels, which are never part of a hash.

#[cfg(test)]
mod contract;
mod memory;

pub use memory::Memory;

use devon_core::{Hash, Node};

/// Any storage error.
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// Nodes by hash. Nothing is ever changed or deleted.
pub trait NodeStore {
    /// Save a node and return its hash. Saving it again changes nothing.
    fn put(&mut self, node: &Node) -> Result<Hash>;
    fn get(&self, hash: Hash) -> Result<Option<Node>>;
    /// Every stored hash, in any order.
    fn hashes(&self) -> Result<Vec<Hash>>;
}

/// Edges between nodes, in both directions.
pub trait GraphIndex {
    /// Record that `hash` reads from `inputs`. Doing it again changes nothing.
    fn add(&mut self, hash: Hash, inputs: &[Hash]) -> Result<()>;
    /// The nodes that `hash` reads from, in input order.
    fn inputs(&self, hash: Hash) -> Result<Vec<Hash>>;
    /// The nodes that read from `hash`, sorted.
    fn dependents(&self, hash: Hash) -> Result<Vec<Hash>>;
    /// Forget everything, before the index is built again.
    fn clear(&mut self) -> Result<()>;
}

/// A label for a function: its name and the names of its parameters.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Name {
    pub name: String,
    pub hash: Hash,
    pub params: Vec<String>,
}

/// Names by text. A name can move to another hash.
pub trait NameStore {
    /// Set a name, or move it if it exists.
    fn set(&mut self, name: Name) -> Result<()>;
    fn get(&self, name: &str) -> Result<Option<Name>>;
    /// Every name, sorted by text.
    fn all(&self) -> Result<Vec<Name>>;
}
