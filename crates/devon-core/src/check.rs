//! Type checks. The type of a node comes from its kind and its inputs.

use crate::{Hash, Kind, Node, Type};
use std::collections::{BTreeMap, HashMap};
use std::{error::Error, fmt};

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
    /// Input 0 of an `Fn` is not a signature node.
    NotSignature,
    /// A signature node is used as a value.
    NotValue,
    /// A parameter does not match the signature. `want` is `None` if the
    /// signature has no parameter at this index.
    Param {
        index: u32,
        want: Option<Type>,
        got: Type,
    },
    /// One parameter is used with two different types.
    Conflict { depth: u32, index: u32 },
    /// A parameter points outside every `Fn` around it.
    Unbound { depth: u32, index: u32 },
    /// Input 0 of a `Call` is not a function.
    NotFunction { got: Type },
}

/// The parameters that a node reads from functions around it:
/// (depth, index) and the type it expects there.
pub type Free = BTreeMap<(u32, u32), Type>;

/// The result of checking one node.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Checked {
    pub ty: Type,
    pub free: Free,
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
            Self::NotSignature => f.write_str("input 0 must be a signature node"),
            Self::NotValue => f.write_str("a signature is not a value"),
            Self::Param {
                index,
                want: Some(want),
                got,
            } => {
                write!(
                    f,
                    "parameter {index} is used as {got}, but the signature says {want}"
                )
            }
            Self::Param {
                index, want: None, ..
            } => {
                write!(f, "the signature has no parameter {index}")
            }
            Self::Conflict { depth, index } => {
                write!(
                    f,
                    "parameter ({depth}, {index}) is used with two different types"
                )
            }
            Self::Unbound { depth, index } => {
                write!(f, "parameter ({depth}, {index}) is outside every Fn")
            }
            Self::NotFunction { got } => write!(f, "input 0 must be a function, but it is {got}"),
        }
    }
}

impl Error for TypeError {}

/// Checks nodes and remembers the result for each hash it has seen.
pub struct Checker<'a> {
    get: Lookup<'a>,
    seen: HashMap<Hash, Checked>,
}

impl<'a> Checker<'a> {
    pub fn new(get: Lookup<'a>) -> Self {
        let seen = HashMap::new();
        Self { get, seen }
    }

    /// The type of a whole program: a node that reads no parameters
    /// from outside.
    pub fn check(&mut self, hash: Hash) -> Result<Type, TypeError> {
        let Checked { ty, free } = self.check_part(hash)?;
        match free.keys().next() {
            None => Ok(ty),
            Some(&(depth, index)) => Err(TypeError::Node {
                hash,
                kind: self.node(hash)?.kind.name(),
                problem: Problem::Unbound { depth, index },
            }),
        }
    }

    /// Check a node and everything under it. The node may read
    /// parameters of functions that are not around it yet.
    pub fn check_part(&mut self, hash: Hash) -> Result<Checked, TypeError> {
        if let Some(checked) = self.seen.get(&hash) {
            return Ok(checked.clone());
        }
        let node = self.node(hash)?;
        let fail = |problem| TypeError::Node {
            hash,
            kind: node.kind.name(),
            problem,
        };
        let checked = match &node.kind {
            Kind::Fn => self.function(hash, &node.inputs)?,
            kind => {
                let mut free = Free::new();
                if let Kind::Param { depth, index, ty } = kind {
                    free.insert((*depth, *index), ty.clone());
                }
                let mut types = Vec::with_capacity(node.inputs.len());
                for input in &node.inputs {
                    let input = self.check_part(*input)?;
                    for (key, ty) in input.free {
                        if free.insert(key, ty.clone()).is_some_and(|old| old != ty) {
                            let (depth, index) = key;
                            return Err(fail(Problem::Conflict { depth, index }));
                        }
                    }
                    types.push(input.ty);
                }
                let ty = rule(kind, &types).map_err(fail)?;
                Checked { ty, free }
            }
        };
        self.seen.insert(hash, checked.clone());
        Ok(checked)
    }

    /// How far out a node reads parameters: `None` if it reads none,
    /// else the smallest depth. A result that depends on parameters can
    /// be kept with the frame at that depth.
    pub fn reach(&mut self, hash: Hash) -> Result<Option<u32>, TypeError> {
        if !self.seen.contains_key(&hash) {
            self.check_part(hash)?;
        }
        Ok(self.seen[&hash].free.keys().next().map(|key| key.0))
    }

    /// The rule of `Fn`: the body must match the signature.
    fn function(&mut self, hash: Hash, inputs: &[Hash]) -> Result<Checked, TypeError> {
        let kind = "Fn";
        let fail = |problem| TypeError::Node {
            hash,
            kind,
            problem,
        };
        let &[signature, body] = inputs else {
            let (want, got) = (2, inputs.len());
            return Err(fail(Problem::Inputs { want, got }));
        };
        let Kind::Signature(signature) = self.node(signature)?.kind else {
            return Err(fail(Problem::NotSignature));
        };
        let body = self.check_part(body)?;
        if body.ty != signature.result {
            let (index, want, got) = (1, signature.result, body.ty);
            return Err(fail(Problem::Input { index, want, got }));
        }
        let mut free = Free::new();
        for ((depth, index), got) in body.free {
            if depth > 0 {
                free.insert((depth - 1, index), got);
            } else if signature.params.get(index as usize) != Some(&got) {
                let want = signature.params.get(index as usize).cloned();
                return Err(fail(Problem::Param { index, want, got }));
            }
        }
        let ty = Type::Fn(Box::new(signature));
        Ok(Checked { ty, free })
    }

    fn node(&self, hash: Hash) -> Result<Node, TypeError> {
        (self.get)(hash)
            .map_err(|e| TypeError::Store(e.to_string()))?
            .ok_or(TypeError::Missing(hash))
    }
}

/// The typing rule of each kind.
fn rule(kind: &Kind, inputs: &[Type]) -> Result<Type, Problem> {
    use Type::{Bool, Int};
    match kind {
        Kind::Int(_) => expect(inputs, &[]).and(Ok(Int)),
        Kind::Add | Kind::Mul => expect(inputs, &[Int, Int]).and(Ok(Int)),
        Kind::Less => expect(inputs, &[Int, Int]).and(Ok(Bool)),
        Kind::Param { ty, .. } => expect(inputs, &[]).and(Ok(ty.clone())),
        Kind::If => {
            // Both branches must have the type of the first one.
            let branch = inputs.get(1).unwrap_or(&Int).clone();
            expect(inputs, &[Bool, branch.clone(), branch.clone()]).and(Ok(branch))
        }
        Kind::Call => match inputs.first() {
            // A call needs the function, then one input for each parameter.
            Some(function @ Type::Fn(signature)) => {
                let want = [std::slice::from_ref(function), &signature.params].concat();
                expect(inputs, &want).and(Ok(signature.result.clone()))
            }
            Some(got) => Err(Problem::NotFunction { got: got.clone() }),
            None => Err(Problem::Inputs { want: 1, got: 0 }),
        },
        Kind::Loop => {
            // count, start value, body(value so far, step number) -> next value
            let value = inputs.get(1).unwrap_or(&Int).clone();
            let body = Type::function([value.clone(), Int], value.clone());
            expect(inputs, &[Int, value.clone(), body]).and(Ok(value))
        }
        Kind::Signature(_) => expect(inputs, &[]).and(Err(Problem::NotValue)),
        Kind::Fn => unreachable!("Fn has its own rule in the checker"),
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
    use crate::Signature;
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

        fn check_part(&self, hash: Hash) -> Result<Checked, TypeError> {
            Checker::new(&|h| Ok(self.0.borrow().get(&h).cloned())).check_part(hash)
        }

        fn param(&self, depth: u32, index: u32, ty: Type) -> Hash {
            self.add(Kind::Param { depth, index, ty }, &[])
        }

        /// A function with this signature and body.
        fn function(&self, params: &[Type], result: Type, body: Hash) -> Hash {
            let params = params.to_vec();
            let signature = self.add(Kind::Signature(Signature { params, result }), &[]);
            self.add(Kind::Fn, &[signature, body])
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
    fn a_function_has_the_type_of_its_signature() {
        let g = Graph::default();
        let body = g.add(Kind::Add, &[g.param(0, 0, Int), g.param(0, 1, Int)]);
        let add = g.function(&[Int, Int], Int, body);
        assert_eq!(g.check(add), Ok(Type::function([Int, Int], Int)));
        // A parameter that is not used is fine.
        let unused = g.function(&[Bool], Int, g.int(1));
        assert_eq!(g.check(unused), Ok(Type::function([Bool], Int)));
    }

    #[test]
    fn a_body_that_does_not_match_the_signature_is_rejected() {
        let g = Graph::default();
        let (p0, p1) = (g.param(0, 0, Int), g.param(0, 1, Int));
        let body = g.add(Kind::Add, &[p0, p1]);

        let wrong_result = g.function(&[Int, Int], Bool, body);
        let problem = Problem::Input {
            index: 1,
            want: Bool,
            got: Int,
        };
        assert_eq!(g.problem(wrong_result), problem);

        let wrong_param = g.function(&[Int, Bool], Int, body);
        let problem = Problem::Param {
            index: 1,
            want: Some(Bool),
            got: Int,
        };
        assert_eq!(g.problem(wrong_param), problem);

        let no_param = g.function(&[Int], Int, body);
        let problem = Problem::Param {
            index: 1,
            want: None,
            got: Int,
        };
        assert_eq!(g.problem(no_param), problem);
    }

    #[test]
    fn a_function_needs_a_signature_and_a_body() {
        let g = Graph::default();
        let one = g.int(1);
        assert_eq!(
            g.problem(g.add(Kind::Fn, &[one])),
            Problem::Inputs { want: 2, got: 1 }
        );
        assert_eq!(
            g.problem(g.add(Kind::Fn, &[one, one])),
            Problem::NotSignature
        );
    }

    #[test]
    fn a_signature_is_not_a_value() {
        let g = Graph::default();
        let params = vec![];
        let signature = g.add(
            Kind::Signature(Signature {
                params,
                result: Int,
            }),
            &[],
        );
        assert_eq!(g.problem(signature), Problem::NotValue);
        let error = g
            .check(g.add(Kind::Add, &[signature, g.int(1)]))
            .unwrap_err();
        let (hash, kind, problem) = (signature, "Signature", Problem::NotValue);
        assert_eq!(
            error,
            TypeError::Node {
                hash,
                kind,
                problem
            }
        );
    }

    #[test]
    fn an_inner_function_can_read_a_parameter_of_the_outer_one() {
        let g = Graph::default();
        // outer(x) = inner, where inner(y) = y + x
        let sum = g.add(Kind::Add, &[g.param(0, 0, Int), g.param(1, 0, Int)]);
        let inner = g.function(&[Int], Int, sum);
        let outer = g.function(&[Int], Type::function([Int], Int), inner);
        let want = Type::function([Int], Type::function([Int], Int));
        assert_eq!(g.check(outer), Ok(want));

        // The inner function alone is only a part: it still needs `x`.
        let part = g.check_part(inner).unwrap();
        assert_eq!(part.ty, Type::function([Int], Int));
        assert_eq!(part.free, Free::from([((0, 0), Int)]));
        assert_eq!(g.problem(inner), Problem::Unbound { depth: 0, index: 0 });

        // The outer signature must match what the inner function reads.
        let wrong = g.function(&[Bool], Type::function([Int], Int), inner);
        let problem = Problem::Param {
            index: 0,
            want: Some(Bool),
            got: Int,
        };
        assert_eq!(g.problem(wrong), problem);
    }

    #[test]
    fn reach_is_the_smallest_depth_a_node_reads() {
        let g = Graph::default();
        let (near, far, one) = (g.param(0, 0, Int), g.param(2, 0, Int), g.int(1));
        let get = |h| Ok(g.0.borrow().get(&h).cloned());
        let mut checker = Checker::new(&get);
        assert_eq!(checker.reach(one), Ok(None));
        assert_eq!(checker.reach(far), Ok(Some(2)));
        assert_eq!(checker.reach(g.add(Kind::Add, &[near, far])), Ok(Some(0)));
        // A function takes one level away and binds depth 0.
        assert_eq!(checker.reach(g.function(&[Int], Int, far)), Ok(Some(1)));
        assert_eq!(checker.reach(g.function(&[Int], Int, near)), Ok(None));
    }

    #[test]
    fn a_parameter_outside_every_function_is_rejected() {
        let g = Graph::default();
        let param = g.param(0, 2, Bool);
        assert_eq!(g.check_part(param).unwrap().ty, Bool);
        assert_eq!(g.problem(param), Problem::Unbound { depth: 0, index: 2 });
        let deep = g.function(&[Int], Int, g.param(1, 0, Int));
        assert_eq!(g.problem(deep), Problem::Unbound { depth: 0, index: 0 });
    }

    #[test]
    fn one_parameter_cannot_have_two_types() {
        let g = Graph::default();
        let inputs = [g.param(0, 0, Bool), g.param(0, 0, Int), g.int(1)];
        let both = g.add(Kind::If, &inputs);
        assert_eq!(g.problem(both), Problem::Conflict { depth: 0, index: 0 });
    }

    #[test]
    fn a_call_has_the_result_type_of_the_function() {
        let g = Graph::default();
        let less = g.add(Kind::Less, &[g.param(0, 0, Int), g.param(0, 1, Int)]);
        let function = g.function(&[Int, Int], Bool, less);
        let (a, b) = (g.int(2), g.int(3));
        assert_eq!(g.check(g.add(Kind::Call, &[function, a, b])), Ok(Bool));
        let constant = g.function(&[], Int, a);
        assert_eq!(g.check(g.add(Kind::Call, &[constant])), Ok(Int));
    }

    #[test]
    fn a_call_must_match_the_signature() {
        let g = Graph::default();
        let less = g.add(Kind::Less, &[g.param(0, 0, Int), g.param(0, 1, Int)]);
        let function = g.function(&[Int, Int], Bool, less);
        let a = g.int(2);
        let flag = g.add(Kind::Less, &[a, a]);

        let problem = Problem::Input {
            index: 2,
            want: Int,
            got: Bool,
        };
        assert_eq!(g.problem(g.add(Kind::Call, &[function, a, flag])), problem);
        let problem = Problem::Inputs { want: 3, got: 2 };
        assert_eq!(g.problem(g.add(Kind::Call, &[function, a])), problem);
        let problem = Problem::NotFunction { got: Int };
        assert_eq!(g.problem(g.add(Kind::Call, &[a, a])), problem);
        let problem = Problem::Inputs { want: 1, got: 0 };
        assert_eq!(g.problem(g.add(Kind::Call, &[])), problem);
    }

    #[test]
    fn a_loop_has_the_type_of_its_start_value() {
        let g = Graph::default();
        // factorial(n) = loop n times from 1: value * (step + 1)
        let next = g.add(Kind::Add, &[g.param(0, 1, Int), g.int(1)]);
        let body = g.function(
            &[Int, Int],
            Int,
            g.add(Kind::Mul, &[g.param(0, 0, Int), next]),
        );
        let run = g.add(Kind::Loop, &[g.param(0, 0, Int), g.int(1), body]);
        let factorial = g.function(&[Int], Int, run);
        assert_eq!(g.check(factorial), Ok(Type::function([Int], Int)));

        // A Bool value works too.
        let flag = g.add(Kind::Less, &[g.int(1), g.int(2)]);
        let keep = g.function(&[Bool, Int], Bool, g.param(0, 0, Bool));
        assert_eq!(
            g.check(g.add(Kind::Loop, &[g.int(3), flag, keep])),
            Ok(Bool)
        );
    }

    #[test]
    fn a_loop_body_can_read_a_parameter_of_the_outer_function() {
        let g = Graph::default();
        // power(base, n) = loop n times from 1: value * base
        let times = g.add(Kind::Mul, &[g.param(0, 0, Int), g.param(1, 0, Int)]);
        let body = g.function(&[Int, Int], Int, times);
        let run = g.add(Kind::Loop, &[g.param(0, 1, Int), g.int(1), body]);
        let power = g.function(&[Int, Int], Int, run);
        assert_eq!(g.check(power), Ok(Type::function([Int, Int], Int)));
    }

    #[test]
    fn a_loop_must_have_a_count_a_value_and_a_matching_body() {
        let g = Graph::default();
        let one = g.int(1);
        let flag = g.add(Kind::Less, &[one, one]);
        let body = g.function(&[Int, Int], Int, g.param(0, 0, Int));
        let shape = Type::function([Int, Int], Int);

        let problem = Problem::Inputs { want: 3, got: 2 };
        assert_eq!(g.problem(g.add(Kind::Loop, &[one, one])), problem);
        let problem = Problem::Input {
            index: 0,
            want: Int,
            got: Bool,
        };
        assert_eq!(g.problem(g.add(Kind::Loop, &[flag, one, body])), problem);
        let want = Type::function([Bool, Int], Bool);
        let problem = Problem::Input {
            index: 2,
            want,
            got: shape.clone(),
        };
        assert_eq!(g.problem(g.add(Kind::Loop, &[one, flag, body])), problem);
        let problem = Problem::Input {
            index: 2,
            want: shape,
            got: Int,
        };
        assert_eq!(g.problem(g.add(Kind::Loop, &[one, one, one])), problem);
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
