//! The tree-walking interpreter.

use devon_core::{Checker, Hash, Kind, Lookup, Node, Type, TypeError};
use std::{cell::RefCell, collections::HashMap, error::Error, fmt, rc::Rc};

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
    /// Results of nodes that read the arguments of this frame.
    cache: RefCell<HashMap<Hash, Value>>,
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
    /// The program does not type-check.
    Type(TypeError),
    /// The arguments do not match the type of the program.
    Args {
        program: Type,
    },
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
            Self::Type(error) => error.fmt(f),
            Self::Args { program } => {
                write!(f, "the arguments do not match the program type {program}")
            }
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

/// Runs nodes. Inside one run, each node is read once and each result
/// is kept, so shared nodes do not run again.
pub struct Interpreter<'a> {
    get: Lookup<'a>,
    checker: Checker<'a>,
    nodes: HashMap<Hash, Rc<(Node, Slot)>>,
    /// Results of nodes that read no parameters.
    closed: HashMap<Hash, Value>,
}

/// Where the result of a node is kept.
#[derive(Clone, Copy)]
enum Slot {
    /// Not kept: the node is cheap, or it does not type-check.
    Never,
    /// The node reads no parameters: one result for the whole run.
    Closed,
    /// The node reads parameters: one result for each frame at this depth.
    Frame(u32),
}

impl<'a> Interpreter<'a> {
    pub fn new(get: Lookup<'a>) -> Self {
        Self {
            get,
            checker: Checker::new(get),
            nodes: HashMap::new(),
            closed: HashMap::new(),
        }
    }

    /// Check a program, then run it. A function is called with `args`;
    /// any other program takes no arguments.
    pub fn run_program(&mut self, hash: Hash, args: Vec<Value>) -> Result<Value, EvalError> {
        let program = self.checker.check(hash).map_err(EvalError::Type)?;
        let given = args.iter().map(|arg| match arg {
            Value::Int(_) => Some(&Type::Int),
            Value::Bool(_) => Some(&Type::Bool),
            Value::Fn(_) => None,
        });
        let params = match &program {
            Type::Fn(signature) => &signature.params[..],
            _ => &[],
        };
        if !given.eq(params.iter().map(Some)) {
            return Err(EvalError::Args { program });
        }
        match self.eval(hash)? {
            Value::Fn(function) => self.apply(&function, args),
            value => Ok(value),
        }
    }

    /// Run a node that reads no parameters from outside.
    pub fn eval(&mut self, hash: Hash) -> Result<Value, EvalError> {
        self.run(hash, &None)
    }

    /// Run a node inside the frames of the functions around it.
    fn run(&mut self, hash: Hash, env: &Env) -> Result<Value, EvalError> {
        let loaded = self.load(hash)?;
        let (node, slot) = &*loaded;
        let frame = match slot {
            Slot::Frame(depth) => frame(env, *depth),
            _ => None,
        };
        let kept = match slot {
            Slot::Never => None,
            Slot::Closed => self.closed.get(&hash).cloned(),
            Slot::Frame(_) => frame.and_then(|f| f.cache.borrow().get(&hash).cloned()),
        };
        if let Some(value) = kept {
            return Ok(value);
        }
        let value = self.compute(hash, node, env)?;
        match (slot, frame) {
            (Slot::Closed, _) => drop(self.closed.insert(hash, value.clone())),
            (Slot::Frame(_), Some(f)) => drop(f.cache.borrow_mut().insert(hash, value.clone())),
            _ => {}
        }
        Ok(value)
    }

    /// Read a node once and decide where its result is kept.
    fn load(&mut self, hash: Hash) -> Result<Rc<(Node, Slot)>, EvalError> {
        if let Some(loaded) = self.nodes.get(&hash) {
            return Ok(loaded.clone());
        }
        let node = (self.get)(hash)
            .map_err(|e| EvalError::Store(e.to_string()))?
            .ok_or(EvalError::Missing(hash))?;
        // A leaf or a function value costs less to make than to keep.
        let cheap = node.inputs.is_empty() || node.kind == Kind::Fn;
        let slot = match self.checker.reach(hash) {
            _ if cheap => Slot::Never,
            Ok(None) => Slot::Closed,
            Ok(Some(depth)) => Slot::Frame(depth),
            Err(_) => Slot::Never,
        };
        let loaded = Rc::new((node, slot));
        self.nodes.insert(hash, loaded.clone());
        Ok(loaded)
    }

    fn compute(&mut self, hash: Hash, node: &Node, env: &Env) -> Result<Value, EvalError> {
        let kind = node.kind.name();
        let fail = |fault| EvalError::Node { hash, kind, fault };
        match &node.kind {
            Kind::Int(n) => Ok(Value::Int(*n)),
            Kind::Add | Kind::Mul | Kind::Less => {
                let (a, b) = (self.input(node, 0, env)?, self.input(node, 1, env)?);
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
            Kind::If => match self.input(node, 0, env)? {
                Value::Bool(true) => self.input(node, 1, env),
                Value::Bool(false) => self.input(node, 2, env),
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
                let arg = frame(env, *depth).and_then(|f| f.args.get(*index as usize));
                arg.cloned().ok_or_else(|| fail(Fault::Unchecked))
            }
            Kind::Call => {
                let Value::Fn(function) = self.input(node, 0, env)? else {
                    return Err(fail(Fault::Unchecked));
                };
                let args = node.inputs[1..].iter().map(|arg| self.run(*arg, env));
                let args = args.collect::<Result<_, _>>()?;
                self.apply(&function, args)
            }
            // Run the body `count` times. It gets the value so far and
            // the step number, from 0. A count below 1 runs nothing.
            Kind::Loop => {
                let (count, start) = (self.input(node, 0, env)?, self.input(node, 1, env)?);
                let (Value::Int(count), Value::Fn(body)) = (count, self.input(node, 2, env)?)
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
        let (outer, cache) = (function.env.clone(), RefCell::default());
        let frame = Frame { args, outer, cache };
        self.run(function.body, &Some(Rc::new(frame)))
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

/// The frame `depth` levels out. Depth 0 is the nearest one.
fn frame(env: &Env, depth: u32) -> Option<&Frame> {
    let mut frame = env.as_deref();
    for _ in 0..depth {
        frame = frame?.outer.as_deref();
    }
    frame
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

    /// `levels` nodes on top of `start`, each one adds the one below to itself.
    fn doubled(g: &mut Graph, start: Hash, levels: usize) -> Hash {
        (0..levels).fold(start, |below, _| g.add(Kind::Add, &[below, below]))
    }

    #[test]
    fn a_shared_node_runs_once() {
        let mut g = Graph::default();
        // Without a cache this is 2^50 additions.
        let one = g.int(1);
        let top = doubled(&mut g, one, 50);
        assert_eq!(g.eval(top), Ok(Value::Int(1 << 50)));
    }

    #[test]
    fn a_shared_node_runs_once_for_each_call() {
        let mut g = Graph::default();
        let x = g.param(0, 0);
        let top = doubled(&mut g, x, 50);
        let function = g.function(1, Type::Int, top);
        // Two calls in one run: each has its own results.
        let (a, b) = (g.int(1), g.int(3));
        let (first, second) = (
            g.add(Kind::Call, &[function, a]),
            g.add(Kind::Call, &[function, b]),
        );
        let both = g.add(Kind::Less, &[first, second]);
        assert_eq!(g.eval(first), Ok(Value::Int(1 << 50)));
        assert_eq!(g.eval(second), Ok(Value::Int(3 << 50)));
        assert_eq!(g.eval(both), Ok(Value::Bool(true)));
    }

    #[test]
    fn a_loop_keeps_what_does_not_change_between_steps() {
        let mut g = Graph::default();
        // slow(base, n) = loop n times from 0: value + big(base),
        // where big(base) is 2^40 additions without a cache.
        let (value, base, n, zero) = (g.param(0, 0), g.param(1, 0), g.param(0, 1), g.int(0));
        let big = doubled(&mut g, base, 40);
        let sum = g.add(Kind::Add, &[value, big]);
        let body = g.function(2, Type::Int, sum);
        let run = g.add(Kind::Loop, &[n, zero, body]);
        let slow = g.function(2, Type::Int, run);
        assert_eq!(call(&mut g, slow, &[1, 1000]), Ok(Value::Int(1000 << 40)));
    }

    #[test]
    fn each_node_is_read_a_fixed_number_of_times() {
        let mut g = Graph::default();
        let one = g.int(1);
        let top = doubled(&mut g, one, 50);
        let reads = RefCell::new(0);
        let get = |h| {
            *reads.borrow_mut() += 1;
            g.0.node(h)
        };
        assert_eq!(Interpreter::new(&get).eval(top), Ok(Value::Int(1 << 50)));
        // 51 nodes: once for the check, once for the run.
        assert_eq!(*reads.borrow(), 102);
    }

    fn run(g: &Graph, hash: Hash, args: &[Value]) -> Result<Value, EvalError> {
        Interpreter::new(&|h| g.0.node(h)).run_program(hash, args.to_vec())
    }

    #[test]
    fn a_program_runs_with_arguments() {
        let mut g = Graph::default();
        let (p0, p1) = (g.param(0, 0), g.param(0, 1));
        let sum = g.add(Kind::Add, &[p0, p1]);
        let add = g.function(2, Type::Int, sum);
        assert_eq!(
            run(&g, add, &[Value::Int(2), Value::Int(3)]),
            Ok(Value::Int(5))
        );

        // A program that is not a function takes no arguments.
        let (two, three) = (g.int(2), g.int(3));
        let five = g.add(Kind::Add, &[two, three]);
        assert_eq!(run(&g, five, &[]), Ok(Value::Int(5)));
        // A function with no parameters is called too.
        let constant = g.function(0, Type::Int, five);
        assert_eq!(run(&g, constant, &[]), Ok(Value::Int(5)));
    }

    #[test]
    fn wrong_arguments_are_rejected() {
        let mut g = Graph::default();
        let (p0, p1, five) = (g.param(0, 0), g.param(0, 1), g.int(5));
        let sum = g.add(Kind::Add, &[p0, p1]);
        let add = g.function(2, Type::Int, sum);
        let program = Type::function([Type::Int, Type::Int], Type::Int);
        let error = EvalError::Args { program };
        let text = "the arguments do not match the program type Fn(Int, Int) -> Int";
        assert_eq!(error.to_string(), text);

        assert_eq!(run(&g, add, &[Value::Int(2)]).as_ref(), Err(&error));
        assert_eq!(run(&g, add, &[]).as_ref(), Err(&error));
        assert_eq!(
            run(&g, add, &[Value::Int(2), Value::Bool(true)]),
            Err(error)
        );
        let error = EvalError::Args { program: Type::Int };
        assert_eq!(run(&g, five, &[Value::Int(1)]), Err(error));
    }

    #[test]
    fn every_error_shows_the_hash_and_kind_of_the_failed_node() {
        let mut g = Graph::default();
        // A type error: a parameter outside every function.
        let hash = g.param(0, 0);
        let text = format!("Param {hash:?}: parameter (0, 0) is outside every Fn");
        assert_eq!(run(&g, hash, &[]).unwrap_err().to_string(), text);

        // A type error in a node that was stored without a check.
        let one = g.int(1);
        let hash = g.0.put(&Node::new(Kind::Add, [one])).unwrap();
        let top = g.0.put(&Node::new(Kind::Mul, [hash, one])).unwrap();
        let text = format!("Add {hash:?}: needs 2 inputs, but has 1");
        assert_eq!(run(&g, top, &[]).unwrap_err().to_string(), text);

        // A run error: overflow deep inside a call.
        let (x, max) = (g.param(0, 0), g.int(i64::MAX));
        let hash = g.add(Kind::Add, &[x, max]);
        let function = g.function(1, Type::Int, hash);
        let text = format!("Add {hash:?}: the result does not fit in 64 bits");
        assert_eq!(
            run(&g, function, &[Value::Int(1)]).unwrap_err().to_string(),
            text
        );
        assert_eq!(
            run(&g, function, &[Value::Int(-1)]),
            Ok(Value::Int(i64::MAX - 1))
        );

        // A node that is not stored.
        let gone = Node::new(Kind::Int(9), []).hash();
        let text = format!("node {gone:?} is not in the store");
        assert_eq!(run(&g, gone, &[]).unwrap_err().to_string(), text);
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
