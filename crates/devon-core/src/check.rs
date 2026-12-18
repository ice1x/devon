//! Type checks. The type of a node comes from its kind and its inputs.

use crate::{Hash, Kind, Node, Type};
use std::{collections::HashMap, error::Error, fmt};

/// How the checker reads a node. `None` means the node is not stored.
pub type Lookup<'a> = &'a dyn Fn(Hash) -> Result<Option<Node>, Box<dyn Error + Send + Sync>>;

/// Why a node does not type-check.
#[derive(Debug, PartialEq, Eq)]
pub enum TypeError {
    Missing(Hash),
    /// The store failed.
    Store(String),
    Node {
        hash: Hash,
        kind: &'static str,
        problem: Problem,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    /// Wrong number of inputs.
    Inputs { want: usize, got: usize },
    /// Input `index` has the wrong type.
    Input { index: usize, want: Type, got: Type },
    /// This kind has no typing rule yet.
    Unsupported,
}

impl fmt::Display for TypeError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Missing(hash) => write!(f, "node {hash:?} is not in the store"),
            Self::Store(error) => write!(f, "store error: {error}"),
            Self::Node {
                hash,
                kind,
                problem,
            } => write!(f, "{kind} {hash:?}: {problem}"),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Inputs { want, got } => write!(f, "needs {want} inputs, but has {got}"),
            Self::Input { index, want, got } => {
                write!(f, "input {index} must be {want}, but it is {got}")
            }
            Self::Unsupported => f.write_str("this kind has no typing rule yet"),
        }
    }
}

impl Error for TypeError {}

/// Checks nodes and remembers the type of each hash it has seen.
pub struct Checker<'a> {
    get: Lookup<'a>,
    seen: HashMap<Hash, Type>,
}

impl<'a> Checker<'a> {
    pub fn new(get: Lookup<'a>) -> Self {
        let seen = HashMap::new();
        Self { get, seen }
    }

    /// The type of a node, after checking it and everything under it.
    pub fn check(&mut self, hash: Hash) -> Result<Type, TypeError> {
        if let Some(ty) = self.seen.get(&hash) {
            return Ok(ty.clone());
        }
        let node = (self.get)(hash)
            .map_err(|e| TypeError::Store(e.to_string()))?
            .ok_or(TypeError::Missing(hash))?;
        let inputs = node
            .inputs
            .iter()
            .map(|input| self.check(*input))
            .collect::<Result<Vec<_>, _>>()?;
        let ty = rule(&node.kind, &inputs).map_err(|problem| TypeError::Node {
            hash,
            kind: node.kind.name(),
            problem,
        })?;
        self.seen.insert(hash, ty.clone());
        Ok(ty)
    }
}

/// The typing rule of each kind.
fn rule(kind: &Kind, inputs: &[Type]) -> Result<Type, Problem> {
    use Type::{Bool, Int};
    match kind {
        Kind::Int(_) => expect(inputs, &[]).and(Ok(Int)),
        Kind::Add | Kind::Mul => expect(inputs, &[Int, Int]).and(Ok(Int)),
        Kind::Less => expect(inputs, &[Int, Int]).and(Ok(Bool)),
        Kind::If => {
            // Both branches must have the type of the first one.
            let branch = inputs.get(1).unwrap_or(&Int).clone();
            expect(inputs, &[Bool, branch.clone(), branch.clone()]).and(Ok(branch))
        }
        _ => Err(Problem::Unsupported),
    }
}

/// The inputs must have exactly these types.
fn expect(inputs: &[Type], want: &[Type]) -> Result<(), Problem> {
    if inputs.len() != want.len() {
        let (want, got) = (want.len(), inputs.len());
        return Err(Problem::Inputs { want, got });
    }
    match inputs.iter().zip(want).position(|(got, want)| got != want) {
        None => Ok(()),
        Some(index) => Err(Problem::Input {
            index,
            want: want[index].clone(),
            got: inputs[index].clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A small node store for tests.
    #[derive(Default)]
    struct Graph(RefCell<HashMap<Hash, Node>>);

    impl Graph {
        fn add(&self, kind: Kind, inputs: &[Hash]) -> Hash {
            let node = Node::new(kind, inputs);
            let hash = node.hash();
            self.0.borrow_mut().insert(hash, node);
            hash
        }

        fn int(&self, n: i64) -> Hash {
            self.add(Kind::Int(n), &[])
        }

        fn check(&self, hash: Hash) -> Result<Type, TypeError> {
            Checker::new(&|h| Ok(self.0.borrow().get(&h).cloned())).check(hash)
        }

        fn problem(&self, hash: Hash) -> Problem {
            match self.check(hash) {
                Err(TypeError::Node {
                    hash: at, problem, ..
                }) if at == hash => problem,
                other => panic!("expected a problem at this node, got {other:?}"),
            }
        }
    }

    use Type::{Bool, Int};

    #[test]
    fn numbers_and_arithmetic_are_int() {
        let g = Graph::default();
        let (a, b) = (g.int(2), g.int(3));
        assert_eq!(g.check(a), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Add, &[a, b])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Mul, &[a, b])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Less, &[a, b])), Ok(Bool));
    }

    #[test]
    fn if_has_the_type_of_its_branches() {
        let g = Graph::default();
        let (a, b) = (g.int(2), g.int(3));
        let less = g.add(Kind::Less, &[a, b]);
        assert_eq!(g.check(g.add(Kind::If, &[less, a, b])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::If, &[less, less, less])), Ok(Bool));
    }

    #[test]
    fn a_wrong_number_of_inputs_is_rejected() {
        let g = Graph::default();
        let a = g.int(2);
        assert_eq!(
            g.problem(g.add(Kind::Int(1), &[a])),
            Problem::Inputs { want: 0, got: 1 }
        );
        assert_eq!(
            g.problem(g.add(Kind::Add, &[a])),
            Problem::Inputs { want: 2, got: 1 }
        );
        assert_eq!(
            g.problem(g.add(Kind::Less, &[a, a, a])),
            Problem::Inputs { want: 2, got: 3 }
        );
        assert_eq!(
            g.problem(g.add(Kind::If, &[])),
            Problem::Inputs { want: 3, got: 0 }
        );
        assert_eq!(
            g.problem(g.add(Kind::If, &[a, a])),
            Problem::Inputs { want: 3, got: 2 }
        );
    }

    #[test]
    fn a_wrong_input_type_is_rejected() {
        let g = Graph::default();
        let a = g.int(2);
        let less = g.add(Kind::Less, &[a, a]);
        let wrong = |index, want, got| Problem::Input { index, want, got };
        assert_eq!(g.problem(g.add(Kind::Add, &[a, less])), wrong(1, Int, Bool));
        assert_eq!(g.problem(g.add(Kind::Mul, &[less, a])), wrong(0, Int, Bool));
        assert_eq!(
            g.problem(g.add(Kind::Less, &[less, a])),
            wrong(0, Int, Bool)
        );
        assert_eq!(g.problem(g.add(Kind::If, &[a, a, a])), wrong(0, Bool, Int));
        assert_eq!(
            g.problem(g.add(Kind::If, &[less, a, less])),
            wrong(2, Int, Bool)
        );
        assert_eq!(
            g.problem(g.add(Kind::If, &[less, less, a])),
            wrong(2, Bool, Int)
        );
    }

    #[test]
    fn the_error_names_the_node_that_is_wrong() {
        let g = Graph::default();
        let a = g.int(2);
        let less = g.add(Kind::Less, &[a, a]);
        let bad = g.add(Kind::Add, &[a, less]);
        let top = g.add(Kind::Mul, &[a, bad]);
        let error = g.check(top).unwrap_err();
        let problem = Problem::Input {
            index: 1,
            want: Int,
            got: Bool,
        };
        assert_eq!(
            error,
            TypeError::Node {
                hash: bad,
                kind: "Add",
                problem
            }
        );
        assert_eq!(
            error.to_string(),
            format!("Add {bad:?}: input 1 must be Int, but it is Bool")
        );
    }

    #[test]
    fn a_missing_node_is_rejected() {
        let g = Graph::default();
        let gone = Node::new(Kind::Int(9), []).hash();
        assert_eq!(g.check(gone), Err(TypeError::Missing(gone)));
        assert_eq!(
            g.check(g.add(Kind::Add, &[gone, gone])),
            Err(TypeError::Missing(gone))
        );
    }

    #[test]
    fn a_shared_node_is_checked_once() {
        let g = Graph::default();
        let reads = RefCell::new(0);
        let mut top = g.int(1);
        for _ in 0..40 {
            top = g.add(Kind::Add, &[top, top]);
        }
        let get = |h| {
            *reads.borrow_mut() += 1;
            Ok(g.0.borrow().get(&h).cloned())
        };
        assert_eq!(Checker::new(&get).check(top), Ok(Int));
        assert_eq!(*reads.borrow(), 41);
    }
}
