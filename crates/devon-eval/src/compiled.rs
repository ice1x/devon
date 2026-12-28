//! Compiled mode: Rust code made from the graph.
//!
//! `generate` writes one Rust function for each node of a program. The
//! functions call the small runtime in this file. It shares the values
//! and the rules with the interpreter, so both modes give the same
//! results.

use crate::{Body, Closure, Fault, Frame, frame, host, strict};
pub use crate::{Env, EvalError, Value};
use devon_core::{Checker, Hash, Kind, Lookup, Node, Signature, StoreError, Type};
use std::{cell::OnceCell, collections::HashMap, fmt::Write, process::ExitCode, rc::Rc};

pub type R = Result<Value, EvalError>;

/// The code of one node.
pub type Code = fn(&Env) -> R;

/// The kept result of a node that reads no parameters.
pub type Kept = OnceCell<Value>;

/// A node inside compiled code.
pub struct Site {
    hash: Hash,
    kind: Kind,
}

/// The table of nodes of a compiled program, from their bytes.
pub fn sites(nodes: &[&[u8]]) -> Vec<Site> {
    let site = |bytes: &&[u8]| {
        let node = Node::from_bytes(bytes).expect("the bytes were made by Devon");
        let (hash, kind) = (node.hash(), node.kind);
        Site { hash, kind }
    };
    nodes.iter().map(site).collect()
}

impl Site {
    fn fail(&self, fault: Fault) -> EvalError {
        let (hash, kind) = (self.hash, self.kind.name());
        EvalError::Node { hash, kind, fault }
    }

    pub fn strict(&self, inputs: &[Value]) -> R {
        strict(&self.kind, inputs).map_err(|fault| self.fail(fault))
    }

    pub fn truth(&self, value: Value) -> Result<bool, EvalError> {
        match value {
            Value::Bool(truth) => Ok(truth),
            _ => Err(self.fail(Fault::Unchecked)),
        }
    }

    pub fn param(&self, env: &Env) -> R {
        let arg = match self.kind {
            Kind::Param { depth, index, .. } => {
                frame(env, depth).and_then(|frame| frame.args.get(index as usize))
            }
            _ => None,
        };
        arg.cloned().ok_or_else(|| self.fail(Fault::Unchecked))
    }

    /// `Self`: the function value that made the frame at its depth.
    pub fn me(&self, env: &Env) -> R {
        let frame = match self.kind {
            Kind::Recur { depth, .. } => frame(env, depth),
            _ => None,
        };
        frame
            .map(Frame::me)
            .ok_or_else(|| self.fail(Fault::Unchecked))
    }

    fn closure(&self, body: Body, env: Env) -> R {
        let function = self.hash;
        Ok(Value::Fn(Rc::new(Closure {
            function,
            body,
            env,
        })))
    }

    pub fn function(&self, body: Code, env: &Env) -> R {
        self.closure(Body::Code(body), env.clone())
    }

    /// An external node with a binding to this host function.
    pub fn bound(&self, function: &str) -> R {
        match host(function) {
            Some((_, call)) => self.closure(Body::Host(call), None),
            None => self.unbound(),
        }
    }

    pub fn unbound(&self) -> R {
        Err(self.fail(Fault::External))
    }

    pub fn call(&self, function: Value, args: Vec<Value>) -> R {
        match function {
            Value::Fn(function) => apply(&function, args),
            _ => Err(self.fail(Fault::Unchecked)),
        }
    }

    /// `Match`: only the branch of the case that happened runs.
    pub fn pick(&self, value: Value, first: impl FnOnce() -> R, second: impl FnOnce() -> R) -> R {
        let (branch, value) = match value {
            Value::Option(Some(value)) | Value::Result(Ok(value)) => (first()?, value),
            Value::Option(None) => return second(),
            Value::Result(Err(error)) => (second()?, error),
            _ => return Err(self.fail(Fault::Unchecked)),
        };
        self.call(branch, vec![Rc::unwrap_or_clone(value)])
    }

    /// `Switch`: only the function of the case runs.
    pub fn switch(&self, value: Value, branches: &[Code], env: &Env) -> R {
        let Value::Case(index, value) = value else {
            return Err(self.fail(Fault::Unchecked));
        };
        let branch = branches[index as usize](env)?;
        self.call(branch, vec![Rc::unwrap_or_clone(value)])
    }

    /// `And`, `Or`: the second input runs only if the first does not decide.
    pub fn logic(&self, first: Value, second: impl FnOnce() -> R) -> R {
        match self.truth(first)? {
            first if first == (self.kind == Kind::Or) => Ok(Value::Bool(first)),
            _ => second(),
        }
    }

    /// `Loop`: the body gets the value so far and the step, from 0.
    pub fn repeat(&self, count: Value, start: Value, body: Value) -> R {
        let (Value::Int(count), Value::Fn(body)) = (count, body) else {
            return Err(self.fail(Fault::Unchecked));
        };
        (0..count).try_fold(start, |value, step| {
            apply(&body, vec![value, Value::Int(step)])
        })
    }

    /// `Fold`: the body gets the value so far and each item, from the first.
    pub fn fold(&self, list: Value, start: Value, body: Value) -> R {
        let (Value::List(items), Value::Fn(body)) = (list, body) else {
            return Err(self.fail(Fault::Unchecked));
        };
        items
            .iter()
            .try_fold(start, |value, item| apply(&body, vec![value, item.clone()]))
    }

    /// The `Int` in a value.
    pub fn whole(&self, value: Value) -> Result<i64, EvalError> {
        match value {
            Value::Int(n) => Ok(n),
            _ => Err(self.fail(Fault::Unchecked)),
        }
    }

    /// The items of a list.
    pub fn items(&self, value: Value) -> Result<Rc<[Value]>, EvalError> {
        match value {
            Value::List(items) => Ok(items),
            _ => Err(self.fail(Fault::Unchecked)),
        }
    }

    /// An `Int` rule in typed code: `done` is its result, or `None` when
    /// it does not fit. Then the rule of the node gives the same error as
    /// in the interpreter.
    pub fn int(&self, a: i64, b: i64, done: Option<i64>) -> Result<i64, EvalError> {
        match done {
            Some(n) => Ok(n),
            None => self.whole(self.strict(&[Value::Int(a), Value::Int(b)])?),
        }
    }

    /// Keep one result for each frame at this depth.
    pub fn framed(&self, env: &Env, depth: u32, run: impl FnOnce() -> R) -> R {
        let Some(frame) = frame(env, depth) else {
            return run();
        };
        if let Some(value) = frame.cache.borrow().get(&self.hash) {
            return Ok(value.clone());
        }
        let value = run()?;
        frame.cache.borrow_mut().insert(self.hash, value.clone());
        Ok(value)
    }
}

fn apply(function: &Closure, args: Vec<Value>) -> R {
    // Compiled code has no node bodies: every function in it is code.
    function.apply(args, &mut |hash, _| Err(EvalError::Missing(hash)))
}

/// Keep one result for the whole run.
pub fn once(kept: &'static std::thread::LocalKey<Kept>, run: impl FnOnce() -> R) -> R {
    if let Some(value) = kept.with(|kept| kept.get().cloned()) {
        return Ok(value);
    }
    let value = run()?;
    // This fails only if `run` kept the value first; code is pure, so it is the same value.
    kept.with(|kept| kept.set(value.clone())).ok();
    Ok(value)
}

/// Read the arguments by the types of the parameters, run the program.
fn run(signature: &[u8], program: Code, args: &[impl AsRef<str>]) -> Result<Value, String> {
    let params = match Node::from_bytes(signature).map(|node| node.kind) {
        Ok(Kind::Signature(signature)) => signature.params,
        _ => vec![],
    };
    let args = params.iter().zip(args);
    let args: Result<Vec<_>, _> = args
        .map(|(ty, text)| Value::parse(ty, text.as_ref()))
        .collect();
    let args = args.map_err(|error| error.to_string())?;
    let value = program(&None).map_err(|error| error.to_string())?;
    match value {
        Value::Fn(function) => apply(&function, args).map_err(|error| error.to_string()),
        value => Ok(value),
    }
}

/// The `main` of a compiled program: read the arguments by the types
/// of the parameters, run the program, print the result.
pub fn start(signature: &[u8], program: Code) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(signature, program, &args) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// The `main` of the test kit: one line for each case, a result or an
/// error, with a back slash and a new line written as two characters.
pub fn kit(cases: &[(&[u8], Code, &[&str])]) {
    for (signature, program, args) in cases {
        let line = run(signature, *program, args)
            .map_or_else(|error| format!("error: {error}"), |value| value.to_string());
        println!("{}", line.replace('\\', "\\\\").replace('\n', "\\n"));
    }
}

/// The inputs of a node that are values. A signature is not one.
fn values(node: &Node) -> &[Hash] {
    match node.kind {
        Kind::Fn => node.inputs.get(1..).unwrap_or(&[]),
        Kind::External(_) => &[],
        _ => &node.inputs,
    }
}

/// The nodes of some programs, inputs first, and how many times each is read.
struct Program<'a> {
    get: Lookup<'a>,
    nodes: Vec<(Hash, Node)>,
    index: HashMap<Hash, usize>,
    uses: HashMap<Hash, u32>,
}

impl Program<'_> {
    fn visit(&mut self, hash: Hash) -> Result<(), EvalError> {
        *self.uses.entry(hash).or_default() += 1;
        if self.index.contains_key(&hash) {
            return Ok(());
        }
        let node = (self.get)(hash).map_err(|error| EvalError::Store(error.to_string()))?;
        let node = node.ok_or(EvalError::Missing(hash))?;
        values(&node)
            .iter()
            .try_for_each(|input| self.visit(*input))?;
        self.index.insert(hash, self.nodes.len());
        self.nodes.push((hash, node));
        Ok(())
    }
}

/// Where compiled code keeps the result of a node.
pub enum Keep {
    No,
    /// One result for the whole run.
    Run,
    /// One result for each frame at this depth.
    Frame(u32),
}

/// One node of a plan: function number `i` of the generated code.
pub struct Step {
    pub hash: Hash,
    pub node: Node,
    /// The numbers of the inputs that are values.
    pub inputs: Vec<usize>,
    pub keep: Keep,
}

/// What every target language needs to write code for some programs:
/// their nodes, inputs first, and the number and type of each program.
pub type Plan = (Vec<Step>, Vec<(usize, Type)>);

pub fn plan(get: Lookup, programs: &[Hash]) -> Result<Plan, EvalError> {
    let mut checker = Checker::new(get);
    let (nodes, index, uses) = (vec![], HashMap::new(), HashMap::new());
    let mut all = Program {
        get,
        nodes,
        index,
        uses,
    };
    let mut roots = vec![];
    for program in programs {
        let ty = checker.check(*program).map_err(EvalError::Type)?;
        all.visit(*program)?;
        roots.push((all.index[program], ty));
    }
    let Program {
        nodes, index, uses, ..
    } = all;
    let step = |(hash, node): (Hash, Node)| {
        let inputs: Vec<_> = values(&node).iter().map(|input| index[input]).collect();
        // Keep a result where the interpreter keeps it and it can be
        // asked for again: a node read once in its own frame runs once.
        let cheap = inputs.is_empty() || node.kind == Kind::Fn;
        let keep = match checker.reach(hash) {
            Ok(None) if !cheap => Keep::Run,
            Ok(Some(depth)) if !cheap && (depth > 0 || uses[&hash] > 1) => Keep::Frame(depth),
            _ => Keep::No,
        };
        Step {
            hash,
            node,
            inputs,
            keep,
        }
    };
    Ok((nodes.into_iter().map(step).collect(), roots))
}

/// Gives the function that an external node is bound to, if there is one.
pub type Bound<'a> = &'a dyn Fn(Hash) -> Result<Option<String>, StoreError>;

/// The Rust source of a program. `bound` gives the name of the host
/// function that an external node is bound to. The same program and
/// bindings always give the same source.
pub fn generate(get: Lookup, program: Hash, bound: Bound) -> Result<String, EvalError> {
    let (mut out, roots) = functions(get, &[program], bound)?;
    let (root, ty) = &roots[0];
    let signature = signature(ty);
    writeln!(
        out,
        "fn main() -> std::process::ExitCode {{\n    start(&{signature:?}, n{root})\n}}"
    )
    .unwrap();
    Ok(out)
}

/// The source of the test kit: each program and the text of its arguments.
pub fn generate_kit(get: Lookup, cases: &[(Hash, Vec<String>)]) -> Result<String, EvalError> {
    let programs: Vec<_> = cases.iter().map(|(program, _)| *program).collect();
    let (mut out, roots) = functions(get, &programs, &|_| Ok(None))?;
    out += "fn main() {\n    kit(&[\n";
    for ((root, ty), (_, args)) in roots.iter().zip(cases) {
        writeln!(out, "        (&{:?}, n{root}, &{args:?}),", signature(ty)).unwrap();
    }
    out += "    ]);\n}\n";
    Ok(out)
}

/// The bytes of a program's signature node, or none if it is a value.
fn signature(ty: &Type) -> Vec<u8> {
    match ty {
        Type::Fn(signature) => {
            Node::new(Kind::Signature(Signature::clone(signature)), []).to_bytes()
        }
        _ => vec![],
    }
}

/// The Rust type of each node that has typed code: `i64` or `bool`.
/// Only plain rules on `Int` and `Bool` have it, and a parameter only
/// if it is one of the two `Int`s of a loop body.
fn typed(get: Lookup, steps: &[Step]) -> Result<Vec<Option<&'static str>>, EvalError> {
    let mut checker = Checker::new(get);
    let mut types: Vec<Option<&'static str>> = vec![];
    for step in steps {
        let ty = checker.check_part(step.hash).map(|checked| checked.ty);
        let ty = match ty {
            Ok(Type::Int) => "i64",
            Ok(Type::Bool) => "bool",
            _ => {
                types.push(None);
                continue;
            }
        };
        let of: Vec<_> = step.inputs.iter().map(|input| types[*input]).collect();
        let all = |want| of.iter().all(|ty| *ty == Some(want));
        let fits = match step.node.kind {
            Kind::Int(_) | Kind::Bool(_) => true,
            Kind::Param {
                depth: 0, index, ..
            } => index < 2 && ty == "i64",
            Kind::Add | Kind::Sub | Kind::Mul | Kind::Less => all("i64"),
            Kind::Equal => all("i64") || all("bool"),
            Kind::Not | Kind::And | Kind::Or => all("bool"),
            Kind::If => of[0] == Some("bool") && of[1] == Some(ty) && of[2] == Some(ty),
            _ => false,
        };
        types.push(fits.then_some(ty));
    }
    Ok(types)
}

/// The body of the typed function of a node, if it has one.
fn typed_code(i: usize, step: &Step, typed: &[Option<&str>]) -> Option<String> {
    typed[i]?;
    let t = |at: usize| format!("t{}(p)", step.inputs[at]);
    let rule = |op: &str| {
        format!(
            "let (a, b) = ({}?, {}?);\n    T[{i}].int(a, b, a.{op}(b))",
            t(0),
            t(1)
        )
    };
    Some(match &step.node.kind {
        Kind::Int(n) => format!("Ok({n}_i64)"),
        Kind::Bool(b) => format!("Ok({b})"),
        Kind::Param { index, .. } => format!("Ok(p[{index}])"),
        Kind::Add => rule("checked_add"),
        Kind::Sub => rule("checked_sub"),
        Kind::Mul => rule("checked_mul"),
        Kind::Less => format!("Ok({}? < {}?)", t(0), t(1)),
        Kind::Equal => format!("Ok({}? == {}?)", t(0), t(1)),
        Kind::Not => format!("Ok(!{}?)", t(0)),
        Kind::And => format!("Ok({}? && {}?)", t(0), t(1)),
        Kind::Or => format!("Ok({}? || {}?)", t(0), t(1)),
        Kind::If => format!("if {}? {{ {} }} else {{ {} }}", t(0), t(1), t(2)),
        _ => return None,
    })
}

/// The table and one function for each node of some programs.
fn functions(
    get: Lookup,
    programs: &[Hash],
    bound: Bound,
) -> Result<(String, Vec<(usize, Type)>), EvalError> {
    let (steps, roots) = plan(get, programs)?;
    let mut out = String::from(
        "// Made by Devon. Do not edit.\n#![allow(unused_variables, dead_code)]\nuse devon_eval::compiled::*;\n\n\
         static T: std::sync::LazyLock<Vec<Site>> = std::sync::LazyLock::new(|| {\n    sites(&[\n",
    );
    for step in &steps {
        writeln!(out, "        &{:?},", step.node.to_bytes()).unwrap();
    }
    out += "    ])\n});\n\n";
    let typed = typed(get, &steps)?;
    for (i, step) in steps.iter().enumerate() {
        if let Some(code) = typed_code(i, step, &typed) {
            let ty = typed[i].unwrap_or_default();
            writeln!(
                out,
                "fn t{i}(p: &[i64; 2]) -> Result<{ty}, EvalError> {{\n    {code}\n}}\n"
            )
            .unwrap();
        }
    }
    for (
        i,
        Step {
            hash,
            node,
            inputs,
            keep,
        },
    ) in steps.iter().enumerate()
    {
        let code = |input: usize| format!("n{}", inputs[input]);
        let run = |from: usize| {
            let inputs = inputs[from..].iter().map(|input| format!("n{input}(e)?"));
            inputs.collect::<Vec<_>>().join(", ")
        };
        let body = match &node.kind {
            Kind::Int(_)
            | Kind::Bool(_)
            | Kind::Text(_)
            | Kind::Decimal(_)
            | Kind::Date(_)
            | Kind::DateTime(_)
            | Kind::Duration(_)
            | Kind::Add
            | Kind::Sub
            | Kind::Div { .. }
            | Kind::Not
            | Kind::DateOf
            | Kind::Year
            | Kind::Month
            | Kind::Day
            | Kind::Weekday
            | Kind::AddMonths
            | Kind::Length
            | Kind::Slice
            | Kind::Contains
            | Kind::List(_)
            | Kind::Size
            | Kind::Sort
            | Kind::Map(_)
            | Kind::Put
            | Kind::Lookup
            | Kind::Keys
            | Kind::Get
            | Kind::Append
            | Kind::Split
            | Kind::Join
            | Kind::Tuple
            | Kind::Field(_)
            | Kind::ToDecimal
            | Kind::ToInt
            | Kind::Amount
            | Kind::Currency
            | Kind::Show
            | Kind::Parse(_)
            | Kind::Mul
            | Kind::Less
            | Kind::Equal
            | Kind::Money(_)
            | Kind::Round { .. }
            | Kind::Some
            | Kind::Case { .. }
            | Kind::None(_)
            | Kind::Ok(_)
            | Kind::Err(_) => format!("T[{i}].strict(&[{}])", run(0)),
            Kind::If => {
                let (truth, yes, no) = (code(0), code(1), code(2));
                format!("if T[{i}].truth({truth}(e)?)? {{ {yes}(e) }} else {{ {no}(e) }}")
            }
            Kind::And | Kind::Or => {
                let (first, second) = (code(0), code(1));
                format!("T[{i}].logic({first}(e)?, || {second}(e))")
            }
            Kind::Match => {
                let (value, first, second) = (code(0), code(1), code(2));
                format!("T[{i}].pick({value}(e)?, || {first}(e), || {second}(e))")
            }
            Kind::Switch => {
                let branches: Vec<_> = (1..inputs.len()).map(code).collect();
                format!(
                    "T[{i}].switch({}(e)?, &[{}], e)",
                    code(0),
                    branches.join(", ")
                )
            }
            Kind::Fn => format!("T[{i}].function({}, e)", code(0)),
            Kind::Param { .. } => format!("T[{i}].param(e)"),
            Kind::Recur { .. } => format!("T[{i}].me(e)"),
            Kind::Call => format!("T[{i}].call({}(e)?, vec![{}])", code(0), run(1)),
            // A body of `Int`s that reads only its own parameters runs
            // as a Rust loop.
            Kind::Loop
                if steps[inputs[2]].node.kind == Kind::Fn
                    && typed[steps[inputs[2]].inputs[0]] == Some("i64") =>
            {
                let (count, start, body) = (code(0), code(1), steps[inputs[2]].inputs[0]);
                format!(
                    "let (count, start) = (T[{i}].whole({count}(e)?)?, T[{i}].whole({start}(e)?)?);\n    \
                     (0..count).try_fold(start, |value, step| t{body}(&[value, step])).map(Value::Int)"
                )
            }
            Kind::Loop => format!("T[{i}].repeat({})", run(0)),
            // A typed body over a list of `Int`s is an iterator fold.
            Kind::Fold
                if steps[inputs[2]].node.kind == Kind::Fn
                    && typed[steps[inputs[2]].inputs[0]] == Some("i64")
                    && Checker::new(get)
                        .check_part(steps[inputs[0]].hash)
                        .is_ok_and(|list| list.ty == Type::List(Box::new(Type::Int))) =>
            {
                let (list, start, body) = (code(0), code(1), steps[inputs[2]].inputs[0]);
                format!(
                    "let (items, start) = (T[{i}].items({list}(e)?)?, T[{i}].whole({start}(e)?)?);\n    \
                     items.iter().try_fold(start, |value, item| t{body}(&[value, T[{i}].whole(item.clone())?])).map(Value::Int)"
                )
            }
            Kind::Fold => format!("T[{i}].fold({})", run(0)),
            Kind::External(_) => {
                match bound(*hash).map_err(|error| EvalError::Store(error.to_string()))? {
                    Some(function) => format!("T[{i}].bound({function:?})"),
                    None => format!("T[{i}].unbound()"),
                }
            }
            Kind::Signature(_) | Kind::Binding { .. } | Kind::Route(_) => {
                let (hash, kind, fault) = (*hash, node.kind.name(), Fault::Unchecked);
                return Err(EvalError::Node { hash, kind, fault });
            }
        };
        let body = match keep {
            Keep::No => body,
            Keep::Run => format!(
                "thread_local!(static K: Kept = const {{ Kept::new() }});\n    once(&K, || {body})"
            ),
            Keep::Frame(depth) => format!("T[{i}].framed(e, {depth}, || {body})"),
        };
        writeln!(
            out,
            "// {} {hash}\nfn n{i}(e: &Env) -> R {{\n    {body}\n}}\n",
            node.kind.name()
        )
        .unwrap();
    }
    Ok((out, roots))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Graph;
    use devon_core::External;
    use devon_store::NodeStore;
    use std::cell::Cell;
    use std::sync::LazyLock;

    fn source(g: &Graph, program: Hash) -> Result<String, EvalError> {
        generate(&|hash| g.0.node(hash), program, &|_| Ok(None))
    }

    /// The body of the function of node `index`.
    fn body(source: &str, index: usize) -> &str {
        let start = format!("fn n{index}(e: &Env) -> R {{\n    ");
        let rest = source.split_once(&start).unwrap().1;
        rest.split_once("\n}\n").unwrap().0
    }

    #[test]
    fn the_source_has_one_function_for_each_node() {
        let mut g = Graph::default();
        let x = g.param(0, 0);
        let sum = g.add(Kind::Add, &[x, x]);
        let twice = g.function(1, Type::Int, sum);
        let seven = g.int(7);
        let call = g.add(Kind::Call, &[twice, seven]);

        let text = source(&g, call).unwrap();
        let want = [
            "T[0].param(e)",
            "T[1].strict(&[n0(e)?, n0(e)?])",
            "T[2].function(n1, e)",
            "T[3].strict(&[])",
            "thread_local!(static K: Kept = const { Kept::new() });\n    \
             once(&K, || T[4].call(n2(e)?, vec![n3(e)?]))",
        ];
        for (index, want) in want.iter().enumerate() {
            assert_eq!(body(&text, index), *want);
        }
        assert_eq!(
            text.matches("\nfn n").count(),
            want.len(),
            "the signature has no code"
        );
        assert!(text.contains(&format!("// Call {call}\n")), "{text}");
        assert!(text.ends_with("    start(&[], n4)\n}\n"), "{text}");
        assert_eq!(
            source(&g, call).unwrap(),
            text,
            "the same program gives the same source"
        );
        // The table has the bytes of each node, so it has their hashes.
        assert!(text.contains(&format!(
            "        &{:?},\n",
            Node::new(Kind::Int(7), []).to_bytes()
        )));

        // A function as a program: `start` gets the types of its parameters.
        let text = source(&g, twice).unwrap();
        let signature = Signature {
            params: vec![Type::Int],
            result: Type::Int,
        };
        let signature = Node::new(Kind::Signature(signature), []).to_bytes();
        assert!(
            text.ends_with(&format!("    start(&{signature:?}, n2)\n}}\n")),
            "{text}"
        );
    }

    #[test]
    fn a_result_is_kept_only_where_it_can_be_asked_for_again() {
        let mut g = Graph::default();
        let x = g.param(0, 0);
        let square = g.add(Kind::Mul, &[x, x]);
        // Read two times in one frame: kept in that frame.
        let sum = g.add(Kind::Add, &[square, square]);
        let shared = g.function(1, Type::Int, sum);
        let text = source(&g, shared).unwrap();
        assert_eq!(
            body(&text, 1),
            "T[1].framed(e, 0, || T[1].strict(&[n0(e)?, n0(e)?]))"
        );
        assert_eq!(body(&text, 2), "T[2].strict(&[n1(e)?, n1(e)?])");

        // Read one time, but from an inner function that runs many
        // times: kept in the outer frame.
        let (outer, value) = (g.param(1, 0), g.param(0, 0));
        let square = g.add(Kind::Mul, &[outer, outer]);
        let next = g.add(Kind::Add, &[value, square]);
        let step = g.function(2, Type::Int, next);
        let (count, start) = (g.int(3), g.int(0));
        let all = g.add(Kind::Loop, &[count, start, step]);
        let program = g.function(1, Type::Int, all);
        let text = source(&g, program).unwrap();
        assert!(
            text.contains("    T[4].framed(e, 1, || T[4].strict(&[n3(e)?, n3(e)?]))\n"),
            "{text}"
        );
        assert!(
            text.contains("    T[7].repeat(n0(e)?, n1(e)?, n6(e)?)\n"),
            "{text}"
        );
    }

    #[test]
    fn a_loop_of_ints_is_a_rust_loop() {
        // sum_to(n) = Loop(n, 0, fn(total, i) = total + i)
        let mut g = Graph::default();
        let (total, i) = (g.param(0, 0), g.param(0, 1));
        let sum = g.add(Kind::Add, &[total, i]);
        let step = g.function(2, Type::Int, sum);
        let zero = g.int(0);
        let all = g.add(Kind::Loop, &[total, zero, step]);
        let program = g.function(1, Type::Int, all);
        let text = source(&g, program).unwrap();
        // Typed code: `i64` in place of `Value`, and a `for` loop.
        assert!(text.contains("fn t3(p: &[i64; 2]) -> Result<i64, EvalError> {\n    let (a, b) = (t0(p)?, t2(p)?);"), "{text}");
        assert!(
            text.contains("fn t2(p: &[i64; 2]) -> Result<i64, EvalError> {\n    Ok(p[1])"),
            "{text}"
        );
        assert!(
            text.contains("(0..count).try_fold(start, |value, step| t3(&[value, step]))"),
            "{text}"
        );
    }

    #[test]
    fn a_fold_of_ints_is_an_iterator_fold() {
        // Fold([1, 2], 0, fn(sum, item) = sum + item)
        let mut g = Graph::default();
        let (one, two) = (g.int(1), g.int(2));
        let list = g.add(Kind::List(Type::Int), &[one, two]);
        let zero = g.int(0);
        let (sum, item) = (g.param(0, 0), g.param(0, 1));
        let add = g.add(Kind::Add, &[sum, item]);
        let step = g.function(2, Type::Int, add);
        let all = g.add(Kind::Fold, &[list, zero, step]);
        let text = source(&g, all).unwrap();
        assert!(
            text.contains("items.iter().try_fold(start, |value, item| t6(&[value, T[8].whole(item.clone())?]))"),
            "{text}"
        );
    }

    #[test]
    fn control_nodes_and_external_nodes_have_their_own_code() {
        let mut g = Graph::default();
        let (one, two) = (g.int(1), g.int(2));
        let less = g.add(Kind::Less, &[one, two]);
        let pick = g.add(Kind::If, &[less, one, two]);
        let text = source(&g, pick).unwrap();
        assert!(
            text.contains("|| if T[3].truth(n2(e)?)? { n0(e) } else { n1(e) })"),
            "{text}"
        );

        let some = g.add(Kind::Some, &[one]);
        let x = g.param(0, 0);
        let same = g.function(1, Type::Int, x);
        let open = g.add(Kind::Match, &[some, same, two]);
        let text = source(&g, open).unwrap();
        assert!(
            text.contains("|| T[5].pick(n1(e)?, || n3(e), || n4(e)))"),
            "{text}"
        );

        let signature = Signature {
            params: vec![Type::Text],
            result: Type::Int,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let (package, version, symbol) = ("rust-std".into(), "1".into(), "len".into());
        let external = External {
            package,
            version,
            symbol,
            lock: [0; 32],
        };
        let external = g.add(Kind::External(Box::new(external)), &[signature]);
        let text = source(&g, external).unwrap();
        assert_eq!(body(&text, 0), "T[0].unbound()");
        let bound = |hash| Ok((hash == external).then(|| "text.length".to_string()));
        let text = generate(&|hash| g.0.node(hash), external, &bound).unwrap();
        assert_eq!(body(&text, 0), "T[0].bound(\"text.length\")");
        let lost = generate(&|hash| g.0.node(hash), external, &|_| {
            Err("disk is gone".into())
        });
        assert_eq!(lost, Err(EvalError::Store("disk is gone".into())));
    }

    #[test]
    fn only_a_checked_program_gets_source() {
        let mut g = Graph::default();
        let x = g.param(0, 0);
        assert!(matches!(source(&g, x), Err(EvalError::Type(_))));
        let gone = Node::new(Kind::Int(1), []).hash();
        assert!(matches!(source(&g, gone), Err(EvalError::Type(_))));
    }

    // The code below is written the way `generate` writes it.
    static T: LazyLock<Vec<Site>> = LazyLock::new(|| {
        let (depth, index, ty) = (0, 0, Type::Int);
        let kinds = [
            Kind::Param { depth, index, ty },
            Kind::Int(1),
            Kind::Add,
            Kind::Mul,
            Kind::Fn,
            Kind::Call,
            Kind::Loop,
            Kind::If,
            Kind::Match,
        ];
        let nodes: Vec<_> = kinds
            .into_iter()
            .map(|kind| Node::new(kind, []).to_bytes())
            .collect();
        sites(&nodes.iter().map(Vec::as_slice).collect::<Vec<_>>())
    });

    thread_local!(static RUNS: Cell<u32> = const { Cell::new(0) });

    fn count() {
        RUNS.set(RUNS.get() + 1);
    }

    fn x(e: &Env) -> R {
        T[0].param(e)
    }

    fn one(_: &Env) -> R {
        T[1].strict(&[])
    }

    /// x + 1
    fn next(e: &Env) -> R {
        let run = || (count(), T[2].strict(&[x(e)?, one(e)?])).1;
        T[2].framed(e, 0, run)
    }

    /// (x + 1) * (x + 1)
    fn square(e: &Env) -> R {
        T[3].strict(&[next(e)?, next(e)?])
    }

    fn text(value: R) -> String {
        value.map_or_else(|error| error.to_string(), |value| value.to_string())
    }

    #[test]
    fn the_runtime_calls_functions_and_keeps_results() {
        let e = &None;
        let function = T[4].function(square, e).unwrap();
        let call = |arg| text(T[5].call(function.clone(), vec![Value::Int(arg)]));
        assert_eq!(call(4), "25");
        assert_eq!(RUNS.get(), 1, "x + 1 is read two times and runs once");
        assert_eq!(call(-1), "0");
        assert_eq!(RUNS.get(), 2, "a new call is a new frame");
        let hash = Node::new(Kind::Add, []).hash();
        let overflow = format!("Add {hash:?}: the result does not fit in its type");
        assert_eq!(call(i64::MAX), overflow);

        // Loop: the body gets the value so far and the step.
        let step = T[4].function(next, e).unwrap();
        assert_eq!(
            text(T[6].repeat(Value::Int(3), Value::Int(10), step.clone())),
            "13"
        );
        assert_eq!(
            text(T[6].repeat(Value::Int(-3), Value::Int(10), step.clone())),
            "10"
        );

        // Match: only one branch runs.
        let some = Value::Option(Some(Value::Int(4).into()));
        let never = || panic!("this branch must not run");
        assert_eq!(text(T[8].pick(some, || Ok(function.clone()), never)), "25");
        assert_eq!(text(T[8].pick(Value::Option(None), never, || one(e))), "1");
        let error = Value::Result(Err(Value::Int(1).into()));
        assert_eq!(text(T[8].pick(error, never, || Ok(step.clone()))), "2");

        assert_eq!(T[7].truth(Value::Bool(true)), Ok(true));
        let hash = Node::new(Kind::If, []).hash();
        let unchecked = format!("If {hash:?}: the node does not type-check");
        assert_eq!(text(T[7].truth(Value::Int(1)).map(Value::Bool)), unchecked);
        assert!(text(T[5].call(Value::Int(1), vec![])).ends_with("does not type-check"));
        assert!(
            text(x(e)).ends_with("does not type-check"),
            "no frame, no parameter"
        );
    }

    #[test]
    fn a_closed_result_is_kept_for_the_whole_run() {
        thread_local!(static K: Kept = const { Kept::new() });
        thread_local!(static CALLS: Cell<i64> = const { Cell::new(0) });
        let run = || {
            CALLS.set(CALLS.get() + 1);
            match CALLS.get() {
                1 => T[2].strict(&[Value::Int(i64::MAX), Value::Int(1)]),
                calls => Ok(Value::Int(calls)),
            }
        };
        assert!(once(&K, run).is_err(), "an error is not kept");
        assert_eq!(text(once(&K, run)), "2");
        assert_eq!(text(once(&K, run)), "2");
        assert_eq!(CALLS.get(), 2);
    }

    #[test]
    fn a_bound_external_node_calls_the_host_function() {
        let length = T[1].bound("text.length").unwrap();
        assert_eq!(
            text(T[5].call(length, vec![Value::Text("привет".into())])),
            "6"
        );
        let hash = Node::new(Kind::Int(1), []).hash();
        let unbound = format!("Int {hash:?}: an external node needs a binding to run");
        assert_eq!(text(T[1].bound("text.size")), unbound);
        assert_eq!(text(T[1].unbound()), unbound);
        // The error of a real function names the bound node.
        let parse = T[1].bound("int.parse").unwrap();
        let failed = text(T[5].call(parse, vec![]));
        assert_eq!(
            failed,
            format!("External {hash:?}: the bound function failed: wrong arguments")
        );
    }
}
