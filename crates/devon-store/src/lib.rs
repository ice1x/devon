//! Storage traits with in-memory and drevo versions.
//!
//! Three small roles. The node store is the source of truth. The graph
//! index is built from it and can be built again. The record store
//! keeps what changes over time, with full history: names first of all,
//! which are never part of a hash.

#[cfg(test)]
mod contract;
mod draft;
mod drevo;
mod memory;

pub use draft::Draft;
pub use drevo::Drevo;
pub use memory::Memory;

use devon_core::{Checker, Hash, Node};
use std::time::{SystemTime, UNIX_EPOCH};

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

/// One version of a record: a thing that changes over time, like a
/// name. Nothing is changed or deleted: a write adds a version, and the
/// newest version of a key is the current one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Record {
    pub kind: String,
    pub key: String,
    /// Milliseconds from 1970, UTC.
    pub time: i64,
    /// No fields: the record was removed.
    pub fields: Vec<String>,
}

/// Records by kind and key, with every version.
///
/// This is the place of rhizodat in the design. Its Rust API cannot do
/// this yet (ice1x/rhizodat#146), so the records live next to the nodes.
pub trait RecordStore {
    /// Add a version as it is.
    fn append(&mut self, record: &Record) -> Result<()>;
    /// Every version of one key, oldest first.
    fn versions(&self, kind: &str, key: &str) -> Result<Vec<Record>>;
    /// The newest version of every key of a kind, sorted by key.
    /// Removed records are not in it.
    fn current(&self, kind: &str) -> Result<Vec<Record>>;

    /// Write the fields of a key as a new version, later than every
    /// older one. Writing the current fields again does nothing.
    fn write(&mut self, kind: &str, key: &str, fields: Vec<String>) -> Result<()> {
        let last = self.versions(kind, key)?.pop();
        if last
            .as_ref()
            .map_or(fields.is_empty(), |last| last.fields == fields)
        {
            return Ok(());
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
        let time = last.map_or(now, |last| now.max(last.time + 1));
        let (kind, key) = (kind.to_owned(), key.to_owned());
        self.append(&Record {
            kind,
            key,
            time,
            fields,
        })
    }
}

/// Names by text. A name can move to another hash; the old places stay
/// in its history.
pub trait NameStore {
    /// Set a name, or move it if it exists.
    fn set(&mut self, name: Name) -> Result<()>;
    fn name(&self, name: &str) -> Result<Option<Name>>;
    /// Every name, sorted by text.
    fn names(&self) -> Result<Vec<Name>>;
    /// Every place a name had, oldest first, with the time it got it.
    fn history(&self, name: &str) -> Result<Vec<(i64, Name)>>;
}

/// The kind of a name record. Its fields: the hash, then the
/// parameter names.
const NAME: &str = "name";

fn to_name(record: Record) -> Result<(i64, Name)> {
    let mut fields = record.fields.into_iter();
    let hash = fields.next().ok_or("a name record has no hash")?.parse()?;
    let (name, params) = (record.key, fields.collect());
    Ok((record.time, Name { name, hash, params }))
}

/// Names are records.
impl<S: RecordStore> NameStore for S {
    fn set(&mut self, name: Name) -> Result<()> {
        let fields = std::iter::once(name.hash.to_string()).chain(name.params);
        self.write(NAME, &name.name, fields.collect())
    }

    fn name(&self, name: &str) -> Result<Option<Name>> {
        Ok(self.history(name)?.pop().map(|(_, name)| name))
    }

    fn names(&self) -> Result<Vec<Name>> {
        let names = self.current(NAME)?.into_iter().map(to_name);
        names.map(|name| Ok(name?.1)).collect()
    }

    fn history(&self, name: &str) -> Result<Vec<(i64, Name)>> {
        self.versions(NAME, name)?
            .into_iter()
            .map(to_name)
            .collect()
    }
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
    let get = |h| match h == hash {
        true => Ok(Some(node.clone())),
        false => store.node(h),
    };
    Checker::new(&get).check_node(hash)?;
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
    use devon_core::{Kind, Problem, Signature, Type, TypeError};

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
