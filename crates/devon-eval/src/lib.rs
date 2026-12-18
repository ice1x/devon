//! The tree-walking interpreter.

use devon_core::{Hash, Kind, Lookup, Node};
use std::{error::Error, fmt, rc::Rc};

/// The result of running a node.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Fn(Rc<Closure>),
}

/// A function value: a function node and the arguments around it.
pub struct Closure {
    function: Hash,
    body: Hash,
    env: Env,
}

/// The arguments of one call, and the frame of the function around it.
struct Frame {
    args: Vec<Value>,
    outer: Env,
}

type Env = Option<Rc<Frame>>;

/// Two function values are equal if they are the same node with the
/// same arguments around it.
impl PartialEq for Closure {
    fn eq(&self, other: &Self) -> bool {
        let same_env = match (&self.env, &other.env) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        self.function == other.function && same_env
    }
}

impl Eq for Closure {}

impl fmt::Debug for Closure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "fn {:?}", self.function)
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Int(n) => n.fmt(f),
            Self::Bool(b) => b.fmt(f),
            Self::Fn(closure) => write!(f, "{closure:?}"),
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

    /// Run a node that reads no parameters from outside.
    pub fn eval(&mut self, hash: Hash) -> Result<Value, EvalError> {
        self.run(hash, &None)
    }

    /// Run a node inside the frames of the functions around it.
    fn run(&mut self, hash: Hash, env: &Env) -> Result<Value, EvalError> {
        let node = (self.get)(hash)
            .map_err(|e| EvalError::Store(e.to_string()))?
            .ok_or(EvalError::Missing(hash))?;
        let kind = node.kind.name();
        let fail = |fault| EvalError::Node { hash, kind, fault };
        match &node.kind {
            Kind::Int(n) => Ok(Value::Int(*n)),
            Kind::Add | Kind::Mul | Kind::Less => {
                let (a, b) = (self.input(&node, 0, env)?, self.input(&node, 1, env)?);
                let (Value::Int(a), Value::Int(b)) = (a, b) else {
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
            Kind::If => match self.input(&node, 0, env)? {
                Value::Bool(true) => self.input(&node, 1, env),
                Value::Bool(false) => self.input(&node, 2, env),
                _ => Err(fail(Fault::Unchecked)),
            },
            // A function value remembers the frames it was made in.
            Kind::Fn => match node.inputs[..] {
                [_signature, body] => {
                    let (function, env) = (hash, env.clone());
                    Ok(Value::Fn(Rc::new(Closure {
                        function,
                        body,
                        env,
                    })))
                }
                _ => Err(fail(Fault::Unchecked)),
            },
            Kind::Param { depth, index, .. } => {
                let mut frame = env.as_deref();
                for _ in 0..*depth {
                    frame = frame.and_then(|f| f.outer.as_deref());
                }
                let arg = frame.and_then(|f| f.args.get(*index as usize));
                arg.cloned().ok_or_else(|| fail(Fault::Unchecked))
            }
            Kind::Call => {
                let Value::Fn(function) = self.input(&node, 0, env)? else {
                    return Err(fail(Fault::Unchecked));
                };
                let args = node.inputs[1..].iter().map(|arg| self.run(*arg, env));
                let args = args.collect::<Result<_, _>>()?;
                self.apply(&function, args)
            }
            // Run the body `count` times. It gets the value so far and
            // the step number, from 0. A count below 1 runs nothing.
            Kind::Loop => {
                let (count, start) = (self.input(&node, 0, env)?, self.input(&node, 1, env)?);
                let (Value::Int(count), Value::Fn(body)) = (count, self.input(&node, 2, env)?)
                else {
                    return Err(fail(Fault::Unchecked));
                };
                (0..count).try_fold(start, |value, step| {
                    self.apply(&body, vec![value, Value::Int(step)])
                })
            }
            Kind::Signature(_) => Err(fail(Fault::Unchecked)),
        }
    }

    /// Run the body of a function in a new frame with these arguments.
    fn apply(&mut self, function: &Closure, args: Vec<Value>) -> Result<Value, EvalError> {
        let outer = function.env.clone();
        self.run(function.body, &Some(Rc::new(Frame { args, outer })))
    }

    /// Run input `index` of a node.
    fn input(&mut self, node: &Node, index: usize, env: &Env) -> Result<Value, EvalError> {
        match node.inputs.get(index) {
            Some(input) => self.run(*input, env),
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
    use devon_core::{Signature, Type};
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

        fn param(&mut self, depth: u32, index: u32) -> Hash {
            let ty = Type::Int;
            self.add(Kind::Param { depth, index, ty }, &[])
        }

        /// A function from `params` Int values to `result`.
        fn function(&mut self, params: usize, result: Type, body: Hash) -> Hash {
            let params = vec![Type::Int; params];
            let signature = self.add(Kind::Signature(Signature { params, result }), &[]);
            self.add(Kind::Fn, &[signature, body])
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
    fn a_call_runs_the_body_with_its_arguments() {
        let mut g = Graph::default();
        let (p0, p1) = (g.param(0, 0), g.param(0, 1));
        let sum = g.add(Kind::Add, &[p0, p1]);
        let add = g.function(2, Type::Int, sum);
        let (a, b) = (g.int(2), g.int(3));
        let call = g.add(Kind::Call, &[add, a, b]);
        assert_eq!(g.eval(call), Ok(Value::Int(5)));

        // max(a, b) = if a < b then b else a
        let less = g.add(Kind::Less, &[p0, p1]);
        let pick = g.add(Kind::If, &[less, p1, p0]);
        let max = g.function(2, Type::Int, pick);
        for (inputs, want) in [([max, a, b], 3), ([max, b, a], 3), ([max, a, a], 2)] {
            let call = g.add(Kind::Call, &inputs);
            assert_eq!(g.eval(call), Ok(Value::Int(want)));
        }
    }

    #[test]
    fn an_inner_function_keeps_the_arguments_of_the_outer_one() {
        let mut g = Graph::default();
        // outer(x) = inner, where inner(y) = y * 10 + x
        let (y, x, ten) = (g.param(0, 0), g.param(1, 0), g.int(10));
        let tens = g.add(Kind::Mul, &[y, ten]);
        let sum = g.add(Kind::Add, &[tens, x]);
        let inner = g.function(1, Type::Int, sum);
        let outer = g.function(1, Type::function([Type::Int], Type::Int), inner);

        let (seven, three) = (g.int(7), g.int(3));
        let made = g.add(Kind::Call, &[outer, seven]);
        let call = g.add(Kind::Call, &[made, three]);
        assert_eq!(g.eval(call), Ok(Value::Int(37)));
        // The same inner function with another outer argument.
        let made = g.add(Kind::Call, &[outer, three]);
        let call = g.add(Kind::Call, &[made, seven]);
        assert_eq!(g.eval(call), Ok(Value::Int(73)));
    }

    /// A function of `n` that loops `n` times from `start` with `body`.
    fn looping(g: &mut Graph, start: i64, body: Hash) -> Hash {
        let (n, start) = (g.param(0, 0), g.int(start));
        let run = g.add(Kind::Loop, &[n, start, body]);
        g.function(1, Type::Int, run)
    }

    fn call(g: &mut Graph, function: Hash, args: &[i64]) -> Result<Value, EvalError> {
        let mut inputs = vec![function];
        inputs.extend(args.iter().map(|n| g.int(*n)));
        let call = g.add(Kind::Call, &inputs);
        g.eval(call)
    }

    #[test]
    fn a_loop_passes_the_value_forward() {
        let mut g = Graph::default();
        // The step counts from 0, so both bodies use step + 1.
        let (value, step, one) = (g.param(0, 0), g.param(0, 1), g.int(1));
        let next = g.add(Kind::Add, &[step, one]);

        let times = g.add(Kind::Mul, &[value, next]);
        let body = g.function(2, Type::Int, times);
        let factorial = looping(&mut g, 1, body);
        for (n, want) in [(0, 1), (1, 1), (5, 120), (20, 2_432_902_008_176_640_000)] {
            assert_eq!(call(&mut g, factorial, &[n]), Ok(Value::Int(want)));
        }

        let plus = g.add(Kind::Add, &[value, next]);
        let body = g.function(2, Type::Int, plus);
        let sum_to = looping(&mut g, 0, body);
        for (n, want) in [(0, 0), (4, 10), (100, 5050), (-3, 0)] {
            assert_eq!(call(&mut g, sum_to, &[n]), Ok(Value::Int(want)));
        }
    }

    #[test]
    fn a_loop_body_reads_a_parameter_of_the_outer_function() {
        let mut g = Graph::default();
        // power(base, n) = loop n times from 1: value * base
        let (value, base, n, one) = (g.param(0, 0), g.param(1, 0), g.param(0, 1), g.int(1));
        let times = g.add(Kind::Mul, &[value, base]);
        let body = g.function(2, Type::Int, times);
        let run = g.add(Kind::Loop, &[n, one, body]);
        let power = g.function(2, Type::Int, run);
        assert_eq!(call(&mut g, power, &[2, 10]), Ok(Value::Int(1024)));
        assert_eq!(call(&mut g, power, &[-3, 3]), Ok(Value::Int(-27)));
    }

    #[test]
    fn an_error_inside_a_loop_names_the_node() {
        let mut g = Graph::default();
        let (value, step, one) = (g.param(0, 0), g.param(0, 1), g.int(1));
        let next = g.add(Kind::Add, &[step, one]);
        let hash = g.add(Kind::Mul, &[value, next]);
        let body = g.function(2, Type::Int, hash);
        let factorial = looping(&mut g, 1, body);
        let (kind, fault) = ("Mul", Fault::Overflow);
        let error = EvalError::Node { hash, kind, fault };
        assert_eq!(call(&mut g, factorial, &[21]), Err(error));
    }

    #[test]
    fn a_function_is_a_value() {
        let mut g = Graph::default();
        let one = g.int(1);
        let function = g.function(0, Type::Int, one);
        let value = g.eval(function).unwrap();
        assert_eq!(value.to_string(), format!("fn {function:?}"));
        assert_eq!(g.eval(function), Ok(value));
    }

    #[test]
    fn a_node_that_does_not_type_check_cannot_run() {
        let mut g = Graph::default();
        let one = g.int(1);
        // Put nodes into the store without a check.
        let mut put = |kind, inputs: &[Hash]| g.0.put(&Node::new(kind, inputs)).unwrap();
        let cases = [
            (
                put(
                    Kind::Param {
                        depth: 0,
                        index: 0,
                        ty: Type::Int,
                    },
                    &[],
                ),
                "Param",
            ),
            (put(Kind::Call, &[one, one]), "Call"),
            (put(Kind::Add, &[one]), "Add"),
            (put(Kind::If, &[one, one, one]), "If"),
            (put(Kind::Fn, &[one]), "Fn"),
            (put(Kind::Loop, &[one, one, one]), "Loop"),
            (
                put(
                    Kind::Signature(Signature {
                        params: vec![],
                        result: Type::Int,
                    }),
                    &[],
                ),
                "Signature",
            ),
        ];
        for (hash, kind) in cases {
            let fault = Fault::Unchecked;
            assert_eq!(g.eval(hash), Err(EvalError::Node { hash, kind, fault }));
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
