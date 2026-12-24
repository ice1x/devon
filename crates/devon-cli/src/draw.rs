//! Functions as draw.io diagrams.

use crate::short::Hashes;
use crate::{line, stored};
use devon_core::{Hash, Kind};
use devon_store::{NameStore, NodeStore, Result};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A draw.io file of the function `root`, one row for each step down. A
/// named function inside is one box when it is `depth` names down. Cell
/// ids are full hashes, so a new export keeps them. With an `old`
/// function, the nodes it does not have are colored: a changed node and
/// every node above it, as each has a new hash.
pub fn draw(
    store: &(impl NodeStore + NameStore),
    known: &Hashes,
    root: Hash,
    depth: u32,
    old: Option<Hash>,
) -> Result<String> {
    let named: HashSet<Hash> = store.names()?.iter().map(|name| name.hash).collect();
    let before = old.map(|old| below(store, old)).transpose()?;
    let mut placed = HashMap::new();
    let (mut cells, mut edges) = (vec![], vec![]);
    let mut row = vec![(root, depth)];
    for y in 0.. {
        if row.is_empty() {
            break;
        }
        let mut below = vec![];
        for (hash, left) in row {
            let node = stored(store, hash)?;
            if placed.contains_key(&hash) || matches!(node.kind, Kind::Signature(_)) {
                continue;
            }
            let x = placed.iter().filter(|(_, at)| **at == y).count();
            placed.insert(hash, y);
            let name = hash != root && named.contains(&hash);
            let folded = name && left == 0;
            let shape = match node.kind {
                _ if folded => "shape=process;",
                Kind::If | Kind::Switch => "rhombus;",
                Kind::Param { .. } => "ellipse;",
                _ => "rounded=1;",
            };
            let changed = before
                .as_ref()
                .is_some_and(|before| !before.contains(&hash));
            let shape = &format!("{}{shape}", if changed { "fillColor=#ffe6cc;" } else { "" });
            // The line without the short hash in front.
            let line = line(store, known, hash)?;
            let label = line.split_once(' ').map_or(&*line, |(_, rest)| rest);
            cells.push(vertex(&hash.to_string(), label, shape, (x, y)));
            if folded {
                continue;
            }
            let many = node.inputs.len() > 1;
            for (at, input) in node.inputs.iter().enumerate() {
                edges.push((
                    *input,
                    hash,
                    if many { at.to_string() } else { String::new() },
                ));
                below.push((*input, left - u32::from(name)));
            }
        }
        row = below;
    }
    for (from, to, at) in edges.iter().filter(|(from, ..)| placed.contains_key(from)) {
        cells.push(edge(*from, *to, at));
    }
    Ok(file(&cells))
}

/// One box for each group of named functions that read each other.
pub fn systems(store: &(impl NodeStore + NameStore)) -> Result<String> {
    let (labels, groups, _) = graph(store)?;
    let mut cells = vec![];
    for (place, group) in groups.iter().enumerate() {
        let mut names: Vec<_> = group.iter().map(|hash| &*labels[hash]).collect();
        names.sort();
        let id = group.iter().min().ok_or("a group is never empty")?;
        cells.push(vertex(&id.to_string(), &names.join(", "), "", grid(place)));
    }
    Ok(file(&cells))
}

/// The functions of the group of `member`, with an arrow from each one
/// to each one that reads it.
pub fn system(store: &(impl NodeStore + NameStore), member: Hash) -> Result<String> {
    let (labels, groups, reads) = graph(store)?;
    let group = groups.iter().find(|group| group.contains(&member));
    let group = group.ok_or(format!("{member} has no name"))?;
    let mut cells = vec![];
    for (place, hash) in group.iter().enumerate() {
        cells.push(vertex(&hash.to_string(), &labels[hash], "", grid(place)));
    }
    for (user, used) in group
        .iter()
        .flat_map(|user| reads[user].iter().map(move |used| (user, used)))
    {
        cells.push(edge(*used, *user, ""));
    }
    Ok(file(&cells))
}

/// The names of each named node, the groups that read each other (the
/// parts of the graph of named nodes, if arrows had no direction), and
/// the named nodes that each one reads.
type Graph = (
    BTreeMap<Hash, String>,
    Vec<BTreeSet<Hash>>,
    BTreeMap<Hash, BTreeSet<Hash>>,
);

fn graph(store: &(impl NodeStore + NameStore)) -> Result<Graph> {
    let mut labels: BTreeMap<Hash, String> = BTreeMap::new();
    for name in store.names()? {
        let label = labels.entry(name.hash).or_default();
        if !label.is_empty() {
            *label += " = ";
        }
        *label += &name.name;
    }
    let mut reads = BTreeMap::new();
    let mut near: BTreeMap<Hash, BTreeSet<Hash>> = BTreeMap::new();
    for function in labels.keys() {
        let used = named_inputs(store, &labels, *function)?;
        for other in &used {
            near.entry(*function).or_default().insert(*other);
            near.entry(*other).or_default().insert(*function);
        }
        reads.insert(*function, used);
    }
    let mut groups: Vec<BTreeSet<Hash>> = vec![];
    for start in labels.keys() {
        if groups.iter().any(|group| group.contains(start)) {
            continue;
        }
        let (mut group, mut todo) = (BTreeSet::new(), vec![*start]);
        while let Some(hash) = todo.pop() {
            if group.insert(hash) {
                todo.extend(near.get(&hash).into_iter().flatten());
            }
        }
        groups.push(group);
    }
    Ok((labels, groups, reads))
}

/// The named nodes that `function` reads, through nodes without a name.
fn named_inputs(
    store: &impl NodeStore,
    labels: &BTreeMap<Hash, String>,
    function: Hash,
) -> Result<BTreeSet<Hash>> {
    let (mut found, mut seen) = (BTreeSet::new(), HashSet::new());
    let mut todo = stored(store, function)?.inputs;
    while let Some(hash) = todo.pop() {
        if !seen.insert(hash) || hash == function {
            continue;
        }
        if labels.contains_key(&hash) {
            found.insert(hash);
        } else {
            todo.extend(stored(store, hash)?.inputs);
        }
    }
    Ok(found)
}

/// `hash` and every node it reads, also through other nodes.
fn below(store: &impl NodeStore, hash: Hash) -> Result<HashSet<Hash>> {
    let (mut seen, mut todo) = (HashSet::new(), vec![hash]);
    while let Some(hash) = todo.pop() {
        if seen.insert(hash) {
            todo.extend(stored(store, hash)?.inputs);
        }
    }
    Ok(seen)
}

/// Four boxes in a row.
fn grid(place: usize) -> (usize, usize) {
    (place % 4, place / 4)
}

fn vertex(id: &str, label: &str, shape: &str, (x, y): (usize, usize)) -> String {
    format!(
        r#"<mxCell id="{id}" value="{}" style="{shape}whiteSpace=wrap;" vertex="1" parent="1"><mxGeometry x="{}" y="{}" width="160" height="60" as="geometry"/></mxCell>"#,
        escape(label),
        x * 200,
        y * 120
    )
}

/// Data goes from `from` to the node `to` that reads it.
fn edge(from: Hash, to: Hash, label: &str) -> String {
    format!(
        r#"<mxCell id="{from}-{to}-{label}" value="{label}" style="endArrow=classic;" edge="1" parent="1" source="{from}" target="{to}"><mxGeometry relative="1" as="geometry"/></mxCell>"#
    )
}

fn file(cells: &[String]) -> String {
    format!(
        "<mxfile><diagram><mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>\n{}\n</root></mxGraphModel></diagram></mxfile>\n",
        cells.join("\n")
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax;
    use devon_store::Memory;

    fn drawn(source: &str, name: &str, depth: u32) -> (String, Hash) {
        let mut store = Memory::default();
        syntax::add(&mut store, source).unwrap();
        let root = store.name(name).unwrap().unwrap().hash;
        let known = Hashes(store.hashes().unwrap());
        (draw(&store, &known, root, depth, None).unwrap(), root)
    }

    #[test]
    fn a_function_is_cells_and_edges() {
        let source = "fn max(a: Int, b: Int) -> Int = if a < b then b else a";
        let (xml, root) = drawn(source, "max", 0);
        assert!(
            xml.starts_with("<mxfile>") && xml.ends_with("</mxfile>\n"),
            "{xml}"
        );
        // The signature is not drawn: Fn, If, Less and two parameters.
        assert_eq!(xml.matches(r#"vertex="1""#).count(), 5, "{xml}");
        // Fn to If, three inputs of If, two of Less.
        assert_eq!(xml.matches(r#"edge="1""#).count(), 6, "{xml}");
        assert_eq!(xml.matches("rhombus").count(), 1, "{xml}");
        assert_eq!(xml.matches("ellipse").count(), 2, "{xml}");
        // Ids are full hashes, so a new export keeps them.
        assert!(
            xml.contains(&format!(r#"<mxCell id="{root}" value="Fn = max(a, b)""#)),
            "{xml}"
        );
    }

    #[test]
    fn a_named_function_inside_is_one_box_below_the_depth() {
        let source = "fn inc(n: Int) -> Int = n + 1\nfn three(n: Int) -> Int = inc(inc(inc(n)))";
        let (xml, _) = drawn(source, "three", 0);
        assert!(xml.contains(r#"value="Fn = inc(n)""#), "{xml}");
        assert!(!xml.contains(r#"value="Add""#), "{xml}");
        let (xml, _) = drawn(source, "three", 1);
        assert!(xml.contains(r#"value="Add""#), "{xml}");
    }

    const SYSTEMS: &str = "fn inc(n: Int) -> Int = n + 1\n\
        fn three(n: Int) -> Int = inc(inc(inc(n)))\n\
        fn total(items: List<Int>) -> Int = Fold(items, 0, fn(sum: Int, item: Int) -> Int = sum + item)\n\
        fn words(text: Text) -> Int = Size(Split(text, \" \"))\n\
        fn long(text: Text) -> Bool = 300 < words(text)\n\
        fn short(text: Text) -> Bool = words(text) < 10";

    fn store() -> Memory {
        let mut store = Memory::default();
        syntax::add(&mut store, SYSTEMS).unwrap();
        store
    }

    #[test]
    fn systems_are_groups_of_functions_that_read_each_other() {
        let xml = systems(&store()).unwrap();
        assert_eq!(xml.matches(r#"vertex="1""#).count(), 3, "{xml}");
        assert_eq!(xml.matches(r#"edge="1""#).count(), 0, "{xml}");
        for label in ["inc, three", "total", "long, short, words"] {
            assert!(xml.contains(&format!(r#"value="{label}""#)), "{xml}");
        }
    }

    #[test]
    fn a_system_is_its_functions_and_who_reads_whom() {
        let store = store();
        let words = store.name("words").unwrap().unwrap().hash;
        let long = store.name("long").unwrap().unwrap().hash;
        let xml = system(&store, long).unwrap();
        assert_eq!(xml.matches(r#"vertex="1""#).count(), 3, "{xml}");
        assert_eq!(xml.matches(r#"edge="1""#).count(), 2, "{xml}");
        assert!(
            xml.contains(&format!(r#"source="{words}" target="{long}""#)),
            "{xml}"
        );
        let total = store.name("total").unwrap().unwrap().hash;
        let xml = system(&store, total).unwrap();
        assert_eq!(xml.matches(r#"vertex="1""#).count(), 1, "{xml}");
    }

    #[test]
    fn a_change_colors_the_nodes_the_old_function_does_not_have() {
        let mut store = Memory::default();
        let source = "fn old(n: Int) -> Int = n * 10 + 1\nfn new(n: Int) -> Int = n * 10 + 2";
        syntax::add(&mut store, source).unwrap();
        let [old, new] = ["old", "new"].map(|name| store.name(name).unwrap().unwrap().hash);
        let known = Hashes(store.hashes().unwrap());
        let xml = draw(&store, &known, new, 0, Some(old)).unwrap();
        // The new constant, and the nodes above it up to the function.
        assert_eq!(xml.matches("fillColor").count(), 3, "{xml}");
        assert!(xml.contains(r#"value="Int 2" style="fillColor"#), "{xml}");
        assert!(xml.contains(r#"value="Int 10" style="rounded"#), "{xml}");
    }

    #[test]
    fn labels_are_escaped() {
        let source = r#"fn tag(t: Text) -> Bool = Contains(t, "<b> & c")"#;
        let (xml, _) = drawn(source, "tag", 0);
        assert!(
            xml.contains(r#"value="Text &quot;&lt;b&gt; &amp; c&quot;""#),
            "{xml}"
        );
    }
}
