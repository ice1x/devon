//! A function as a draw.io diagram.

use crate::short::Hashes;
use crate::{line, stored};
use devon_core::{Hash, Kind};
use devon_store::{NameStore, NodeStore, Result};
use std::collections::{HashMap, HashSet};

/// A draw.io file of the function `root`, one row for each step down. A
/// named function inside is one box when it is `depth` names down. Cell
/// ids are full hashes, so a new export keeps them.
pub fn draw(
    store: &(impl NodeStore + NameStore),
    known: &Hashes,
    root: Hash,
    depth: u32,
) -> Result<String> {
    let named: HashSet<Hash> = store.names()?.iter().map(|name| name.hash).collect();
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
            // The line without the short hash in front.
            let line = line(store, known, hash)?;
            let label = escape(line.split_once(' ').map_or(&*line, |(_, rest)| rest));
            cells.push(format!(
                r#"<mxCell id="{hash}" value="{label}" style="{shape}whiteSpace=wrap;" vertex="1" parent="1"><mxGeometry x="{}" y="{}" width="160" height="60" as="geometry"/></mxCell>"#,
                x * 200,
                y * 120
            ));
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
    // Data goes from an input up to the node that reads it.
    for (from, to, at) in edges.iter().filter(|(from, ..)| placed.contains_key(from)) {
        cells.push(format!(
            r#"<mxCell id="{from}-{to}-{at}" value="{at}" style="endArrow=classic;" edge="1" parent="1" source="{from}" target="{to}"><mxGeometry relative="1" as="geometry"/></mxCell>"#
        ));
    }
    Ok(format!(
        "<mxfile><diagram name=\"{root}\"><mxGraphModel><root><mxCell id=\"0\"/><mxCell id=\"1\" parent=\"0\"/>\n{}\n</root></mxGraphModel></diagram></mxfile>\n",
        cells.join("\n")
    ))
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
        (draw(&store, &known, root, depth).unwrap(), root)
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
