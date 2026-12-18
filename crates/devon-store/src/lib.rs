//! Storage traits with in-memory and drevo versions.
//!
//! Three small roles. The node store is the source of truth. The graph
//! index is built from it and can be built again. The name store keeps
//! labels, which are never part of a hash.

#[cfg(test)]
mod contract;
mod drevo;
mod memory;

pub use drevo::Drevo;
pub use memory::Memory;

use devon_core::{Checker, Hash, Kind, Node};

/// Any storage error.
pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// Nodes by hash. Nothing is ever changed or deleted.
pub trait NodeStore {
    /// Save a node and return its hash. Saving it again changes nothing.
    fn put(&mut self, node: &Node) -> Result<Hash>;
    fn node(&self, hash: Hash) -> Result<Option<Node>>;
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
    fn name(&self, name: &str) -> Result<Option<Name>>;
    /// Every name, sorted by text.
    fn names(&self) -> Result<Vec<Name>>;
}

/// Check a node, then store it and add it to the graph index.
///
/// A bad node is rejected and nothing is stored, so stored nodes always
/// type-check. Saving the same node again does nothing.
pub fn save<S: NodeStore + GraphIndex>(store: &mut S, node: &Node) -> Result<Hash> {
    let hash = node.hash();
    if store.node(hash)?.is_some() {
        return Ok(hash);
    }
    // A signature node alone is fine, but it is not a value to check.
    if !matches!(node.kind, Kind::Signature(_)) || !node.inputs.is_empty() {
        let get = |h| match h == hash {
            true => Ok(Some(node.clone())),
            false => store.node(h),
        };
        Checker::new(&get).check_part(hash)?;
    }
    store.put(node)?;
    store.add(hash, &node.inputs)?;
    Ok(hash)
}

/// Throw the graph index away and build it again from the node store.
/// Gives the number of nodes.
pub fn reindex<S: NodeStore + GraphIndex>(store: &mut S) -> Result<usize> {
    store.clear()?;
    let hashes = store.hashes()?;
    for hash in &hashes {
        let node = store.node(*hash)?.ok_or("a listed node is not stored")?;
        store.add(*hash, &node.inputs)?;
    }
    Ok(hashes.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use devon_core::{Problem, Signature, Type, TypeError};

    fn problem(result: Result<Hash>) -> Problem {
        match *result.unwrap_err().downcast::<TypeError>().unwrap() {
            TypeError::Node { problem, .. } => problem,
            other => panic!("{other}"),
        }
    }

    #[test]
    fn a_good_node_is_stored_and_indexed() {
        let mut store = Memory::default();
        let one = save(&mut store, &Node::new(Kind::Int(1), [])).unwrap();
        let add = Node::new(Kind::Add, [one, one]);
        let hash = save(&mut store, &add).unwrap();
        assert_eq!(hash, add.hash());
        assert_eq!(store.node(hash).unwrap(), Some(add.clone()));
        assert_eq!(store.dependents(one).unwrap(), [hash]);
        assert_eq!(
            save(&mut store, &add).unwrap(),
            hash,
            "saving again is fine"
        );
        assert_eq!(store.hashes().unwrap().len(), 2);
    }

    #[test]
    fn a_bad_node_is_rejected_and_not_stored() {
        let mut store = Memory::default();
        let one = save(&mut store, &Node::new(Kind::Int(1), [])).unwrap();
        let flag = save(&mut store, &Node::new(Kind::Less, [one, one])).unwrap();

        let bad = Node::new(Kind::Add, [one, flag]);
        let want = Problem::Input {
            index: 1,
            want: Type::Int,
            got: Type::Bool,
        };
        assert_eq!(problem(save(&mut store, &bad)), want);
        assert_eq!(store.node(bad.hash()).unwrap(), None);
        assert_eq!(store.dependents(flag).unwrap(), []);

        let gone = Node::new(Kind::Int(9), []).hash();
        let error = save(&mut store, &Node::new(Kind::Add, [one, gone])).unwrap_err();
        assert_eq!(error.downcast_ref(), Some(&TypeError::Missing(gone)));
    }

    #[test]
    fn a_function_is_checked_against_its_signature_on_save() {
        let mut store = Memory::default();
        let signature = |result| {
            let params = vec![Type::Int];
            Node::new(Kind::Signature(Signature { params, result }), [])
        };
        let int = save(&mut store, &signature(Type::Int)).unwrap();
        let bool = save(&mut store, &signature(Type::Bool)).unwrap();
        // A parameter can be saved before the function around it exists.
        let (depth, index, ty) = (0, 0, Type::Int);
        let param = save(&mut store, &Node::new(Kind::Param { depth, index, ty }, [])).unwrap();

        assert!(save(&mut store, &Node::new(Kind::Fn, [int, param])).is_ok());
        let want = Problem::Input {
            index: 1,
            want: Type::Bool,
            got: Type::Int,
        };
        assert_eq!(
            problem(save(&mut store, &Node::new(Kind::Fn, [bool, param]))),
            want
        );

        let with_input = Node::new(signature(Type::Int).kind, [param]);
        let want = Problem::Inputs { want: 0, got: 1 };
        assert_eq!(problem(save(&mut store, &with_input)), want);
    }
}
