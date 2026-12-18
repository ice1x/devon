//! What every store must do. Each implementation runs these checks.

use crate::{GraphIndex, Name, NameStore, NodeStore, reindex, save};
use devon_core::{Hash, Kind, Node};

fn int(n: i64) -> Node {
    Node::new(Kind::Int(n), [])
}

pub fn node_store(mut store: impl NodeStore) {
    let one = int(1);
    let hash = store.put(&one).unwrap();
    assert_eq!(hash, one.hash());
    assert_eq!(
        store.put(&one).unwrap(),
        hash,
        "saving twice gives the same hash"
    );
    assert_eq!(store.hashes().unwrap(), [hash], "and it is stored once");

    let add = Node::new(Kind::Add, [hash, hash]);
    let add_hash = store.put(&add).unwrap();
    assert_eq!(store.node(add_hash).unwrap(), Some(add));
    assert_eq!(store.node(hash).unwrap(), Some(one));
    assert_eq!(store.node(int(2).hash()).unwrap(), None);

    let mut all = store.hashes().unwrap();
    all.sort();
    let mut want = [hash, add_hash];
    want.sort();
    assert_eq!(all, want);
}

pub fn graph_index(mut index: impl GraphIndex) {
    let [a, b, c, d] = [1, 2, 3, 4].map(|n| Hash([n; 32]));
    index.add(c, &[b, a]).unwrap();
    index.add(d, &[a, a]).unwrap();
    index.add(c, &[b, a]).unwrap();

    assert_eq!(index.inputs(c).unwrap(), [b, a], "inputs keep their order");
    assert_eq!(
        index.inputs(d).unwrap(),
        [a, a],
        "the same input can be used twice"
    );
    assert_eq!(index.inputs(a).unwrap(), []);
    assert_eq!(index.dependents(a).unwrap(), [c, d], "sorted, each once");
    assert_eq!(index.dependents(b).unwrap(), [c]);
    assert_eq!(index.dependents(d).unwrap(), []);

    index.clear().unwrap();
    assert_eq!(index.inputs(c).unwrap(), []);
    assert_eq!(index.dependents(a).unwrap(), []);
}

pub fn name_store(mut names: impl NameStore) {
    let name = |name: &str, n: i64, params: &[&str]| Name {
        name: name.into(),
        hash: int(n).hash(),
        params: params.iter().map(|p| p.to_string()).collect(),
    };
    assert_eq!(names.name("max").unwrap(), None);

    names.set(name("max", 1, &["a", "b"])).unwrap();
    names.set(name("add", 2, &[])).unwrap();
    assert_eq!(
        names.name("max").unwrap(),
        Some(name("max", 1, &["a", "b"]))
    );

    names.set(name("max", 3, &["x", "y"])).unwrap();
    assert_eq!(
        names.name("max").unwrap(),
        Some(name("max", 3, &["x", "y"])),
        "a name can move"
    );
    assert_eq!(
        names.names().unwrap(),
        [name("add", 2, &[]), name("max", 3, &["x", "y"])],
        "sorted by text"
    );
}

/// A new index built from the node store gives the same answers.
pub fn reindex_gives_the_same_index(mut store: impl NodeStore + GraphIndex) {
    let mut add = |kind, inputs: &[Hash]| save(&mut store, &Node::new(kind, inputs)).unwrap();
    let (two, three) = (add(Kind::Int(2), &[]), add(Kind::Int(3), &[]));
    let sum = add(Kind::Add, &[two, three]);
    let square = add(Kind::Mul, &[sum, sum]);
    let all = [two, three, sum, square];
    let answers = |store: &dyn GraphIndex| {
        let one = |hash| (store.inputs(hash).unwrap(), store.dependents(hash).unwrap());
        all.map(one)
    };
    let before = answers(&store);
    assert_eq!(before[2], (vec![two, three], vec![square]));

    assert_eq!(reindex(&mut store).unwrap(), 4);
    assert_eq!(answers(&store), before);

    // An index that is lost or wrong is repaired.
    store.clear().unwrap();
    store.add(two, &[square]).unwrap();
    assert_eq!(reindex(&mut store).unwrap(), 4);
    assert_eq!(answers(&store), before);
}
