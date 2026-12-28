//! The tree-walking interpreter.

pub mod compiled;
mod host;

pub use host::{FUNCTIONS, HostFn, TARGET, host};

use devon_core::{
    Checker, Currency, Date, DateTime, Decimal, Duration, Hash, Kind, Lookup, Node, StoreError,
    Type, TypeError, divide,
};
use std::{cell::RefCell, collections::HashMap, error::Error, fmt, rc::Rc};

/// The result of running a node.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Fn(Rc<Closure>),
    Text(Rc<str>),
    Decimal(Decimal),
    Money(Decimal, Currency),
    Date(Date),
    DateTime(DateTime),
    Duration(Duration),
    Option(Option<Rc<Value>>),
    Result(Result<Rc<Value>, Rc<Value>>),
    List(Rc<[Value]>),
    Tuple(Rc<[Value]>),
    /// Pairs of a key and a value, with the keys in order.
    Map(Rc<[(Value, Value)]>),
    /// A value of an `Enum` type: its case, by place, and the value.
    Case(u32, Rc<Value>),
}

impl Value {
    /// Is this a value of the type? An empty list fits any list type.
    fn fits(&self, ty: &Type) -> bool {
        match (self, ty) {
            (Self::Int(_), Type::Int)
            | (Self::Bool(_), Type::Bool)
            | (Self::Text(_), Type::Text)
            | (Self::Decimal(_), Type::Decimal)
            | (Self::Money(..), Type::Money)
            | (Self::Date(_), Type::Date)
            | (Self::DateTime(_), Type::DateTime)
            | (Self::Duration(_), Type::Duration)
            | (Self::Option(None), Type::Option(_))
            | (_, Type::Var(_)) => true,
            (Self::Option(Some(value)), Type::Option(ty))
            | (Self::Result(Ok(value)), Type::Result(ty, _))
            | (Self::Result(Err(value)), Type::Result(_, ty)) => value.fits(ty),
            (Self::List(items), Type::List(ty)) => items.iter().all(|item| item.fits(ty)),
            (Self::Map(pairs), Type::Map(key, value)) => {
                pairs.iter().all(|(k, v)| k.fits(key) && v.fits(value))
            }
            (Self::Case(index, value), Type::Enum(cases)) => {
                cases.get(*index as usize).is_some_and(|ty| value.fits(ty))
            }
            (Self::Tuple(items), Type::Tuple(types)) => {
                items.len() == types.len() && items.iter().zip(types).all(|(v, ty)| v.fits(ty))
            }
            _ => false,
        }
    }

    /// Read a value of this type from its text form.
    pub fn parse(ty: &Type, text: &str) -> Result<Self, String> {
        let value = match ty {
            Type::Int => text.parse().ok().map(Self::Int),
            Type::Bool => text.parse().ok().map(Self::Bool),
            Type::Text => Some(Self::Text(text.into())),
            Type::Decimal => text.parse().ok().map(Self::Decimal),
            Type::Date => text.parse().ok().map(Self::Date),
            Type::DateTime => text.parse().ok().map(Self::DateTime),
            Type::Duration => text.parse().ok().map(Self::Duration),
            // Money is an amount and a currency: "12.50 USD".
            Type::Money => text.split_once(' ').and_then(|(amount, currency)| {
                Some(Self::Money(amount.parse().ok()?, currency.parse().ok()?))
            }),
            _ if ty.any(&|ty| matches!(ty, Type::Fn(_) | Type::Var(_))) => {
                return Err(format!("a value of type {ty} cannot be an argument"));
            }
            _ => match Self::read(ty, text) {
                Some((value, "")) => Some(value),
                _ => None,
            },
        };
        value.ok_or_else(|| format!("argument \"{text}\" is not a value of type {ty}"))
    }

    /// Read a value inside a compound text form: give it and the rest.
    /// Text is quoted here. Other simple values end before `,`, `)`, `]`,
    /// `}` or, but for `DateTime`, `:`.
    fn read<'t>(ty: &Type, text: &'t str) -> Option<(Self, &'t str)> {
        let inside = |open: &str, ty, close| {
            let (value, rest) = Self::read(ty, text.strip_prefix(open)?)?;
            Some((value, rest.strip_prefix(close)?))
        };
        let wrap = |value: Self| Rc::new(value);
        Some(match ty {
            Type::Text => {
                let mut word = String::new();
                let mut chars = text.strip_prefix('"')?.char_indices();
                loop {
                    match chars.next()? {
                        (at, '"') => break (Self::Text(word.into()), &text[at + 2..]),
                        (_, '\\') => match chars.next()? {
                            (_, c @ ('"' | '\\')) => word.push(c),
                            _ => return None,
                        },
                        (_, c) => word.push(c),
                    }
                }
            }
            Type::Option(inner) => match text.strip_prefix("None") {
                Some(rest) => (Self::Option(None), rest),
                None => {
                    inside("Some(", inner, ")").map(|(v, r)| (Self::Option(Some(wrap(v))), r))?
                }
            },
            Type::Result(ok, error) => match inside("Ok(", ok, ")") {
                Some((v, rest)) => (Self::Result(Ok(wrap(v))), rest),
                None => inside("Err(", error, ")").map(|(v, r)| (Self::Result(Err(wrap(v))), r))?,
            },
            Type::List(inner) => {
                let (items, rest) = Self::items(text, "[", &mut std::iter::repeat(&**inner), "]")?;
                (Self::List(items.into()), rest)
            }
            Type::Tuple(types) => {
                let (items, rest) = Self::items(text, "(", &mut types.iter(), ")")?;
                (items.len() == types.len()).then_some(())?;
                (Self::Tuple(items.into()), rest)
            }
            Type::Map(key, value) => {
                let mut rest = text.strip_prefix('{')?;
                let mut pairs: Vec<(Self, Self)> = vec![];
                while !rest.starts_with('}') {
                    if !pairs.is_empty() {
                        rest = rest.strip_prefix(", ")?;
                    }
                    let (k, after) = Self::read(key, rest)?;
                    let (v, after) = Self::read(value, after.strip_prefix(": ")?)?;
                    // Keys must be in order, each once, as Show writes them.
                    if pairs
                        .last()
                        .is_some_and(|(last, _)| order(last, &k).is_ge())
                    {
                        return None;
                    }
                    pairs.push((k, v));
                    rest = after;
                }
                (Self::Map(pairs.into()), &rest[1..])
            }
            // A case: its place, then its value in brackets: `1("a")`.
            Type::Enum(cases) => {
                let (index, rest) = text.split_at(text.find('(')?);
                let at: u32 = index
                    .parse()
                    .ok()
                    .filter(|at: &u32| at.to_string() == index)?;
                let (value, rest) = Self::read(cases.get(at as usize)?, &rest[1..])?;
                (Self::Case(at, wrap(value)), rest.strip_prefix(')')?)
            }
            Type::Fn(_) => return None,
            simple => {
                let stops: &[char] = match simple {
                    Type::DateTime => &[',', ')', ']', '}'],
                    _ => &[',', ')', ']', '}', ':'],
                };
                let end = text.find(stops).unwrap_or(text.len());
                (Self::parse(simple, &text[..end]).ok()?, &text[end..])
            }
        })
    }

    /// Items between `open` and `close`, with ", " between them.
    fn items<'t, 'y>(
        text: &'t str,
        open: &str,
        types: &mut impl Iterator<Item = &'y Type>,
        close: &str,
    ) -> Option<(Vec<Self>, &'t str)> {
        let mut rest = text.strip_prefix(open)?;
        let mut items = vec![];
        while !rest.starts_with(close) {
            if !items.is_empty() {
                rest = rest.strip_prefix(", ")?;
            }
            let (item, after) = Self::read(types.next()?, rest)?;
            items.push(item);
            rest = after;
        }
        Some((items, &rest[close.len()..]))
    }
}

/// A function value: a function node and the arguments around it.
pub struct Closure {
    function: Hash,
    body: Body,
    env: Env,
}

/// What a function value runs.
#[derive(Clone, Copy)]
enum Body {
    /// A node, for the interpreter.
    Node(Hash),
    /// Compiled code.
    Code(compiled::Code),
    /// The real function of a bound external node.
    Host(HostFn),
}

/// How many calls can be inside each other. Every target has the same
/// limit, so a recursion that never ends is the same error everywhere.
pub const DEEP: u32 = 1000;

thread_local!(static CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });

impl Closure {
    /// Call the function in a new frame. `run` runs a body that is a node.
    fn apply(&self, args: Vec<Value>, run: &mut dyn FnMut(Hash, &Env) -> Run) -> Run {
        let kind = match self.body {
            Body::Host(_) => "External",
            _ => "Fn",
        };
        let fail = |fault| EvalError::Node {
            hash: self.function,
            kind,
            fault,
        };
        let calls = CALLS.get();
        if calls >= DEEP {
            return Err(fail(Fault::Deep));
        }
        CALLS.set(calls + 1);
        let frame = |args| {
            let (outer, cache) = (self.env.clone(), RefCell::default());
            let (function, body) = (self.function, self.body);
            Some(Rc::new(Frame {
                args,
                outer,
                cache,
                function,
                body,
            }))
        };
        // A deep call needs more stack than a thread has: grow it.
        let result = stacker::maybe_grow(1 << 20, 64 << 20, || match self.body {
            Body::Node(body) => run(body, &frame(args)),
            Body::Code(code) => code(&frame(args)),
            Body::Host(host) => host(&args).map_err(|error| fail(Fault::Host(error))),
        });
        CALLS.set(calls);
        result
    }
}

type Run = Result<Value, EvalError>;

/// The arguments of one call, and the frame of the function around it.
pub struct Frame {
    args: Vec<Value>,
    outer: Env,
    /// Results of nodes that read the arguments of this frame.
    cache: RefCell<HashMap<Hash, Value>>,
    /// The function that made this frame, for `Self`.
    function: Hash,
    body: Body,
}

impl Frame {
    /// The function value that made this frame: `Self`.
    pub(crate) fn me(&self) -> Value {
        let (function, body, env) = (self.function, self.body, self.outer.clone());
        Value::Fn(Rc::new(Closure {
            function,
            body,
            env,
        }))
    }
}

pub type Env = Option<Rc<Frame>>;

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
            Self::Text(text) => text.fmt(f),
            Self::Decimal(decimal) => decimal.fmt(f),
            Self::Money(amount, currency) => write!(f, "{amount} {currency}"),
            Self::Date(date) => date.fmt(f),
            Self::DateTime(moment) => moment.fmt(f),
            Self::Duration(duration) => duration.fmt(f),
            Self::Option(Some(value)) => write!(f, "Some({})", Inner(value)),
            Self::Option(None) => f.write_str("None"),
            Self::Result(Ok(value)) => write!(f, "Ok({})", Inner(value)),
            Self::Result(Err(error)) => write!(f, "Err({})", Inner(error)),
            Self::List(items) => write_items(f, "[", items, "]"),
            Self::Tuple(items) => write_items(f, "(", items, ")"),
            Self::Case(index, value) => write!(f, "{index}({})", Inner(value)),
            Self::Map(pairs) => {
                f.write_str("{")?;
                for (i, (key, value)) in pairs.iter().enumerate() {
                    let comma = if i == 0 { "" } else { ", " };
                    write!(f, "{comma}{}: {}", Inner(key), Inner(value))?;
                }
                f.write_str("}")
            }
        }
    }
}

fn write_items(f: &mut fmt::Formatter, open: &str, items: &[Value], close: &str) -> fmt::Result {
    f.write_str(open)?;
    for (i, item) in items.iter().enumerate() {
        write!(f, "{}{}", if i == 0 { "" } else { ", " }, Inner(item))?;
    }
    f.write_str(close)
}

/// The order of `Less` and `Sort`. Moments are ordered by time only.
fn order(a: &Value, b: &Value) -> std::cmp::Ordering {
    use Value::*;
    match (a, b) {
        (Int(a), Int(b)) => a.cmp(b),
        (Decimal(a), Decimal(b)) | (Money(a, _), Money(b, _)) => a.cmp(b),
        (Date(a), Date(b)) => a.cmp(b),
        (DateTime(a), DateTime(b)) => a.millis().cmp(&b.millis()),
        (Duration(a), Duration(b)) => a.cmp(b),
        (Text(a), Text(b)) => a.cmp(b),
        _ => std::cmp::Ordering::Equal,
    }
}

/// A value inside another one: text is quoted, so it can be read back.
struct Inner<'a>(&'a Value);

impl fmt::Display for Inner<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.0 {
            Value::Text(text) => {
                write!(f, "\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
            }
            value => value.fmt(f),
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
    /// The result does not fit in its type.
    Overflow,
    /// Two amounts of money have different currencies.
    Currency,
    /// An external node cannot run here: it needs a binding.
    External,
    /// The real function behind an external node failed.
    Host(String),
    /// The node does not type-check, so it cannot run.
    Unchecked,
    /// A number is divided by zero.
    Zero,
    /// A number with a fraction where a whole number is needed.
    Fraction,
    /// A target language cannot run this node yet.
    Target(String),
    /// More than `DEEP` calls are inside each other.
    Deep,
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
            Self::Overflow => "the result does not fit in its type",
            Self::Currency => "the two amounts have different currencies",
            Self::External => "an external node needs a binding to run",
            Self::Host(error) => return write!(f, "the bound function failed: {error}"),
            Self::Target(target) => {
                return write!(f, "the {target} target does not have this node yet");
            }
            Self::Unchecked => "the node does not type-check",
            Self::Zero => "division by zero",
            Self::Fraction => "the number is not whole",
            Self::Deep => "the calls go too deep",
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
    bindings: Option<Bindings<'a>>,
}

/// Gives the real function that an external node is bound to.
pub type Bindings<'a> = &'a dyn Fn(Hash) -> Result<Option<HostFn>, StoreError>;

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
            bindings: None,
        }
    }

    /// Let external nodes run through these bindings.
    pub fn with_bindings(mut self, bindings: Bindings<'a>) -> Self {
        self.bindings = Some(bindings);
        self
    }

    /// Check a program, then run it. A function is called with `args`;
    /// any other program takes no arguments.
    pub fn run_program(&mut self, hash: Hash, args: Vec<Value>) -> Result<Value, EvalError> {
        let program = self.checker.check(hash).map_err(EvalError::Type)?;
        let params = match &program {
            Type::Fn(signature) => &signature.params[..],
            _ => &[],
        };
        let fits = args.len() == params.len() && args.iter().zip(params).all(|(a, t)| a.fits(t));
        if !fits {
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
            | Kind::Err(_) => {
                let mut args = [Value::Bool(false), Value::Bool(false), Value::Bool(false)];
                if node.inputs.len() > args.len() {
                    return Err(fail(Fault::Unchecked));
                }
                for (arg, input) in args.iter_mut().zip(&node.inputs) {
                    *arg = self.run(*input, env)?;
                }
                strict(&node.kind, &args[..node.inputs.len()]).map_err(fail)
            }
            // A list or a tuple can have any number of inputs.
            Kind::List(_) | Kind::Tuple => {
                let items = node.inputs.iter().map(|input| self.run(*input, env));
                strict(&node.kind, &items.collect::<Result<Vec<_>, _>>()?).map_err(fail)
            }
            // Only the branch of the case that happened runs.
            Kind::Match => {
                let (branch, value) = match self.input(node, 0, env)? {
                    Value::Option(Some(value)) | Value::Result(Ok(value)) => (1, value),
                    Value::Option(None) => return self.input(node, 2, env),
                    Value::Result(Err(error)) => (2, error),
                    _ => return Err(fail(Fault::Unchecked)),
                };
                match self.input(node, branch, env)? {
                    Value::Fn(function) => self.apply(&function, vec![Rc::unwrap_or_clone(value)]),
                    _ => Err(fail(Fault::Unchecked)),
                }
            }
            // Only the function of the case runs.
            Kind::Switch => {
                let Value::Case(index, value) = self.input(node, 0, env)? else {
                    return Err(fail(Fault::Unchecked));
                };
                match self.input(node, 1 + index as usize, env)? {
                    Value::Fn(function) => self.apply(&function, vec![Rc::unwrap_or_clone(value)]),
                    _ => Err(fail(Fault::Unchecked)),
                }
            }
            // Only the chosen branch runs.
            Kind::And | Kind::Or => match self.input(node, 0, env)? {
                Value::Bool(first) if first == (node.kind == Kind::Or) => Ok(Value::Bool(first)),
                Value::Bool(_) => self.input(node, 1, env),
                _ => Err(fail(Fault::Unchecked)),
            },
            Kind::If => match self.input(node, 0, env)? {
                Value::Bool(true) => self.input(node, 1, env),
                Value::Bool(false) => self.input(node, 2, env),
                _ => Err(fail(Fault::Unchecked)),
            },
            // A function value remembers the frames it was made in.
            Kind::Fn => match node.inputs[..] {
                [_signature, body] => {
                    let (function, body, env) = (hash, Body::Node(body), env.clone());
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
            Kind::Recur { depth, .. } => frame(env, *depth)
                .map(Frame::me)
                .ok_or_else(|| fail(Fault::Unchecked)),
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
            // Run the body on each item, from the first.
            Kind::Fold => {
                let (list, start) = (self.input(node, 0, env)?, self.input(node, 1, env)?);
                let (Value::List(items), Value::Fn(body)) = (list, self.input(node, 2, env)?)
                else {
                    return Err(fail(Fault::Unchecked));
                };
                items.iter().try_fold(start, |value, item| {
                    self.apply(&body, vec![value, item.clone()])
                })
            }
            Kind::Signature(_) => Err(fail(Fault::Unchecked)),
            Kind::External(_) => match self
                .bindings
                .map(|bindings| bindings(hash))
                .transpose()
                .map_err(|error| EvalError::Store(error.to_string()))?
                .flatten()
            {
                Some(host) => {
                    let (function, body, env) = (hash, Body::Host(host), None);
                    Ok(Value::Fn(Rc::new(Closure {
                        function,
                        body,
                        env,
                    })))
                }
                None => Err(fail(Fault::External)),
            },
            Kind::Binding { .. } | Kind::Route(_) => Err(fail(Fault::Unchecked)),
        }
    }

    fn apply(&mut self, function: &Closure, args: Vec<Value>) -> Result<Value, EvalError> {
        function.apply(args, &mut |body, env| self.run(body, env))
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

/// The result of a node that runs all its inputs first. Both the
/// interpreter and compiled code use these rules.
pub fn strict(kind: &Kind, inputs: &[Value]) -> Result<Value, Fault> {
    use Value::*;
    let result = match (kind, inputs) {
        (Kind::Int(n), []) => Some(Int(*n)),
        (Kind::Bool(b), []) => Some(Bool(*b)),
        (Kind::Text(text), []) => Some(Text(text.as_str().into())),
        (Kind::Decimal(decimal), []) => Some(Decimal(*decimal)),
        (Kind::Date(date), []) => Some(Date(*date)),
        (Kind::DateTime(moment), []) => Some(DateTime(*moment)),
        (Kind::Duration(duration), []) => Some(Duration(*duration)),
        (Kind::Add | Kind::Sub | Kind::Mul | Kind::Less, [Money(_, c), Money(_, d)]) if c != d => {
            return Err(Fault::Currency);
        }
        (Kind::Equal, [a, b]) => Some(Bool(a == b)),
        (Kind::Add, [Int(a), Int(b)]) => a.checked_add(*b).map(Int),
        (Kind::Add, [Decimal(a), Decimal(b)]) => a.checked_add(*b).map(Decimal),
        (Kind::Add, [Money(a, c), Money(b, _)]) => a.checked_add(*b).map(|sum| Money(sum, *c)),
        (Kind::Add, [Duration(a), Duration(b)]) => {
            let sum = a.0.checked_add(b.0);
            sum.map(|sum| Duration(devon_core::Duration(sum)))
        }
        (Kind::Add, [DateTime(a), Duration(b)]) => a.plus(*b).map(DateTime),
        (Kind::Add, [Text(a), Text(b)]) => Some(Text(format!("{a}{b}").into())),
        (Kind::Sub, [Int(a), Int(b)]) => a.checked_sub(*b).map(Int),
        (Kind::Sub, [Decimal(a), Decimal(b)]) => a.checked_sub(*b).map(Decimal),
        (Kind::Sub, [Money(a, c), Money(b, _)]) => a.checked_sub(*b).map(|rest| Money(rest, *c)),
        (Kind::Sub, [Duration(a), Duration(b)]) => {
            let rest = a.0.checked_sub(b.0);
            rest.map(|rest| Duration(devon_core::Duration(rest)))
        }
        (Kind::Sub, [DateTime(a), Duration(b)]) => a.minus(*b).map(DateTime),
        (Kind::Sub, [DateTime(a), DateTime(b)]) => {
            Some(Duration(devon_core::Duration(a.millis() - b.millis())))
        }
        (Kind::Add, [Date(a), Int(b)]) => a.plus(*b).map(Date),
        (Kind::Sub, [Date(a), Int(b)]) => b.checked_neg().and_then(|b| a.plus(b)).map(Date),
        (Kind::Sub, [Date(a), Date(b)]) => Some(Int(i64::from(a.days() - b.days()))),
        (Kind::Div { .. }, [_, Int(0)]) => return Err(Fault::Zero),
        (Kind::Div { .. }, [_, Decimal(zero)]) if zero.units() == 0 => return Err(Fault::Zero),
        (Kind::Div { mode, .. }, [Int(a), Int(b)]) => {
            let whole = divide((*a).into(), (*b).into(), *mode);
            whole.and_then(|n| n.try_into().ok()).map(Int)
        }
        (Kind::Div { places, mode }, [Decimal(a), Decimal(b)]) => {
            a.checked_div(*b, *places, *mode).map(Decimal)
        }
        (Kind::Div { places, mode }, [Money(a, c), Decimal(b)]) => a
            .checked_div(*b, *places, *mode)
            .map(|share| Money(share, *c)),
        (Kind::Not, [Bool(a)]) => Some(Bool(!a)),
        (Kind::DateOf, [DateTime(a)]) => Some(Date(a.date())),
        (Kind::Year, [Date(a)]) => Some(Int(a.parts().0)),
        (Kind::Month, [Date(a)]) => Some(Int(a.parts().1)),
        (Kind::Day, [Date(a)]) => Some(Int(a.parts().2)),
        (Kind::Weekday, [Date(a)]) => Some(Int(a.weekday())),
        (Kind::AddMonths, [Date(a), Int(b)]) => a.plus_months(*b).map(Date),
        (Kind::Length, [Text(a)]) => Some(Int(a.chars().count() as i64)),
        // Out of the text, a place is moved to its nearest end.
        (Kind::Slice, [Text(a), Int(start), Int(end)]) => {
            let length = a.chars().count() as i64;
            let start = (*start).clamp(0, length);
            let end = (*end).clamp(start, length);
            let part = a.chars().skip(start as usize).take((end - start) as usize);
            Some(Text(part.collect::<String>().into()))
        }
        (Kind::Contains, [Text(a), Text(b)]) => Some(Bool(a.contains(&**b))),
        (Kind::List(_), items) => Some(List(items.into())),
        (Kind::ToDecimal, [Int(a)]) => devon_core::Decimal::new((*a).into(), 0).map(Decimal),
        (Kind::ToInt, [Decimal(a)]) if a.scale() > 0 => return Err(Fault::Fraction),
        (Kind::ToInt, [Decimal(a)]) => i64::try_from(a.units()).ok().map(Int),
        (Kind::Amount, [Money(amount, _)]) => Some(Decimal(*amount)),
        (Kind::Currency, [Money(_, currency)]) => Some(Text(currency.to_string().into())),
        (Kind::Tuple, items) => Some(Tuple(items.into())),
        (Kind::Case { index, .. }, [value]) => Some(Case(*index, Rc::new(value.clone()))),
        (Kind::Field(at), [Tuple(items)]) => {
            return items.get(*at as usize).cloned().ok_or(Fault::Unchecked);
        }
        (Kind::Size, [List(a)]) => Some(Int(a.len() as i64)),
        (Kind::Sort, [List(items)]) => {
            let currency = |item: &Value| match item {
                Money(_, c) => Some(*c),
                _ => None,
            };
            if items
                .iter()
                .any(|item| currency(item) != items.first().and_then(currency))
            {
                return Err(Fault::Currency);
            }
            let mut items = items.to_vec();
            // A stable sort: equal items keep their order.
            items.sort_by(order);
            Some(List(items.into()))
        }
        (Kind::Map(_), []) => Some(Map(Rc::new([]))),
        (Kind::Put, [Map(pairs), key, value]) => {
            let mut pairs = pairs.to_vec();
            match pairs.binary_search_by(|(k, _)| order(k, key)) {
                Ok(at) => pairs[at].1 = value.clone(),
                Err(at) => pairs.insert(at, (key.clone(), value.clone())),
            }
            Some(Map(pairs.into()))
        }
        (Kind::Lookup, [Map(pairs), key]) => {
            let found = pairs.binary_search_by(|(k, _)| order(k, key)).ok();
            Some(Option(found.map(|at| Rc::new(pairs[at].1.clone()))))
        }
        (Kind::Keys, [Map(pairs)]) => Some(List(pairs.iter().map(|(k, _)| k.clone()).collect())),
        (Kind::Get, [List(a), Int(at)]) => {
            let item = usize::try_from(*at).ok().and_then(|at| a.get(at));
            Some(Option(item.cloned().map(Rc::new)))
        }
        (Kind::Append, [List(a), b]) => Some(List(a.iter().chain([b]).cloned().collect())),
        // An empty separator cuts the text into characters.
        (Kind::Split, [Text(a), Text(by)]) => Some(List(if by.is_empty() {
            a.chars().map(|c| Text(c.to_string().into())).collect()
        } else {
            a.split(&**by).map(|part| Text(part.into())).collect()
        })),
        (Kind::Join, [List(parts), Text(by)]) => {
            let parts = parts.iter().map(|part| match part {
                Text(part) => &**part,
                _ => "",
            });
            Some(Text(parts.collect::<Vec<_>>().join(by).into()))
        }
        (Kind::Show, [a]) => Some(Text(a.to_string().into())),
        (Kind::Parse(ty), [Text(a)]) => Some(Option(Value::parse(ty, a).ok().map(Rc::new))),
        (Kind::Mul, [Int(a), Int(b)]) => a.checked_mul(*b).map(Int),
        (Kind::Mul, [Decimal(a), Decimal(b)]) => a.checked_mul(*b).map(Decimal),
        (Kind::Mul, [Money(a, c), Decimal(b)]) => a.checked_mul(*b).map(|amount| Money(amount, *c)),
        (Kind::Less, [Int(a), Int(b)]) => Some(Bool(a < b)),
        (Kind::Less, [Decimal(a), Decimal(b)] | [Money(a, _), Money(b, _)]) => Some(Bool(a < b)),
        (Kind::Less, [Date(a), Date(b)]) => Some(Bool(a < b)),
        // Moments are compared by time; the offset does not matter.
        (Kind::Less, [DateTime(a), DateTime(b)]) => Some(Bool(a.millis() < b.millis())),
        (Kind::Less, [Duration(a), Duration(b)]) => Some(Bool(a < b)),
        // Text is compared by its UTF-8 bytes.
        (Kind::Less, [Text(a), Text(b)]) => Some(Bool(a < b)),
        (Kind::Money(currency), [Decimal(amount)]) => Some(Money(*amount, *currency)),
        (Kind::Round { places, mode }, [Decimal(number)]) => {
            Some(Decimal(number.round(*places, *mode)))
        }
        (Kind::Round { places, mode }, [Money(amount, currency)]) => {
            Some(Money(amount.round(*places, *mode), *currency))
        }
        (Kind::Some, [value]) => Some(Value::Option(Some(value.clone().into()))),
        (Kind::None(_), []) => Some(Value::Option(None)),
        (Kind::Ok(_), [value]) => Some(Value::Result(Ok(value.clone().into()))),
        (Kind::Err(_), [value]) => Some(Value::Result(Err(value.clone().into()))),
        _ => return Err(Fault::Unchecked),
    };
    result.ok_or(Fault::Overflow)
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
    pub(crate) struct Graph(pub(crate) Memory);

    impl Graph {
        pub(crate) fn add(&mut self, kind: Kind, inputs: &[Hash]) -> Hash {
            save(&mut self.0, &Node::new(kind, inputs)).unwrap()
        }

        pub(crate) fn int(&mut self, n: i64) -> Hash {
            self.add(Kind::Int(n), &[])
        }

        pub(crate) fn param(&mut self, depth: u32, index: u32) -> Hash {
            let ty = Type::Int;
            self.add(Kind::Param { depth, index, ty }, &[])
        }

        /// A function from `params` Int values to `result`.
        pub(crate) fn function(&mut self, params: usize, result: Type, body: Hash) -> Hash {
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
    fn logic_runs_the_second_input_only_when_it_decides() {
        let mut g = Graph::default();
        let (a, b, max) = (g.int(2), g.int(3), g.int(i64::MAX));
        let yes = g.add(Kind::Less, &[a, b]);
        let no = g.add(Kind::Less, &[b, a]);
        let sum = g.add(Kind::Add, &[max, max]);
        let broken = g.add(Kind::Less, &[sum, a]);
        let bool = |g: &mut Graph, kind, inputs: &[Hash]| {
            let node = g.add(kind, inputs);
            g.eval(node).map_err(|error| error.to_string())
        };
        for (x, y) in [(yes, yes), (yes, no), (no, yes), (no, no)] {
            let (p, q) = (x == yes, y == yes);
            assert_eq!(bool(&mut g, Kind::And, &[x, y]), Ok(Value::Bool(p && q)));
            assert_eq!(bool(&mut g, Kind::Or, &[x, y]), Ok(Value::Bool(p || q)));
        }
        assert_eq!(bool(&mut g, Kind::Not, &[yes]), Ok(Value::Bool(false)));
        assert_eq!(bool(&mut g, Kind::Not, &[no]), Ok(Value::Bool(true)));
        assert_eq!(
            bool(&mut g, Kind::And, &[no, broken]),
            Ok(Value::Bool(false))
        );
        assert_eq!(
            bool(&mut g, Kind::Or, &[yes, broken]),
            Ok(Value::Bool(true))
        );
        let error = bool(&mut g, Kind::And, &[yes, broken]).unwrap_err();
        assert!(error.ends_with("does not fit in its type"), "{error}");
    }

    #[test]
    fn overflow_is_an_error_at_the_node_that_overflows() {
        let mut g = Graph::default();
        let (max, min, two) = (g.int(i64::MAX), g.int(i64::MIN), g.int(2));
        for (kind, inputs, name) in [
            (Kind::Add, [max, two], "Add"),
            (Kind::Mul, [max, two], "Mul"),
            (Kind::Add, [min, min], "Add"),
            (Kind::Sub, [min, two], "Sub"),
            (Kind::Sub, [two, min], "Sub"),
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
            let text = format!("{name} {hash:?}: the result does not fit in its type");
            assert_eq!(error.to_string(), text);
        }
        let minus_one = g.int(-1);
        assert_eq!(g.two(Kind::Sub, minus_one, min), i64::MAX.to_string());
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

    #[test]
    fn a_function_calls_itself_until_the_calls_go_too_deep() {
        let mut g = Graph::default();
        // sum(n) = if n < 1 then 0 else n + sum(n - 1)
        let (n, zero, one) = (g.param(0, 0), g.int(0), g.int(1));
        let me = Type::function([Type::Int], Type::Int);
        let me = g.add(Kind::Recur { depth: 0, ty: me }, &[]);
        let less = g.add(Kind::Less, &[n, one]);
        let before = g.add(Kind::Sub, &[n, one]);
        let again = g.add(Kind::Call, &[me, before]);
        let plus = g.add(Kind::Add, &[n, again]);
        let body = g.add(Kind::If, &[less, zero, plus]);
        let sum = g.function(1, Type::Int, body);
        assert_eq!(call(&mut g, sum, &[10]), Ok(Value::Int(55)));
        // DEEP calls in all: the first and DEEP - 1 more.
        let deepest = i64::from(DEEP) - 1;
        let want = deepest * (deepest + 1) / 2;
        assert_eq!(call(&mut g, sum, &[deepest]), Ok(Value::Int(want)));
        let error = call(&mut g, sum, &[deepest + 1]).unwrap_err();
        let text = format!("Fn {sum:?}: the calls go too deep");
        assert_eq!(error.to_string(), text);
        // The count goes back after an error.
        assert_eq!(call(&mut g, sum, &[3]), Ok(Value::Int(6)));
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
        let text = format!("Add {hash:?}: the result does not fit in its type");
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

    /// Short ways to make business values in tests.
    impl Graph {
        fn text(&mut self, text: &str) -> Hash {
            self.add(Kind::Text(text.into()), &[])
        }

        fn decimal(&mut self, number: &str) -> Hash {
            self.add(Kind::Decimal(number.parse().unwrap()), &[])
        }

        fn money(&mut self, amount: &str, currency: &str) -> Hash {
            let amount = self.decimal(amount);
            self.add(Kind::Money(currency.parse().unwrap()), &[amount])
        }

        fn moment(&mut self, text: &str) -> Hash {
            self.add(Kind::DateTime(text.parse().unwrap()), &[])
        }

        fn duration(&mut self, text: &str) -> Hash {
            self.add(Kind::Duration(text.parse().unwrap()), &[])
        }

        /// Run a node of two inputs and print the result.
        fn two(&mut self, kind: Kind, a: Hash, b: Hash) -> String {
            let node = self.add(kind, &[a, b]);
            self.eval(node)
                .map_or_else(|error| error.to_string(), |value| value.to_string())
        }
    }

    #[test]
    fn decimals_and_money_are_exact() {
        let mut g = Graph::default();
        let (a, b) = (g.decimal("0.1"), g.decimal("0.2"));
        assert_eq!(g.two(Kind::Add, a, b), "0.3");
        assert_eq!(g.two(Kind::Sub, a, b), "-0.1");
        assert_eq!(g.two(Kind::Mul, a, b), "0.02");
        assert_eq!(g.two(Kind::Less, a, b), "true");
        let same = g.decimal("0.10");
        assert_eq!(g.two(Kind::Equal, a, same), "true");

        // 3 items for 19.99 USD each, with 7.5% tax, rounded to cents.
        let (price, count, tax) = (g.money("19.99", "USD"), g.decimal("3"), g.decimal("1.075"));
        let total = g.add(Kind::Mul, &[price, count]);
        let with_tax = g.add(Kind::Mul, &[total, tax]);
        assert_eq!(g.eval(with_tax).unwrap().to_string(), "64.46775 USD");
        for (mode, want) in [
            ("half_even", "64.47 USD"),
            ("half_up", "64.47 USD"),
            ("down", "64.46 USD"),
        ] {
            let round = Kind::Round {
                places: 2,
                mode: mode.parse().unwrap(),
            };
            let rounded = g.add(round, &[with_tax]);
            assert_eq!(g.eval(rounded).unwrap().to_string(), want);
        }
        let cents = Kind::Round {
            places: 0,
            mode: "half_even".parse().unwrap(),
        };
        let half = g.decimal("2.5");
        let rounded = g.add(cents, &[half]);
        assert_eq!(g.eval(rounded).unwrap().to_string(), "2");

        let more = g.money("0.01", "USD");
        assert_eq!(g.two(Kind::Add, price, more), "20 USD");
        assert_eq!(g.two(Kind::Sub, price, more), "19.98 USD");
        assert_eq!(g.two(Kind::Less, more, price), "true");
    }

    #[test]
    fn division_rounds_and_division_by_zero_is_an_error() {
        let mut g = Graph::default();
        let div = |places, mode: &str| Kind::Div {
            places,
            mode: mode.parse().unwrap(),
        };
        let (seven, two, zero) = (g.int(-7), g.int(2), g.int(0));
        assert_eq!(g.two(div(0, "down"), seven, two), "-3");
        assert_eq!(g.two(div(0, "half_up"), seven, two), "-4");
        assert_eq!(g.two(div(0, "half_even"), seven, two), "-4");
        let (min, minus_one) = (g.int(i64::MIN), g.int(-1));
        assert!(
            g.two(div(0, "down"), min, minus_one)
                .ends_with("does not fit in its type")
        );
        let node = g.add(div(0, "down"), &[seven, zero]);
        let fault = Fault::Zero;
        assert_eq!(
            g.eval(node),
            Err(EvalError::Node {
                hash: node,
                kind: "Div",
                fault
            })
        );
        assert!(
            g.two(div(0, "down"), seven, zero)
                .ends_with(": division by zero")
        );

        let (one, three) = (g.decimal("1"), g.decimal("3"));
        assert_eq!(g.two(div(4, "half_even"), one, three), "0.3333");
        let nothing = g.decimal("0");
        assert!(
            g.two(div(2, "down"), one, nothing)
                .ends_with(": division by zero")
        );
        let bill = g.money("100", "USD");
        assert_eq!(g.two(div(2, "half_even"), bill, three), "33.33 USD");
        assert!(
            g.two(div(2, "down"), bill, nothing)
                .ends_with(": division by zero")
        );
    }

    #[test]
    fn two_currencies_never_mix() {
        let mut g = Graph::default();
        let (usd, eur) = (g.money("5", "USD"), g.money("5", "EUR"));
        for kind in [Kind::Add, Kind::Sub, Kind::Less] {
            let node = g.add(kind.clone(), &[usd, eur]);
            let (hash, kind, fault) = (node, kind.name(), Fault::Currency);
            assert_eq!(g.eval(node), Err(EvalError::Node { hash, kind, fault }));
        }
        assert!(
            g.two(Kind::Add, usd, eur)
                .ends_with(": the two amounts have different currencies")
        );
        assert_eq!(g.two(Kind::Equal, usd, eur), "false");
        assert_eq!(g.two(Kind::Equal, usd, usd), "true");
    }

    #[test]
    fn a_number_that_does_not_fit_is_an_error() {
        let mut g = Graph::default();
        let big = g.decimal(&"9".repeat(38));
        let tiny = g.decimal("0.00000000000000000001");
        for (kind, a, b) in [
            (Kind::Mul, big, big),
            (Kind::Add, big, tiny),
            (Kind::Mul, tiny, tiny),
        ] {
            assert!(
                g.two(kind, a, b)
                    .ends_with(": the result does not fit in its type")
            );
        }
        let (end, second) = (g.moment("9999-12-31T23:59:59Z"), g.duration("1s"));
        assert!(
            g.two(Kind::Add, end, second)
                .ends_with(": the result does not fit in its type")
        );
    }

    #[test]
    fn lists_keep_items_in_order() {
        let mut g = Graph::default();
        let (one, two, minus) = (g.int(1), g.int(2), g.int(-1));
        let list = g.add(Kind::List(Type::Int), &[one, two]);
        let empty = g.add(Kind::List(Type::Int), &[]);
        let show = |g: &Graph, hash| g.eval(hash).unwrap().to_string();
        assert_eq!(show(&g, list), "[1, 2]");
        assert_eq!(show(&g, empty), "[]");
        let nested = g.add(Kind::List(Type::list(Type::Int)), &[list, empty]);
        assert_eq!(show(&g, nested), "[[1, 2], []]");
        let size = g.add(Kind::Size, &[list]);
        assert_eq!(show(&g, size), "2");
        for (at, want) in [(one, "Some(2)"), (two, "None"), (minus, "None")] {
            let get = g.add(Kind::Get, &[list, at]);
            assert_eq!(show(&g, get), want);
        }
        let longer = g.add(Kind::Append, &[list, one]);
        assert_eq!(show(&g, longer), "[1, 2, 1]");
        let same = g.add(Kind::Equal, &[list, longer]);
        assert_eq!(show(&g, same), "false");
    }

    #[test]
    fn split_and_join_go_between_text_and_lists() {
        let mut g = Graph::default();
        for (text, by, want) in [
            ("a,b,,c", ",", r#"["a", "b", "", "c"]"#),
            ("", ",", r#"[""]"#),
            ("мир", "", r#"["м", "и", "р"]"#),
            ("", "", "[]"),
            ("abab", "ab", r#"["", "", ""]"#),
        ] {
            let (text, by) = (g.text(text), g.text(by));
            assert_eq!(g.two(Kind::Split, text, by), want);
            let parts = g.add(Kind::Split, &[text, by]);
            assert_eq!(
                g.two(Kind::Join, parts, by),
                g.eval(text).unwrap().to_string()
            );
        }
    }

    #[test]
    fn conversions_keep_the_value_or_fail() {
        let mut g = Graph::default();
        let max = g.int(i64::MAX);
        let decimal = g.add(Kind::ToDecimal, &[max]);
        let back = g.add(Kind::ToInt, &[decimal]);
        assert_eq!(g.eval(back), Ok(Value::Int(i64::MAX)));
        let half = g.decimal("2.5");
        let whole = g.add(Kind::ToInt, &[half]);
        assert!(
            g.eval(whole)
                .unwrap_err()
                .to_string()
                .ends_with("the number is not whole")
        );
        let big = g.decimal("9223372036854775808");
        let big = g.add(Kind::ToInt, &[big]);
        let error = g.eval(big).unwrap_err().to_string();
        assert!(error.ends_with("the result does not fit in its type"));
        let money = g.add(Kind::Money("EUR".parse().unwrap()), &[half]);
        let amount = g.add(Kind::Amount, &[money]);
        assert_eq!(g.eval(amount).unwrap().to_string(), "2.5");
        let currency = g.add(Kind::Currency, &[money]);
        assert_eq!(g.eval(currency).unwrap().to_string(), "EUR");
    }

    #[test]
    fn a_tuple_is_read_by_place() {
        let mut g = Graph::default();
        let (one, word) = (g.int(1), g.text("a"));
        let pair = g.add(Kind::Tuple, &[one, word]);
        let nested = g.add(Kind::Tuple, &[pair, pair]);
        let show = |g: &Graph, hash| g.eval(hash).unwrap().to_string();
        assert_eq!(show(&g, nested), r#"((1, "a"), (1, "a"))"#);
        let second = g.add(Kind::Field(1), &[pair]);
        assert_eq!(show(&g, second), "a");
        let empty = g.add(Kind::Tuple, &[]);
        assert_eq!(show(&g, empty), "()");
    }

    #[test]
    fn a_variant_runs_only_the_branch_of_its_case() {
        let mut g = Graph::default();
        let ty = Type::Enum([Type::Int, Type::Text].into());
        let (one, word, max) = (g.int(1), g.text("a"), g.int(i64::MAX));
        let number = g.add(
            Kind::Case {
                index: 0,
                ty: ty.clone(),
            },
            &[one],
        );
        let text = g.add(
            Kind::Case {
                index: 1,
                ty: ty.clone(),
            },
            &[word],
        );
        let show = |g: &Graph, hash| g.eval(hash).map(|v| v.to_string());
        assert_eq!(show(&g, number), Ok("0(1)".into()));
        assert_eq!(show(&g, text), Ok(r#"1("a")"#.into()));
        // Int: x + 1. Text: 1 + MAX, which does not fit, so it must not run.
        let x = g.param(0, 0);
        let plus = g.add(Kind::Add, &[x, one]);
        let int = g.function(1, Type::Int, plus);
        let overflow = g.add(Kind::Add, &[one, max]);
        let signature = Signature {
            params: vec![Type::Text],
            result: Type::Int,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let broken = g.add(Kind::Fn, &[signature, overflow]);
        let first = g.add(Kind::Switch, &[number, int, broken]);
        assert_eq!(show(&g, first), Ok("2".into()));
        let second = g.add(Kind::Switch, &[text, int, broken]);
        let error = show(&g, second).unwrap_err();
        assert!(
            error
                .to_string()
                .ends_with("the result does not fit in its type"),
            "{error}"
        );
        // The same cases are equal; other cases or values are not.
        let same = g.add(Kind::Equal, &[number, number]);
        assert_eq!(show(&g, same), Ok("true".into()));
        let other = g.add(Kind::Equal, &[number, text]);
        assert_eq!(show(&g, other), Ok("false".into()));
    }

    #[test]
    fn fold_runs_the_body_on_each_item() {
        let mut g = Graph::default();
        let list = [3, 4, 5].map(|n| g.int(n));
        let list = g.add(Kind::List(Type::Int), &list);
        let (value, item) = (g.param(0, 0), g.param(0, 1));
        // value * 10 + item, so the order of the items shows.
        let ten = g.int(10);
        let shifted = g.add(Kind::Mul, &[value, ten]);
        let next = g.add(Kind::Add, &[shifted, item]);
        let body = g.function(2, Type::Int, next);
        let start = g.int(1);
        let fold = g.add(Kind::Fold, &[list, start, body]);
        assert_eq!(g.eval(fold), Ok(Value::Int(1345)));
        let empty = g.add(Kind::List(Type::Int), &[]);
        let fold = g.add(Kind::Fold, &[empty, start, body]);
        assert_eq!(g.eval(fold), Ok(Value::Int(1)));
    }

    #[test]
    fn time_text_and_dates_work() {
        let mut g = Graph::default();
        let (start, hour) = (g.moment("2026-12-31T23:30:00+03:00"), g.duration("3600s"));
        assert_eq!(g.two(Kind::Add, start, hour), "2027-01-01T00:30:00+03:00");
        assert_eq!(g.two(Kind::Add, hour, hour), "7200s");
        assert_eq!(g.two(Kind::Sub, start, hour), "2026-12-31T22:30:00+03:00");
        // The same moment with another offset: not less, not more, but another value.
        let other = g.moment("2026-12-31T20:30:00Z");
        assert_eq!(g.two(Kind::Less, start, other), "false");
        assert_eq!(g.two(Kind::Less, other, start), "false");
        assert_eq!(g.two(Kind::Equal, start, other), "false");
        let later = g.moment("2026-12-31T20:30:00.001Z");
        assert_eq!(g.two(Kind::Less, start, later), "true");

        let day = |g: &mut Graph, text: &str| g.add(Kind::Date(text.parse().unwrap()), &[]);
        let (a, b) = (day(&mut g, "2026-12-18"), day(&mut g, "2027-01-01"));
        assert_eq!(g.two(Kind::Less, a, b), "true");
        assert_eq!(g.eval(a).unwrap().to_string(), "2026-12-18");
        let (week, big) = (g.int(14), g.int(i64::MIN));
        assert_eq!(g.two(Kind::Add, a, week), "2027-01-01");
        assert_eq!(g.two(Kind::Sub, b, week), "2026-12-18");
        assert_eq!(g.two(Kind::Sub, b, a), "14");
        assert_eq!(g.two(Kind::Sub, a, b), "-14");
        let overflow = "the result does not fit in its type";
        assert!(g.two(Kind::Add, a, big).ends_with(overflow));
        assert!(g.two(Kind::Sub, a, big).ends_with(overflow));
        // The time between two moments does not depend on their offsets.
        assert_eq!(g.two(Kind::Sub, start, other), "0s");
        assert_eq!(g.two(Kind::Sub, later, start), "0.001s");

        let one = |g: &mut Graph, kind, input| {
            let node = g.add(kind, &[input]);
            g.eval(node).unwrap().to_string()
        };
        assert_eq!(one(&mut g, Kind::DateOf, start), "2026-12-31");
        assert_eq!(one(&mut g, Kind::DateOf, other), "2026-12-31");
        let parts = [Kind::Year, Kind::Month, Kind::Day, Kind::Weekday];
        let got = parts.map(|kind| one(&mut g, kind, a));
        assert_eq!(got, ["2026", "12", "18", "5"]);
        let (month, last) = (g.int(1), day(&mut g, "2027-01-31"));
        assert_eq!(g.two(Kind::AddMonths, last, month), "2027-02-28");
        assert!(g.two(Kind::AddMonths, a, big).ends_with(overflow));

        let (hello, world) = (g.text("Привет, "), g.text("мир"));
        assert_eq!(g.two(Kind::Add, hello, world), "Привет, мир");
        let (apple, banana) = (g.text("apple"), g.text("banana"));
        let length = g.add(Kind::Length, &[world]);
        assert_eq!(g.eval(length).unwrap().to_string(), "3");
        let slice = |g: &mut Graph, start, end| {
            let (start, end) = (g.int(start), g.int(end));
            let node = g.add(Kind::Slice, &[hello, start, end]);
            g.eval(node).unwrap().to_string()
        };
        assert_eq!(slice(&mut g, 0, 6), "Привет");
        assert_eq!(slice(&mut g, 3, 100), "вет, ");
        assert_eq!(slice(&mut g, -5, 2), "Пр");
        assert_eq!(slice(&mut g, 4, 1), "");
        assert_eq!(slice(&mut g, i64::MIN, i64::MAX), "Привет, ");
        let (nana, empty) = (g.text("nana"), g.text(""));
        assert_eq!(g.two(Kind::Contains, banana, nana), "true");
        assert_eq!(g.two(Kind::Contains, nana, banana), "false");
        assert_eq!(g.two(Kind::Contains, apple, empty), "true");

        let show = g.add(Kind::Show, &[start]);
        assert_eq!(
            g.eval(show).unwrap().to_string(),
            "2026-12-31T23:30:00+03:00"
        );
        let parse = |g: &mut Graph, ty, text| {
            let text = g.text(text);
            let node = g.add(Kind::Parse(ty), &[text]);
            g.eval(node).unwrap().to_string()
        };
        assert_eq!(parse(&mut g, Type::Money, "12.50 USD"), "Some(12.5 USD)");
        assert_eq!(parse(&mut g, Type::Money, "12.50 usd"), "None");
        assert_eq!(parse(&mut g, Type::Int, "42"), "Some(42)");
        assert_eq!(parse(&mut g, Type::Text, ""), "Some(\"\")");
        assert_eq!(g.two(Kind::Less, apple, banana), "true");
        assert_eq!(g.two(Kind::Equal, apple, apple), "true");
    }

    #[test]
    fn match_runs_the_branch_of_the_case_that_happened() {
        let mut g = Graph::default();
        let (five, ten, zero, oops) = (g.int(5), g.int(10), g.int(0), g.text("oops"));
        // twice(x) = x + x; size(error) = 0
        let x = g.param(0, 0);
        let sum = g.add(Kind::Add, &[x, x]);
        let twice = g.function(1, Type::Int, sum);
        let signature = Signature {
            params: vec![Type::Text],
            result: Type::Int,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let size = g.add(Kind::Fn, &[signature, zero]);

        let (some, none) = (
            g.add(Kind::Some, &[five]),
            g.add(Kind::None(Type::Int), &[]),
        );
        let (ok, err) = (
            g.add(Kind::Ok(Type::Text), &[five]),
            g.add(Kind::Err(Type::Int), &[oops]),
        );
        for (value, shown) in [
            (some, "Some(5)"),
            (none, "None"),
            (ok, "Ok(5)"),
            (err, r#"Err("oops")"#),
        ] {
            assert_eq!(g.eval(value).unwrap().to_string(), shown);
        }
        // The branch that is not chosen would overflow, so it must not run.
        let max = g.int(i64::MAX);
        let overflow = g.add(Kind::Add, &[max, max]);
        let bad = g.function(1, Type::Int, overflow);
        let bad_text = g.add(Kind::Fn, &[signature, overflow]);
        let cases = [
            ([some, twice, overflow], 10),
            ([none, bad, ten], 10),
            ([ok, twice, bad_text], 10),
            ([err, bad, size], 0),
        ];
        for (inputs, want) in cases {
            let node = g.add(Kind::Match, &inputs);
            assert_eq!(g.eval(node), Ok(Value::Int(want)));
        }
    }

    #[test]
    fn compound_values_have_text_forms_that_read_back() {
        use Type::{Int, Text};
        let pair = Type::Tuple(vec![Int, Text]);
        let forms = [
            (Type::list(Int), "[]"),
            (Type::list(Int), "[1, -2, 3]"),
            (
                Type::list(Text),
                r#"["a, b", "", "say \"hi\"", "back\\slash", "Привет"]"#,
            ),
            (Type::option(Type::option(Int)), "Some(None)"),
            (Type::option(Type::Money), "Some(12.5 USD)"),
            (Type::Result(Box::new(Int), Box::new(Text)), r#"Err("no")"#),
            (Type::Result(Box::new(Int), Box::new(Text)), "Ok(7)"),
            (pair.clone(), r#"(1, "x)")"#),
            (Type::list(pair.clone()), r#"[(1, "a"), (2, "]")]"#),
            (Type::Tuple(vec![]), "()"),
            (Type::list(Type::list(Type::Date)), "[[2026-12-21], []]"),
            (Type::Enum([Int, Text].into()), "0(-5)"),
            (Type::Enum([Int, Text].into()), r#"1("a)")"#),
            (
                Type::list(Type::Enum([Int, pair.clone()].into())),
                r#"[1((2, "b")), 0(3)]"#,
            ),
        ];
        for (ty, text) in forms {
            let value = Value::parse(&ty, text).unwrap();
            assert_eq!(value.to_string(), text, "{ty}");
        }
        for (ty, text) in [
            (Type::list(Int), "[1,2]"),
            (Type::list(Int), "[1, 2,]"),
            (Type::list(Int), "[ 1]"),
            (Type::list(Int), "[1] "),
            (Type::list(Int), "[x]"),
            (Type::list(Text), "[a]"),
            (Type::list(Text), r#"["a]"#),
            (Type::list(Text), r#"["a\n"]"#),
            (Type::option(Int), "Some(1"),
            (Type::option(Int), "None()"),
            (pair.clone(), "(1)"),
            (pair, r#"(1, "a", 2)"#),
            (Type::Result(Box::new(Int), Box::new(Text)), "Err(no)"),
            (Type::Enum([Int, Text].into()), "2(5)"),
            (Type::Enum([Int, Text].into()), "1(5)"),
            (Type::Enum([Int, Text].into()), "01(5)"),
            (Type::Enum([Int, Text].into()), "+0(5)"),
            (Type::Enum([Int, Text].into()), "0 (5)"),
            (Type::Enum([Int, Text].into()), "5"),
        ] {
            assert!(Value::parse(&ty, text).is_err(), "{ty} {text}");
        }
        // Text alone is not quoted.
        assert_eq!(Value::parse(&Text, "a\"b").unwrap().to_string(), "a\"b");
    }

    #[test]
    fn sort_keeps_the_order_of_equal_items() {
        let sort = |ty: Type, text: &str| {
            let mut g = Graph::default();
            let list = g.add(
                Kind::Param {
                    depth: 0,
                    index: 0,
                    ty: Type::list(ty.clone()),
                },
                &[],
            );
            let sorted = g.add(Kind::Sort, &[list]);
            let signature = g.add(
                Kind::Signature(Signature {
                    params: vec![Type::list(ty.clone())],
                    result: Type::list(ty.clone()),
                }),
                &[],
            );
            let program = g.add(Kind::Fn, &[signature, sorted]);
            let arg = Value::parse(&Type::list(ty), text).unwrap();
            run(&g, program, &[arg]).map(|v| v.to_string())
        };
        assert_eq!(sort(Type::Int, "[3, -1, 2]").unwrap(), "[-1, 2, 3]");
        assert_eq!(
            sort(Type::Text, r#"["b", "é", "a", "z"]"#).unwrap(),
            r#"["a", "b", "z", "é"]"#
        );
        // The same moment at two offsets: the first stays first.
        let moments = "[2026-12-21T12:00:00+03:00, 2026-12-21T09:00:00Z, 2026-12-21T08:00:00Z]";
        assert_eq!(
            sort(Type::DateTime, moments).unwrap(),
            "[2026-12-21T08:00:00+00:00, 2026-12-21T12:00:00+03:00, 2026-12-21T09:00:00+00:00]"
        );
        assert_eq!(
            sort(Type::Money, "[2 USD, 1 USD]").unwrap(),
            "[1 USD, 2 USD]"
        );
        let error = sort(Type::Money, "[2 USD, 1 EUR]").unwrap_err();
        assert!(
            error.to_string().contains("different currencies"),
            "{error}"
        );
    }

    #[test]
    fn maps_keep_keys_in_order() {
        let ty = Type::map(Type::Text, Type::Int);
        let read = |text: &str| Value::parse(&ty, text);
        let map = read(r#"{"a": 1, "b, c": 2, "é": 3}"#).unwrap();
        assert_eq!(map.to_string(), r#"{"a": 1, "b, c": 2, "é": 3}"#);
        for bad in [
            r#"{"b": 1, "a": 2}"#,
            r#"{"a": 1, "a": 2}"#,
            "{a: 1}",
            r#"{"a":1}"#,
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        let moments = Type::map(Type::Int, Type::DateTime);
        let text = "{1: 2026-12-21T09:00:00+03:00}";
        assert_eq!(Value::parse(&moments, text).unwrap().to_string(), text);
        let decimals = Type::map(Type::Decimal, Type::Int);
        let one = Value::parse(&decimals, "{1.0: 1}").unwrap();
        assert_eq!(one.to_string(), "{1: 1}");

        let run = |kind: Kind, inputs: &[Value]| strict(&kind, inputs).unwrap().to_string();
        let empty = run(Kind::Map(ty.clone()), &[]);
        assert_eq!(empty, "{}");
        let text = |t: &str| Value::Text(t.into());
        let put =
            |map: &Value, k, v| strict(&Kind::Put, &[map.clone(), text(k), Value::Int(v)]).unwrap();
        let map = put(&put(&put(&read("{}").unwrap(), "b", 1), "a", 2), "b", 3);
        assert_eq!(map.to_string(), r#"{"a": 2, "b": 3}"#);
        assert_eq!(run(Kind::Lookup, &[map.clone(), text("b")]), "Some(3)");
        assert_eq!(run(Kind::Lookup, &[map.clone(), text("c")]), "None");
        assert_eq!(run(Kind::Keys, &[map]), r#"["a", "b"]"#);
    }

    #[test]
    fn a_list_can_be_an_argument() {
        let mut g = Graph::default();
        let items = g.add(
            Kind::Param {
                depth: 0,
                index: 0,
                ty: Type::list(Type::Int),
            },
            &[],
        );
        let size = g.add(Kind::Size, &[items]);
        let signature = g.add(
            Kind::Signature(Signature {
                params: vec![Type::list(Type::Int)],
                result: Type::Int,
            }),
            &[],
        );
        let program = g.add(Kind::Fn, &[signature, size]);
        let list = Value::parse(&Type::list(Type::Int), "[4, 5]").unwrap();
        assert_eq!(run(&g, program, &[list]), Ok(Value::Int(2)));
        let wrong = Value::parse(&Type::list(Type::Text), r#"["a"]"#).unwrap();
        assert!(run(&g, program, &[wrong]).is_err());
    }

    #[test]
    fn a_program_takes_business_values_as_arguments() {
        let mut g = Graph::default();
        // with_tax(price, rate) = round(price * rate, 2 places, half even)
        let price = g.add(
            Kind::Param {
                depth: 0,
                index: 0,
                ty: Type::Money,
            },
            &[],
        );
        let rate = g.add(
            Kind::Param {
                depth: 0,
                index: 1,
                ty: Type::Decimal,
            },
            &[],
        );
        let product = g.add(Kind::Mul, &[price, rate]);
        let round = Kind::Round {
            places: 2,
            mode: "half_even".parse().unwrap(),
        };
        let body = g.add(round, &[product]);
        let signature = Signature {
            params: vec![Type::Money, Type::Decimal],
            result: Type::Money,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let with_tax = g.add(Kind::Fn, &[signature, body]);

        let money = |amount: &str| Value::Money(amount.parse().unwrap(), "EUR".parse().unwrap());
        let rate = Value::Decimal("1.2".parse().unwrap());
        assert_eq!(
            run(&g, with_tax, &[money("10.99"), rate.clone()]),
            Ok(money("13.19"))
        );
        let wrong = run(&g, with_tax, &[rate.clone(), rate])
            .unwrap_err()
            .to_string();
        assert_eq!(
            wrong,
            "the arguments do not match the program type Fn(Money, Decimal) -> Money"
        );
        let option = Value::Option(None);
        assert!(run(&g, with_tax, &[money("1"), option]).is_err());
    }

    #[test]
    fn a_bound_external_node_runs_a_real_function() {
        use devon_core::External;
        let mut g = Graph::default();
        let external = |g: &mut Graph, symbol: &str, result: Type| {
            let signature = Signature {
                params: vec![Type::Text],
                result,
            };
            let signature = g.add(Kind::Signature(signature), &[]);
            let (package, version) = ("rust-std".into(), "1.100".into());
            let external = External {
                package,
                version,
                symbol: symbol.into(),
                lock: [0; 32],
            };
            g.add(Kind::External(Box::new(external)), &[signature])
        };
        let length = external(&mut g, "length", Type::Int);
        let broken = external(&mut g, "broken", Type::Int);
        let parse = external(&mut g, "parse", Type::result(Type::Int, Type::Text));
        let lost = external(&mut g, "lost", Type::Int);
        let bindings = move |hash| -> Result<Option<HostFn>, StoreError> {
            Ok(match hash {
                hash if hash == length => host("text.length").map(|(_, call)| call),
                hash if hash == parse => host("int.parse").map(|(_, call)| call),
                hash if hash == broken => Some(|_| Err("no network".into())),
                hash if hash == lost => return Err("disk is gone".into()),
                _ => None,
            })
        };
        let run = |g: &Graph, hash| {
            let get = |h| g.0.node(h);
            let result = Interpreter::new(&get).with_bindings(&bindings).eval(hash);
            result.map_or_else(|error| error.to_string(), |value| value.to_string())
        };

        let word = g.text("привет");
        let call = g.add(Kind::Call, &[length, word]);
        let twice = g.add(Kind::Add, &[call, call]);
        assert_eq!(run(&g, twice), "12");
        // A bound node is a function value: Match can use it as a branch.
        let some = g.add(Kind::Some, &[word]);
        let zero = g.int(0);
        let open = g.add(Kind::Match, &[some, length, zero]);
        assert_eq!(run(&g, open), "6");
        let number = g.text("42");
        let parsed = g.add(Kind::Call, &[parse, number]);
        assert_eq!(run(&g, parsed), "Ok(42)");

        let failed = g.add(Kind::Call, &[broken, word]);
        let text = format!("External {broken:?}: the bound function failed: no network");
        assert_eq!(run(&g, failed), text);
        // A store error is not read as "no binding".
        let failed = g.add(Kind::Call, &[lost, word]);
        assert_eq!(run(&g, failed), "store error: disk is gone");
    }

    #[test]
    fn an_external_node_does_not_run_without_a_binding() {
        use devon_core::External;
        let mut g = Graph::default();
        let signature = Signature {
            params: vec![Type::Int],
            result: Type::Int,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let (package, version, symbol) = ("math".into(), "1.0".into(), "abs".into());
        let external = External {
            package,
            version,
            symbol,
            lock: [0; 32],
        };
        let hash = g.add(Kind::External(Box::new(external)), &[signature]);
        let five = g.int(5);
        let call = g.add(Kind::Call, &[hash, five]);
        let (kind, fault) = ("External", Fault::External);
        assert_eq!(g.eval(call), Err(EvalError::Node { hash, kind, fault }));
        let text = format!("External {hash:?}: an external node needs a binding to run");
        assert_eq!(g.eval(call).unwrap_err().to_string(), text);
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
