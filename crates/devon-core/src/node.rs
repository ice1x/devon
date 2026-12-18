//! A node of the program graph.

use crate::{Hash, Signature, Type};

/// What a node does. A kind carries its own data, so data never
/// mismatches the kind.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A constant number.
    Int(i64),
    Add,
    Mul,
    Less,
    If,
    Loop,
    Call,
    /// The contract of a function. It is not a value.
    Signature(Signature),
    /// A function. Inputs: its signature node, then its body.
    Fn,
    /// A function parameter, by position. `depth` 0 is the nearest `Fn`
    /// around it. It holds its type, so it has a type on its own.
    Param {
        depth: u32,
        index: u32,
        ty: Type,
    },
}

/// A node: its kind and the nodes it reads from. Never changes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Node {
    pub kind: Kind,
    pub inputs: Vec<Hash>,
}

impl Kind {
    /// The name of the kind, without its data.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Int(_) => "Int",
            Self::Add => "Add",
            Self::Mul => "Mul",
            Self::Less => "Less",
            Self::If => "If",
            Self::Loop => "Loop",
            Self::Call => "Call",
            Self::Signature(_) => "Signature",
            Self::Fn => "Fn",
            Self::Param { .. } => "Param",
        }
    }
}

impl Node {
    pub fn new(kind: Kind, inputs: impl Into<Vec<Hash>>) -> Self {
        Self {
            kind,
            inputs: inputs.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Hash = Hash([1; 32]);
    const B: Hash = Hash([2; 32]);

    #[test]
    fn a_node_keeps_its_kind_and_inputs_in_order() {
        let node = Node::new(Kind::Add, [A, B]);
        assert_eq!(node.kind, Kind::Add);
        assert_eq!(node.inputs, [A, B]);
    }

    #[test]
    fn a_literal_node_has_data_and_no_inputs() {
        let node = Node::new(Kind::Int(5), []);
        assert_eq!(node.kind, Kind::Int(5));
        assert!(node.inputs.is_empty());
    }

    #[test]
    fn nodes_with_the_same_content_are_equal() {
        assert_eq!(Node::new(Kind::Add, [A, B]), Node::new(Kind::Add, [A, B]));
        assert_ne!(Node::new(Kind::Add, [A, B]), Node::new(Kind::Add, [B, A]));
        assert_ne!(Node::new(Kind::Add, [A, B]), Node::new(Kind::Mul, [A, B]));
        assert_ne!(Node::new(Kind::Int(1), []), Node::new(Kind::Int(2), []));
    }
}
