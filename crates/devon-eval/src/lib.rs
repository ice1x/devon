//! The tree-walking interpreter.

use devon_core::{Hash, Kind, Lookup, Node};
use std::{error::Error, fmt};

/// The result of running a node.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Int(i64),
    Bool(bool),
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Int(n) => n.fmt(f),
            Self::Bool(b) => b.fmt(f),
        }
    }
}

/// Why a run failed.
#[derive(Debug, PartialEq, Eq)]
pub enum EvalError {
    Missing(Hash),
    /// The store failed.
    Store(String),
    Node {
        hash: Hash,
        kind: &'static str,
        fault: Fault,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Fault {
    /// The result does not fit in 64 bits.
    Overflow,
    /// The node does not type-check, so it cannot run.
    Unchecked,
    /// This kind cannot run yet.
    Unsupported,
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Missing(hash) => write!(f, "node {hash:?} is not in the store"),
            Self::Store(error) => write!(f, "store error: {error}"),
            Self::Node { hash, kind, fault } => write!(f, "{kind} {hash:?}: {fault}"),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Overflow => "the result does not fit in 64 bits",
            Self::Unchecked => "the node does not type-check",
            Self::Unsupported => "this kind cannot run yet",
        })
    }
}

impl Error for EvalError {}

pub struct Interpreter<'a> {
    get: Lookup<'a>,
}

impl<'a> Interpreter<'a> {
    pub fn new(get: Lookup<'a>) -> Self {
        Self { get }
    }

    /// Run a node and everything it needs.
    pub fn eval(&mut self, hash: Hash) -> Result<Value, EvalError> {
        let node = (self.get)(hash)
            .map_err(|e| EvalError::Store(e.to_string()))?
            .ok_or(EvalError::Missing(hash))?;
        let kind = node.kind.name();
        let fail = |fault| EvalError::Node { hash, kind, fault };
        match node.kind {
            Kind::Int(n) => Ok(Value::Int(n)),
            Kind::Add | Kind::Mul | Kind::Less => {
                let (Value::Int(a), Value::Int(b)) = (self.input(&node, 0)?, self.input(&node, 1)?)
                else {
                    return Err(fail(Fault::Unchecked));
                };
                let result = match node.kind {
                    Kind::Add => a.checked_add(b).map(Value::Int),
                    Kind::Mul => a.checked_mul(b).map(Value::Int),
                    _ => Some(Value::Bool(a < b)),
                };
                result.ok_or_else(|| fail(Fault::Overflow))
            }
            // Only the chosen branch runs.
            Kind::If => match self.input(&node, 0)? {
                Value::Bool(true) => self.input(&node, 1),
                Value::Bool(false) => self.input(&node, 2),
                _ => Err(fail(Fault::Unchecked)),
            },
            _ => Err(fail(Fault::Unsupported)),
        }
    }

    /// Run input `index` of a node.
    fn input(&mut self, node: &Node, index: usize) -> Result<Value, EvalError> {
        match node.inputs.get(index) {
            Some(input) => self.eval(*input),
            None => Err(EvalError::Node {
                hash: node.hash(),
                kind: node.kind.name(),
                fault: Fault::Unchecked,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devon_store::{Memory, NodeStore, save};

    /// A store for tests, with short ways to add nodes.
    #[derive(Default)]
    struct Graph(Memory);

    impl Graph {
        fn add(&mut self, kind: Kind, inputs: &[Hash]) -> Hash {
            save(&mut self.0, &Node::new(kind, inputs)).unwrap()
        }

        fn int(&mut self, n: i64) -> Hash {
            self.add(Kind::Int(n), &[])
        }

        fn eval(&self, hash: Hash) -> Result<Value, EvalError> {
            Interpreter::new(&|h| self.0.node(h)).eval(hash)
        }
    }

    #[test]
    fn arithmetic_gives_numbers() {
        let mut g = Graph::default();
        let (a, b) = (g.int(2), g.int(3));
        assert_eq!(g.eval(a), Ok(Value::Int(2)));
        let sum = g.add(Kind::Add, &[a, b]);
        assert_eq!(g.eval(sum), Ok(Value::Int(5)));
        let product = g.add(Kind::Mul, &[sum, b]);
        assert_eq!(g.eval(product), Ok(Value::Int(15)));
        let negative = g.int(-4);
        let sum = g.add(Kind::Add, &[negative, a]);
        assert_eq!(g.eval(sum), Ok(Value::Int(-2)));
    }

    #[test]
    fn less_gives_a_bool() {
        let mut g = Graph::default();
        let (a, b) = (g.int(2), g.int(3));
        for (inputs, want) in [([a, b], true), ([b, a], false), ([a, a], false)] {
            let less = g.add(Kind::Less, &inputs);
            assert_eq!(g.eval(less), Ok(Value::Bool(want)));
        }
    }

    #[test]
    fn if_runs_only_the_chosen_branch() {
        let mut g = Graph::default();
        let (a, b, max) = (g.int(2), g.int(3), g.int(i64::MAX));
        let overflow = g.add(Kind::Add, &[max, max]);
        let yes = g.add(Kind::Less, &[a, b]);
        let no = g.add(Kind::Less, &[b, a]);

        let first = g.add(Kind::If, &[yes, a, overflow]);
        assert_eq!(g.eval(first), Ok(Value::Int(2)));
        let second = g.add(Kind::If, &[no, overflow, b]);
        assert_eq!(g.eval(second), Ok(Value::Int(3)));
    }

    #[test]
    fn overflow_is_an_error_at_the_node_that_overflows() {
        let mut g = Graph::default();
        let (max, min, two) = (g.int(i64::MAX), g.int(i64::MIN), g.int(2));
        for (kind, inputs, name) in [
            (Kind::Add, [max, two], "Add"),
            (Kind::Mul, [max, two], "Mul"),
            (Kind::Add, [min, min], "Add"),
        ] {
            let hash = g.add(kind, &inputs);
            let top = g.add(Kind::Add, &[hash, two]);
            let error = g.eval(top).unwrap_err();
            let fault = Fault::Overflow;
            assert_eq!(
                error,
                EvalError::Node {
                    hash,
                    kind: name,
                    fault
                }
            );
            let text = format!("{name} {hash:?}: the result does not fit in 64 bits");
            assert_eq!(error.to_string(), text);
        }
    }

    #[test]
    fn a_missing_node_is_an_error() {
        let g = Graph::default();
        let gone = Node::new(Kind::Int(9), []).hash();
        assert_eq!(g.eval(gone), Err(EvalError::Missing(gone)));
    }

    #[test]
    fn values_are_printed_in_a_plain_form() {
        assert_eq!(Value::Int(-7).to_string(), "-7");
        assert_eq!(Value::Bool(true).to_string(), "true");
    }
}
