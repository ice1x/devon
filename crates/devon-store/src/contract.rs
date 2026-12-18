//! What every store must do. Each implementation runs these checks.

use crate::{GraphIndex, Name, NameStore, NodeStore, Record, RecordStore, reindex, save};
use devon_core::{Hash, Kind, Node};
use std::time::{SystemTime, UNIX_EPOCH};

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

    // The old place of a name stays in its history.
    names.set(name("max", 3, &["x", "y"])).unwrap();
    let history = names.history("max").unwrap();
    let places: Vec<_> = history.iter().map(|(_, name)| name.clone()).collect();
    assert_eq!(
        places,
        [name("max", 1, &["a", "b"]), name("max", 3, &["x", "y"])]
    );
    assert!(
        history[0].0 < history[1].0,
        "a later version has a later time"
    );
    assert_eq!(names.history("min").unwrap(), []);
}

pub fn record_store(mut records: impl RecordStore) {
    let fields = |fields: &[&str]| {
        fields
            .iter()
            .map(|field| field.to_string())
            .collect::<Vec<_>>()
    };
    let version = |kind: &str, key: &str, time, of: &[&str]| Record {
        kind: kind.into(),
        key: key.into(),
        time,
        fields: fields(of),
    };
    assert_eq!(records.versions("review", "a").unwrap(), []);
    assert_eq!(records.current("review").unwrap(), []);

    // `append` keeps a version as it is, in any order of time.
    for record in [
        version("review", "b", 30, &["ok"]),
        version("review", "a", 20, &["good", "é \"x\""]),
        version("review", "a", 10, &["new"]),
        version("name", "a", 5, &["other kind"]),
    ] {
        records.append(&record).unwrap();
    }
    let a = [
        version("review", "a", 10, &["new"]),
        version("review", "a", 20, &["good", "é \"x\""]),
    ];
    assert_eq!(records.versions("review", "a").unwrap(), a);
    let current = [a[1].clone(), version("review", "b", 30, &["ok"])];
    assert_eq!(
        records.current("review").unwrap(),
        current,
        "the newest of each key, by key"
    );

    // `write` adds a version with a time after the last one.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    records
        .append(&version("review", "c", now + 60_000, &["from the future"]))
        .unwrap();
    records.write("review", "c", fields(&["now"])).unwrap();
    records.write("review", "c", fields(&["now"])).unwrap();
    let c = records.versions("review", "c").unwrap();
    assert_eq!(c.len(), 2, "the same fields again add nothing");
    assert_eq!((c[1].time, &c[1].fields), (now + 60_001, &fields(&["now"])));
    records.write("review", "d", fields(&["first"])).unwrap();
    let d = records.versions("review", "d").unwrap();
    assert!((now..now + 60_000).contains(&d[0].time), "{d:?}");

    // No fields: the record is removed, but its history stays.
    records.write("review", "a", vec![]).unwrap();
    records.write("review", "never", vec![]).unwrap();
    let keys: Vec<_> = records
        .current("review")
        .unwrap()
        .into_iter()
        .map(|record| record.key)
        .collect();
    assert_eq!(keys, ["b", "c", "d"]);
    assert_eq!(records.versions("review", "a").unwrap().len(), 3);
    assert_eq!(records.versions("review", "never").unwrap(), []);
    records.write("review", "a", fields(&["back"])).unwrap();
    assert_eq!(records.current("review").unwrap()[0].fields, ["back"]);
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
