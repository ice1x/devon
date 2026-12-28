//! Type checks. The type of a node comes from its kind and its inputs.

use crate::types::Found;
use crate::{Hash, Kind, Node, Signature, Type};
use std::collections::{BTreeMap, HashMap};
use std::{error::Error, fmt};

/// An error of the store a node is read from.
pub type StoreError = Box<dyn Error + Send + Sync>;

/// How the checker reads a node. `None` means the node is not stored.
pub type Lookup<'a> = &'a dyn Fn(Hash) -> Result<Option<Node>, StoreError>;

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
    /// `Self` has another type than the function it is in.
    Me { want: Type, got: Type },
    /// `Case` names a case that its type does not have.
    Case { index: u32, ty: Type },
    /// Input 0 of a `Call` is not a function.
    NotFunction { got: Type },
    /// The kind has no rule for an input 0 of this type.
    NoRule { got: Type },
    /// A binding points to a node that is not external.
    NotExternal,
    /// A route gives another number of values than its handler takes.
    Values { want: usize, got: usize },
    /// A call would put a type with a function inside in place of a type
    /// parameter.
    Generic { ty: Type },
    /// A call cannot tell a type parameter of its result from its inputs.
    Unsolved { ty: Type },
}

/// The parameters that a node reads from functions around it:
/// (depth, index) and the type it expects there.
pub type Free = BTreeMap<(u32, u32), Type>;

/// The index in `Free` of a `Self` node: it reads the function itself.
pub const SELF: u32 = u32::MAX;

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
            Self::NotValue => f.write_str("this node is not a value"),
            Self::Values { want, got } => write!(
                f,
                "the route gives {got} values, but the handler takes {want}"
            ),
            Self::NotExternal => {
                f.write_str("input 0 must be an external node: only they have bindings")
            }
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
            Self::Me { want, got } => {
                write!(f, "Self is used as {got}, but the function is {want}")
            }
            Self::Unbound { depth, index: SELF } => {
                write!(f, "Self at depth {depth} is outside every Fn")
            }
            Self::Unbound { depth, index } => {
                write!(f, "parameter ({depth}, {index}) is outside every Fn")
            }
            Self::NotFunction { got } => write!(f, "input 0 must be a function, but it is {got}"),
            Self::Case { index, ty } => write!(f, "the type {ty} has no case {index}"),
            Self::NoRule { got } => write!(f, "does not work when input 0 is {got}"),
            Self::Generic { ty } => {
                write!(
                    f,
                    "a type parameter cannot be {ty}: it has a function inside"
                )
            }
            Self::Unsolved { ty } => write!(f, "the inputs do not tell the type {ty}"),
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

    /// Check a node before it is saved. A signature and a binding are
    /// not values, so they have their own small rules.
    pub fn check_node(&mut self, hash: Hash) -> Result<(), TypeError> {
        let node = self.node(hash)?;
        let kind = node.kind.name();
        let fail = |problem| {
            Err(TypeError::Node {
                hash,
                kind,
                problem,
            })
        };
        match (&node.kind, &node.inputs[..]) {
            (Kind::Signature(_), []) => Ok(()),
            (Kind::Binding { .. }, [external]) => match self.node(*external)?.kind {
                Kind::External(_) => self.check_part(*external).map(drop),
                _ => fail(Problem::NotExternal),
            },
            (Kind::Binding { .. }, inputs) => fail(Problem::Inputs {
                want: 1,
                got: inputs.len(),
            }),
            (Kind::Route(route), [handler]) => {
                let signature = match self.check(*handler)? {
                    Type::Fn(signature) => signature,
                    got => return fail(Problem::NotFunction { got }),
                };
                let (want, got) = (signature.params.len(), route.values());
                // A request is text, so only simple values can be read from it.
                let hard = |ty: &&Type| {
                    matches!(
                        ty,
                        Type::Fn(_)
                            | Type::Option(_)
                            | Type::Result(..)
                            | Type::List(_)
                            | Type::Tuple(_)
                            | Type::Map(..)
                            | Type::Enum(_)
                    )
                };
                match signature.params.iter().find(hard) {
                    _ if want != got => fail(Problem::Values { want, got }),
                    Some(got) => fail(Problem::NoRule { got: got.clone() }),
                    None if route.body && signature.params[want - 1] != Type::Text => {
                        let got = signature.params[want - 1].clone();
                        fail(Problem::Input {
                            index: want - 1,
                            want: Type::Text,
                            got,
                        })
                    }
                    None => Ok(()),
                }
            }
            (Kind::Route(_), inputs) => fail(Problem::Inputs {
                want: 1,
                got: inputs.len(),
            }),
            _ => self.check_part(hash).map(drop),
        }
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
            // An external node has the type of its signature and no body.
            Kind::External(_) => {
                let &[signature] = &node.inputs[..] else {
                    let (want, got) = (1, node.inputs.len());
                    return Err(fail(Problem::Inputs { want, got }));
                };
                let Kind::Signature(signature) = self.node(signature)?.kind else {
                    return Err(fail(Problem::NotSignature));
                };
                let (ty, free) = (Type::Fn(Box::new(signature)), Free::new());
                Checked { ty, free }
            }
            kind => {
                let mut free = Free::new();
                match kind {
                    Kind::Param { depth, index, ty } => {
                        drop(free.insert((*depth, *index), ty.clone()))
                    }
                    Kind::Recur { depth, ty } => drop(free.insert((*depth, SELF), ty.clone())),
                    _ => {}
                }
                let mut types = Vec::with_capacity(node.inputs.len());
                let mut closed = false;
                for input in &node.inputs {
                    let input = self.check_part(*input)?;
                    closed = closed || types.is_empty() && input.free.is_empty();
                    for (key, ty) in input.free {
                        if free.insert(key, ty.clone()).is_some_and(|old| old != ty) {
                            let (depth, index) = key;
                            return Err(fail(Problem::Conflict { depth, index }));
                        }
                    }
                    types.push(input.ty);
                }
                // A closed function reads nothing from around it, so its type
                // parameters are its own: the call makes them real.
                if let (Kind::Call, true, Some(Type::Fn(signature))) = (kind, closed, types.first())
                {
                    types[0] = real(signature, &types[1..]).map_err(fail)?;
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
        let ty = Type::Fn(Box::new(signature.clone()));
        for ((depth, index), got) in body.free {
            if depth > 0 {
                free.insert((depth - 1, index), got);
            } else if index == SELF {
                if got != ty {
                    return Err(fail(Problem::Me { want: ty, got }));
                }
            } else if signature.params.get(index as usize) != Some(&got) {
                let want = signature.params.get(index as usize).cloned();
                return Err(fail(Problem::Param { index, want, got }));
            }
        }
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
    use Type::{Bool, Date, DateTime, Decimal, Duration, Int, Money, Text};
    // The type of input 0 chooses the rule of a kind that has several.
    let first = inputs.first().unwrap_or(&Int).clone();
    let literal = |ty: Type| expect(inputs, &[]).and(Ok(ty));
    match kind {
        Kind::Int(_) => literal(Int),
        Kind::Bool(_) => literal(Bool),
        Kind::Text(_) => literal(Text),
        Kind::Decimal(_) => literal(Decimal),
        Kind::Date(_) => literal(Date),
        Kind::DateTime(_) => literal(DateTime),
        Kind::Duration(_) => literal(Duration),
        Kind::Param { ty, .. } => literal(ty.clone()),
        Kind::Recur { ty, .. } => match ty {
            Type::Fn(_) => literal(ty.clone()),
            got => Err(Problem::NotFunction { got: got.clone() }),
        },
        Kind::None(ty) => literal(Type::option(ty.clone())),
        Kind::Map(ty) => match ty {
            Type::Map(key, _) if KEYS.contains(key.as_ref()) => literal(ty.clone()),
            _ => Err(Problem::NoRule { got: ty.clone() }),
        },
        // The time between two moments or days; a moment moved by a duration,
        // a day by days; else two values of one type. Text is joined.
        Kind::Sub if first == DateTime && inputs.get(1) == Some(&DateTime) => {
            expect(inputs, &[DateTime, DateTime]).and(Ok(Duration))
        }
        Kind::Sub if first == Date && inputs.get(1) == Some(&Date) => {
            expect(inputs, &[Date, Date]).and(Ok(Int))
        }
        Kind::Add | Kind::Sub if first == DateTime => {
            expect(inputs, &[DateTime, Duration]).and(Ok(first))
        }
        Kind::Add | Kind::Sub if first == Date => expect(inputs, &[Date, Int]).and(Ok(first)),
        Kind::Add => same(inputs, &[Int, Decimal, Money, Duration, Text]),
        Kind::Sub => same(inputs, &[Int, Decimal, Money, Duration]),
        // Money times a decimal; else two numbers of one type.
        Kind::Mul if first == Money => expect(inputs, &[Money, Decimal]).and(Ok(first)),
        Kind::Mul => same(inputs, &[Int, Decimal]),
        // Money divided by a decimal; else two numbers of one type.
        Kind::Div { .. } if first == Money => expect(inputs, &[Money, Decimal]).and(Ok(first)),
        Kind::Div { places: 1.., .. } if first == Int => Err(Problem::NoRule { got: Int }),
        Kind::Div { .. } => same(inputs, &[Int, Decimal]),
        Kind::Less => same(inputs, &ORDERED).and(Ok(Bool)),
        Kind::Sort => match &first {
            Type::List(item) if ORDERED.contains(item.as_ref()) => {
                expect(inputs, std::slice::from_ref(&first)).and(Ok(first.clone()))
            }
            _ => Err(Problem::NoRule { got: first }),
        },
        Kind::Not => expect(inputs, &[Bool]).and(Ok(Bool)),
        Kind::DateOf => expect(inputs, &[DateTime]).and(Ok(Date)),
        Kind::Year | Kind::Month | Kind::Day | Kind::Weekday => {
            expect(inputs, &[Date]).and(Ok(Int))
        }
        Kind::AddMonths => expect(inputs, &[Date, Int]).and(Ok(Date)),
        Kind::Length => expect(inputs, &[Text]).and(Ok(Int)),
        Kind::Slice => expect(inputs, &[Text, Int, Int]).and(Ok(Text)),
        Kind::Contains => expect(inputs, &[Text, Text]).and(Ok(Bool)),
        Kind::ToDecimal => expect(inputs, &[Int]).and(Ok(Decimal)),
        Kind::ToInt => expect(inputs, &[Decimal]).and(Ok(Int)),
        Kind::Amount => expect(inputs, &[Money]).and(Ok(Decimal)),
        Kind::Currency => expect(inputs, &[Money]).and(Ok(Text)),
        Kind::Tuple => Ok(Type::Tuple(inputs.to_vec())),
        Kind::Case { index, ty } => match ty {
            Type::Enum(cases) if (*index as usize) < cases.len() => {
                expect(inputs, &cases[*index as usize..=*index as usize]).and(Ok(ty.clone()))
            }
            _ => Err(Problem::Case {
                index: *index,
                ty: ty.clone(),
            }),
        },
        // Switch: one function for each case; all give the type that the
        // first one gives.
        Kind::Switch => match &first {
            Type::Enum(cases) if !cases.is_empty() => {
                let result = match inputs.get(1) {
                    Some(Type::Fn(signature)) => signature.result.clone(),
                    _ => Int,
                };
                let branches = cases
                    .iter()
                    .map(|case| Type::function([case.clone()], result.clone()));
                let want: Vec<_> = std::iter::once(first.clone()).chain(branches).collect();
                expect(inputs, &want).and(Ok(result))
            }
            _ => Err(Problem::NoRule { got: first }),
        },
        Kind::Field(index) => match &first {
            Type::Tuple(items) if (*index as usize) < items.len() => {
                expect(inputs, std::slice::from_ref(&first)).and(Ok(items[*index as usize].clone()))
            }
            _ => Err(Problem::NoRule { got: first }),
        },
        Kind::Split => expect(inputs, &[Text, Text]).and(Ok(Type::list(Text))),
        Kind::Join => expect(inputs, &[Type::list(Text), Text]).and(Ok(Text)),
        Kind::List(item) => {
            let want = vec![item.clone(); inputs.len()];
            expect(inputs, &want).and(Ok(Type::list(item.clone())))
        }
        Kind::Put | Kind::Lookup | Kind::Keys => match &first {
            Type::Map(key, value) => match kind {
                Kind::Put => expect(inputs, &[first.clone(), *key.clone(), *value.clone()])
                    .and(Ok(first.clone())),
                Kind::Lookup => expect(inputs, &[first.clone(), *key.clone()])
                    .and(Ok(Type::option(*value.clone()))),
                _ => expect(inputs, std::slice::from_ref(&first)).and(Ok(Type::list(*key.clone()))),
            },
            _ => Err(Problem::NoRule { got: first }),
        },
        Kind::Size | Kind::Get | Kind::Append => match &first {
            Type::List(item) => match kind {
                Kind::Size => expect(inputs, std::slice::from_ref(&first)).and(Ok(Int)),
                Kind::Get => {
                    expect(inputs, &[first.clone(), Int]).and(Ok(Type::option(*item.clone())))
                }
                _ => expect(inputs, &[first.clone(), *item.clone()]).and(Ok(first.clone())),
            },
            _ => Err(Problem::NoRule { got: first }),
        },
        // Only the types with a text form of their own.
        Kind::Show if shown(&first) => expect(inputs, &[first]).and(Ok(Text)),
        Kind::Show => Err(Problem::NoRule { got: first }),
        Kind::Parse(ty) if shown(ty) && !ty.any(&|ty| matches!(ty, Type::Var(_))) => {
            expect(inputs, &[Text]).and(Ok(Type::option(ty.clone())))
        }
        Kind::Parse(ty) => Err(Problem::NoRule { got: ty.clone() }),
        Kind::And | Kind::Or => expect(inputs, &[Bool, Bool]).and(Ok(Bool)),
        Kind::Equal => match first {
            Type::Fn(_) => Err(Problem::NoRule { got: first }),
            _ => expect(inputs, &[first.clone(), first]).and(Ok(Bool)),
        },
        Kind::Money(_) => expect(inputs, &[Decimal]).and(Ok(Money)),
        Kind::Round { .. } if first == Money => expect(inputs, &[Money]).and(Ok(Money)),
        Kind::Round { .. } => expect(inputs, &[Decimal]).and(Ok(Decimal)),
        Kind::Some => expect(inputs, std::slice::from_ref(&first)).and(Ok(Type::option(first))),
        Kind::Ok(error) => {
            expect(inputs, std::slice::from_ref(&first)).and(Ok(Type::result(first, error.clone())))
        }
        Kind::Err(ok) => {
            expect(inputs, std::slice::from_ref(&first)).and(Ok(Type::result(ok.clone(), first)))
        }
        Kind::Match => {
            // Both branches give the type that the first branch gives.
            let result = match inputs.get(1) {
                Some(Type::Fn(signature)) => signature.result.clone(),
                _ => Int,
            };
            let branch = |value: &Type| Type::function([value.clone()], result.clone());
            let want = match &first {
                // Option: what to do with the value, and the result if there is none.
                Type::Option(value) => [first.clone(), branch(value), result.clone()],
                // Result: what to do with the good value, and with the error.
                Type::Result(ok, error) => [first.clone(), branch(ok), branch(error)],
                _ => return Err(Problem::NoRule { got: first }),
            };
            expect(inputs, &want).and(Ok(result))
        }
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
        Kind::Fold => {
            // list, start value, body(value so far, item) -> next value
            let Type::List(item) = &first else {
                return Err(Problem::NoRule { got: first });
            };
            let value = inputs.get(1).unwrap_or(&Int).clone();
            let body = Type::function([value.clone(), *item.clone()], value.clone());
            expect(inputs, &[first.clone(), value.clone(), body]).and(Ok(value))
        }
        Kind::Loop => {
            // count, start value, body(value so far, step number) -> next value
            let value = inputs.get(1).unwrap_or(&Int).clone();
            let body = Type::function([value.clone(), Int], value.clone());
            expect(inputs, &[Int, value.clone(), body]).and(Ok(value))
        }
        Kind::Signature(_) => expect(inputs, &[]).and(Err(Problem::NotValue)),
        Kind::Binding { .. } | Kind::Route(_) => Err(Problem::NotValue),
        Kind::Fn | Kind::External(_) => unreachable!("it has its own rule in the checker"),
    }
}

/// Two inputs of one type, and the kind works on that type.
fn same(inputs: &[Type], allowed: &[Type]) -> Result<Type, Problem> {
    let first = inputs.first().unwrap_or(&allowed[0]).clone();
    if inputs.len() == 2 && !allowed.contains(&first) {
        return Err(Problem::NoRule { got: first });
    }
    expect(inputs, &[first.clone(), first.clone()]).and(Ok(first))
}

/// The types that `Less` and `Sort` work on.
const ORDERED: [Type; 7] = [
    Type::Int,
    Type::Decimal,
    Type::Money,
    Type::Date,
    Type::DateTime,
    Type::Duration,
    Type::Text,
];

/// The key types of a map: for them, neither less nor more means equal.
const KEYS: [Type; 5] = [
    Type::Int,
    Type::Decimal,
    Type::Date,
    Type::Duration,
    Type::Text,
];

/// The type of a generic function at one call: the types of the inputs
/// take the place of its type parameters.
fn real(signature: &Signature, inputs: &[Type]) -> Result<Type, Problem> {
    let mut found = Found::new();
    for (param, input) in signature.params.iter().zip(inputs) {
        param.bind(input, &mut found);
    }
    let function = |ty: &Type| matches!(ty, Type::Fn(_));
    if let Some(ty) = found.values().find(|ty| ty.any(&function)) {
        return Err(Problem::Generic { ty: ty.clone() });
    }
    let var = |ty: &Type| matches!(ty, Type::Var(at) if !found.contains_key(at));
    if signature.result.any(&var) {
        let ty = signature.result.clone();
        return Err(Problem::Unsolved { ty });
    }
    Ok(Type::Fn(Box::new(signature.clone())).put(&found))
}

/// Does the type have a text form? Every type but a function has one.
fn shown(ty: &Type) -> bool {
    match ty {
        Type::Fn(_) => false,
        Type::Option(inner) | Type::List(inner) => shown(inner),
        Type::Result(ok, error) => shown(ok) && shown(error),
        Type::Tuple(items) => items.iter().all(shown),
        Type::Enum(cases) => cases.iter().all(shown),
        Type::Map(_, value) => shown(value),
        _ => true,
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

    /// One value of a simple type.
    fn literal(g: &Graph, ty: &Type) -> Hash {
        use crate::Duration;
        let kind = match ty {
            Type::Int => Kind::Int(1),
            Type::Text => Kind::Text("a".into()),
            Type::Decimal => Kind::Decimal("1.5".parse().unwrap()),
            Type::Date => Kind::Date("2026-12-18".parse().unwrap()),
            Type::DateTime => Kind::DateTime("2026-12-18T09:30:00Z".parse().unwrap()),
            Type::Duration => Kind::Duration(Duration(1)),
            Type::Money => {
                let amount = literal(g, &Type::Decimal);
                return g.add(Kind::Money("USD".parse().unwrap()), &[amount]);
            }
            Type::Bool => Kind::Bool(true),
            other => panic!("no literal of {other}"),
        };
        g.add(kind, &[])
    }

    fn simple() -> [Type; 8] {
        use Type::*;
        [Int, Bool, Text, Decimal, Money, Date, DateTime, Duration]
    }

    #[test]
    fn literals_have_their_types() {
        let g = Graph::default();
        for ty in simple() {
            assert_eq!(g.check(literal(&g, &ty)), Ok(ty));
        }
        let int = g.int(1);
        let extra = g.add(Kind::Text("a".into()), &[int]);
        assert_eq!(g.problem(extra), Problem::Inputs { want: 0, got: 1 });
        let money = g.add(Kind::Money("USD".parse().unwrap()), &[int]);
        let wrong = Problem::Input {
            index: 0,
            want: Type::Decimal,
            got: Int,
        };
        assert_eq!(g.problem(money), wrong);
    }

    #[test]
    fn add_sub_mul_less_and_equal_work_on_the_types_they_know() {
        use Type::{Date, DateTime, Decimal, Duration, Money, Text};
        let g = Graph::default();
        let two = |kind: Kind, a: &Type, b: &Type| g.add(kind, &[literal(&g, a), literal(&g, b)]);
        for ty in simple() {
            let known = |types: &[Type]| types.contains(&ty);
            let cases = [
                (
                    Kind::Add,
                    known(&[Int, Decimal, Money, Duration, Text]),
                    ty.clone(),
                ),
                (
                    Kind::Sub,
                    known(&[Int, Decimal, Money, Duration]),
                    ty.clone(),
                ),
                (Kind::Mul, known(&[Int, Decimal]), ty.clone()),
                (
                    Kind::Less,
                    known(&[Int, Decimal, Money, Date, DateTime, Duration, Text]),
                    Bool,
                ),
                (Kind::Equal, true, Bool),
            ];
            for (kind, known, result) in cases {
                // Time and money have their own rules, tested below.
                let moment =
                    matches!(kind, Kind::Add | Kind::Sub) && [Date, DateTime].contains(&ty);
                if moment || (kind == Kind::Mul && ty == Money) {
                    continue;
                }
                let node = two(kind.clone(), &ty, &ty);
                match known {
                    true => assert_eq!(g.check(node), Ok(result), "{} of {ty}", kind.name()),
                    false => assert_eq!(g.problem(node), Problem::NoRule { got: ty.clone() }),
                }
            }
        }
        // Two different types never mix.
        let wrong = |want: Type, got: Type| Problem::Input {
            index: 1,
            want,
            got,
        };
        assert_eq!(
            g.problem(two(Kind::Add, &Decimal, &Int)),
            wrong(Decimal, Int)
        );
        assert_eq!(
            g.problem(two(Kind::Less, &Date, &DateTime)),
            wrong(Date, DateTime)
        );
        assert_eq!(g.problem(two(Kind::Equal, &Text, &Int)), wrong(Text, Int));
        assert_eq!(
            g.problem(two(Kind::Add, &Money, &Decimal)),
            wrong(Money, Decimal)
        );

        for kind in [Kind::Add, Kind::Sub] {
            assert_eq!(
                g.check(two(kind.clone(), &DateTime, &Duration)),
                Ok(DateTime)
            );
            assert_eq!(g.check(two(kind.clone(), &Date, &Int)), Ok(Date));
            assert_eq!(g.problem(two(kind, &Date, &Duration)), wrong(Int, Duration));
        }
        assert_eq!(g.check(two(Kind::Sub, &DateTime, &DateTime)), Ok(Duration));
        assert_eq!(g.check(two(Kind::Sub, &Date, &Date)), Ok(Int));
        assert_eq!(
            g.problem(two(Kind::Add, &DateTime, &DateTime)),
            wrong(Duration, DateTime)
        );
        assert_eq!(g.problem(two(Kind::Add, &Date, &Date)), wrong(Int, Date));
        assert_eq!(
            g.problem(two(Kind::Sub, &Date, &DateTime)),
            wrong(Int, DateTime)
        );
        assert_eq!(g.check(two(Kind::Mul, &Money, &Decimal)), Ok(Money));
        assert_eq!(
            g.problem(two(Kind::Mul, &Money, &Money)),
            wrong(Decimal, Money)
        );
        assert_eq!(
            g.problem(two(Kind::Mul, &Decimal, &Money)),
            wrong(Decimal, Money)
        );

        let function = g.function(&[], Int, g.int(1));
        let equal = g.add(Kind::Equal, &[function, function]);
        let got = Type::function([], Int);
        assert_eq!(g.problem(equal), Problem::NoRule { got });
    }

    #[test]
    fn not_and_or_work_on_bool() {
        let g = Graph::default();
        let (yes, one) = (literal(&g, &Bool), g.int(1));
        assert_eq!(g.check(g.add(Kind::Not, &[yes])), Ok(Bool));
        for kind in [Kind::And, Kind::Or] {
            assert_eq!(g.check(g.add(kind.clone(), &[yes, yes])), Ok(Bool));
            let wrong = Problem::Input {
                index: 1,
                want: Bool,
                got: Int,
            };
            assert_eq!(g.problem(g.add(kind, &[yes, one])), wrong);
        }
        let wrong = Problem::Input {
            index: 0,
            want: Bool,
            got: Int,
        };
        assert_eq!(g.problem(g.add(Kind::Not, &[one])), wrong);
    }

    #[test]
    fn text_functions_work_on_text() {
        use Type::Text;
        let g = Graph::default();
        let (text, one) = (literal(&g, &Text), g.int(1));
        assert_eq!(g.check(g.add(Kind::Length, &[text])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Slice, &[text, one, one])), Ok(Text));
        assert_eq!(g.check(g.add(Kind::Contains, &[text, text])), Ok(Bool));
        let wrong = |index, want, got| Problem::Input { index, want, got };
        assert_eq!(g.problem(g.add(Kind::Length, &[one])), wrong(0, Text, Int));
        assert_eq!(
            g.problem(g.add(Kind::Slice, &[text, one, text])),
            wrong(2, Int, Text)
        );
        assert_eq!(
            g.problem(g.add(Kind::Contains, &[text, one])),
            wrong(1, Text, Int)
        );
    }

    #[test]
    fn maps_have_keys_of_simple_ordered_types() {
        let g = Graph::default();
        let ty = Type::map(Type::Text, Int);
        let empty = g.add(Kind::Map(ty.clone()), &[]);
        assert_eq!(g.check(empty), Ok(ty.clone()));
        let (key, one) = (literal(&g, &Type::Text), g.int(1));
        let put = g.add(Kind::Put, &[empty, key, one]);
        assert_eq!(g.check(put), Ok(ty.clone()));
        assert_eq!(
            g.check(g.add(Kind::Lookup, &[put, key])),
            Ok(Type::option(Int))
        );
        assert_eq!(
            g.check(g.add(Kind::Keys, &[put])),
            Ok(Type::list(Type::Text))
        );
        let wrong = Problem::Input {
            index: 1,
            want: Type::Text,
            got: Int,
        };
        assert_eq!(g.problem(g.add(Kind::Put, &[empty, one, one])), wrong);
        for key in [Type::DateTime, Type::Money, Bool, Type::list(Int)] {
            let ty = Type::map(key, Int);
            let no_rule = Problem::NoRule { got: ty.clone() };
            assert_eq!(g.problem(g.add(Kind::Map(ty), &[])), no_rule);
        }
        assert_eq!(
            g.problem(g.add(Kind::Keys, &[one])),
            Problem::NoRule { got: Int }
        );
    }

    #[test]
    fn lists_hold_items_of_one_type() {
        let g = Graph::default();
        let (one, yes) = (g.int(1), g.add(Kind::Equal, &[g.int(1), g.int(1)]));
        let list = g.add(Kind::List(Int), &[one, one]);
        let ints = Type::list(Int);
        assert_eq!(g.check(list), Ok(ints.clone()));
        assert_eq!(g.check(g.add(Kind::List(Bool), &[])), Ok(Type::list(Bool)));
        assert_eq!(g.check(g.add(Kind::Size, &[list])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Sort, &[list])), Ok(ints.clone()));
        let flags = g.add(Kind::List(Bool), &[yes]);
        let no_rule = Problem::NoRule {
            got: Type::list(Bool),
        };
        assert_eq!(g.problem(g.add(Kind::Sort, &[flags])), no_rule);
        let get = g.add(Kind::Get, &[list, one]);
        assert_eq!(g.check(get), Ok(Type::option(Int)));
        assert_eq!(g.check(g.add(Kind::Append, &[list, one])), Ok(ints.clone()));
        let wrong = |index, want, got| Problem::Input { index, want, got };
        let mixed = g.add(Kind::List(Int), &[one, yes]);
        assert_eq!(g.problem(mixed), wrong(1, Int, Bool));
        assert_eq!(
            g.problem(g.add(Kind::Append, &[list, yes])),
            wrong(1, Int, Bool)
        );
        assert_eq!(
            g.problem(g.add(Kind::Get, &[list, list])),
            wrong(1, Int, ints.clone())
        );
        assert_eq!(
            g.problem(g.add(Kind::Size, &[one])),
            Problem::NoRule { got: Int }
        );
        let text = literal(&g, &Type::Text);
        let words = g.add(Kind::Split, &[text, text]);
        assert_eq!(g.check(words), Ok(Type::list(Type::Text)));
        assert_eq!(g.check(g.add(Kind::Join, &[words, text])), Ok(Type::Text));
        let texts = Type::list(Type::Text);
        assert_eq!(
            g.problem(g.add(Kind::Join, &[list, text])),
            wrong(0, texts, ints)
        );
    }

    #[test]
    fn conversions_go_between_numbers_and_money() {
        use Type::{Decimal, Money};
        let g = Graph::default();
        let (int, decimal, money) = (g.int(1), literal(&g, &Decimal), literal(&g, &Money));
        assert_eq!(g.check(g.add(Kind::ToDecimal, &[int])), Ok(Decimal));
        assert_eq!(g.check(g.add(Kind::ToInt, &[decimal])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Amount, &[money])), Ok(Decimal));
        assert_eq!(g.check(g.add(Kind::Currency, &[money])), Ok(Type::Text));
        let wrong = |want, got| Problem::Input {
            index: 0,
            want,
            got,
        };
        assert_eq!(g.problem(g.add(Kind::ToInt, &[int])), wrong(Decimal, Int));
        assert_eq!(
            g.problem(g.add(Kind::Amount, &[decimal])),
            wrong(Money, Decimal)
        );
    }

    #[test]
    fn a_tuple_holds_values_by_place() {
        let g = Graph::default();
        let (one, text) = (g.int(1), literal(&g, &Type::Text));
        let pair = g.add(Kind::Tuple, &[one, text]);
        let ty = Type::Tuple(vec![Int, Type::Text]);
        assert_eq!(g.check(pair), Ok(ty.clone()));
        assert_eq!(g.check(g.add(Kind::Tuple, &[])), Ok(Type::Tuple(vec![])));
        assert_eq!(g.check(g.add(Kind::Field(0), &[pair])), Ok(Int));
        assert_eq!(g.check(g.add(Kind::Field(1), &[pair])), Ok(Type::Text));
        let outside = g.add(Kind::Field(2), &[pair]);
        assert_eq!(g.problem(outside), Problem::NoRule { got: ty.clone() });
        assert_eq!(
            g.problem(g.add(Kind::Field(0), &[one])),
            Problem::NoRule { got: Int }
        );
        let two = g.add(Kind::Field(0), &[pair, one]);
        assert_eq!(g.problem(two), Problem::Inputs { want: 1, got: 2 });
    }

    #[test]
    fn a_variant_is_one_case_and_switch_runs_a_branch_for_each() {
        let g = Graph::default();
        let (one, text) = (g.int(1), literal(&g, &Type::Text));
        let ty = Type::Enum([Int, Type::Text].into());
        let case = |index, input| {
            g.add(
                Kind::Case {
                    index,
                    ty: ty.clone(),
                },
                &[input],
            )
        };
        let (number, word) = (case(0, one), case(1, text));
        assert_eq!(g.check(number), Ok(ty.clone()));
        assert_eq!(g.check(word), Ok(ty.clone()));
        let wrong = case(0, text);
        let problem = Problem::Input {
            index: 0,
            want: Int,
            got: Type::Text,
        };
        assert_eq!(g.problem(wrong), problem);
        let outside = case(2, one);
        assert_eq!(
            g.problem(outside),
            Problem::Case {
                index: 2,
                ty: ty.clone()
            }
        );
        assert_eq!(
            g.check(outside).unwrap_err().to_string(),
            format!("Case {outside:?}: the type Enum<Int, Text> has no case 2")
        );
        let not_enum = g.add(Kind::Case { index: 0, ty: Int }, &[one]);
        assert_eq!(g.problem(not_enum), Problem::Case { index: 0, ty: Int });

        // Switch: one function for each case, all with the same result.
        let int = g.function(&[Int], Bool, g.add(Kind::Less, &[g.param(0, 0, Int), one]));
        let text_branch = g.function(
            &[Type::Text],
            Bool,
            g.add(Kind::Equal, &[g.param(0, 0, Type::Text), text]),
        );
        assert_eq!(
            g.check(g.add(Kind::Switch, &[word, int, text_branch])),
            Ok(Bool)
        );
        let short = g.add(Kind::Switch, &[word, int]);
        assert_eq!(g.problem(short), Problem::Inputs { want: 3, got: 2 });
        let swapped = g.add(Kind::Switch, &[word, text_branch, int]);
        let want = Type::function([Int], Bool);
        let problem = Problem::Input {
            index: 1,
            want,
            got: Type::function([Type::Text], Bool),
        };
        assert_eq!(g.problem(swapped), problem);
        assert_eq!(
            g.problem(g.add(Kind::Switch, &[one, int])),
            Problem::NoRule { got: Int }
        );
    }

    #[test]
    fn fold_runs_a_function_on_each_item() {
        let g = Graph::default();
        let (one, list) = (g.int(1), g.add(Kind::List(Int), &[g.int(1)]));
        let item = g.param(0, 1, Int);
        let body = g.function(&[Bool, Int], Bool, g.add(Kind::Less, &[item, item]));
        let yes = g.add(Kind::Equal, &[one, one]);
        assert_eq!(g.check(g.add(Kind::Fold, &[list, yes, body])), Ok(Bool));
        let want = Type::function([Int, Int], Int);
        let got = Type::function([Bool, Int], Bool);
        assert_eq!(
            g.problem(g.add(Kind::Fold, &[list, one, body])),
            Problem::Input {
                index: 2,
                want,
                got
            }
        );
        assert_eq!(
            g.problem(g.add(Kind::Fold, &[one, one, body])),
            Problem::NoRule { got: Int }
        );
    }

    #[test]
    fn show_and_parse_work_on_types_with_a_text_form() {
        use Type::Text;
        let g = Graph::default();
        for ty in simple() {
            let value = literal(&g, &ty);
            assert_eq!(g.check(g.add(Kind::Show, &[value])), Ok(Text));
            let text = literal(&g, &Text);
            let parse = g.add(Kind::Parse(ty.clone()), &[text]);
            assert_eq!(g.check(parse), Ok(Type::option(ty)));
        }
        let some = g.add(Kind::Some, &[g.int(1)]);
        assert_eq!(g.check(g.add(Kind::Show, &[some])), Ok(Text));
        let text = literal(&g, &Text);
        let nested = Type::list(Type::Tuple(vec![Type::option(Int), Text]));
        let parse = g.add(Kind::Parse(nested.clone()), &[text]);
        assert_eq!(g.check(parse), Ok(Type::option(nested)));
        let got = Type::list(Type::function([], Int));
        let no_rule = Problem::NoRule { got: got.clone() };
        assert_eq!(g.problem(g.add(Kind::Parse(got), &[text])), no_rule);
        let wrong = Problem::Input {
            index: 0,
            want: Text,
            got: Int,
        };
        assert_eq!(g.problem(g.add(Kind::Parse(Int), &[g.int(1)])), wrong);
    }

    #[test]
    fn date_parts_work_on_dates() {
        use Type::{Date, DateTime};
        let g = Graph::default();
        let (day, moment, one) = (literal(&g, &Date), literal(&g, &DateTime), g.int(1));
        assert_eq!(g.check(g.add(Kind::DateOf, &[moment])), Ok(Date));
        for kind in [Kind::Year, Kind::Month, Kind::Day, Kind::Weekday] {
            assert_eq!(g.check(g.add(kind.clone(), &[day])), Ok(Int));
            let wrong = Problem::Input {
                index: 0,
                want: Date,
                got: DateTime,
            };
            assert_eq!(g.problem(g.add(kind, &[moment])), wrong);
        }
        assert_eq!(g.check(g.add(Kind::AddMonths, &[day, one])), Ok(Date));
        let wrong = Problem::Input {
            index: 1,
            want: Int,
            got: Date,
        };
        assert_eq!(g.problem(g.add(Kind::AddMonths, &[day, day])), wrong);
    }

    #[test]
    fn div_works_on_numbers_and_money() {
        use crate::Rounding;
        let g = Graph::default();
        let div = |places, a: &Type, b: &Type| {
            let mode = Rounding::HalfEven;
            g.add(
                Kind::Div { places, mode },
                &[literal(&g, a), literal(&g, b)],
            )
        };
        assert_eq!(g.check(div(0, &Int, &Int)), Ok(Int));
        assert_eq!(
            g.check(div(2, &Type::Decimal, &Type::Decimal)),
            Ok(Type::Decimal)
        );
        assert_eq!(
            g.check(div(2, &Type::Money, &Type::Decimal)),
            Ok(Type::Money)
        );
        // An Int has no fraction to keep.
        assert_eq!(g.problem(div(2, &Int, &Int)), Problem::NoRule { got: Int });
        assert_eq!(
            g.problem(div(2, &Type::Money, &Type::Money)),
            Problem::Input {
                index: 1,
                want: Type::Decimal,
                got: Type::Money
            }
        );
        let got = Type::Text;
        assert_eq!(g.problem(div(0, &got, &got)), Problem::NoRule { got });
    }

    #[test]
    fn round_keeps_the_type() {
        use crate::Rounding;
        let g = Graph::default();
        let round = || Kind::Round {
            places: 2,
            mode: Rounding::HalfEven,
        };
        for ty in [Type::Decimal, Type::Money] {
            assert_eq!(g.check(g.add(round(), &[literal(&g, &ty)])), Ok(ty));
        }
        let wrong = Problem::Input {
            index: 0,
            want: Type::Decimal,
            got: Int,
        };
        assert_eq!(g.problem(g.add(round(), &[g.int(1)])), wrong);
        assert_eq!(
            g.problem(g.add(round(), &[])),
            Problem::Inputs { want: 1, got: 0 }
        );
    }

    #[test]
    fn option_and_result_hold_the_types_of_their_values() {
        use Type::Text;
        let g = Graph::default();
        let (int, text) = (g.int(1), literal(&g, &Text));
        assert_eq!(g.check(g.add(Kind::Some, &[int])), Ok(Type::option(Int)));
        assert_eq!(
            g.check(g.add(Kind::None(Text), &[])),
            Ok(Type::option(Text))
        );
        assert_eq!(
            g.check(g.add(Kind::Ok(Text), &[int])),
            Ok(Type::result(Int, Text))
        );
        assert_eq!(
            g.check(g.add(Kind::Err(Int), &[text])),
            Ok(Type::result(Int, Text))
        );
        let some = g.add(Kind::Some, &[int]);
        assert_eq!(
            g.check(g.add(Kind::Some, &[some])),
            Ok(Type::option(Type::option(Int)))
        );
        for kind in [Kind::Some, Kind::Ok(Int), Kind::Err(Int)] {
            assert_eq!(
                g.problem(g.add(kind.clone(), &[])),
                Problem::Inputs { want: 1, got: 0 }
            );
            assert_eq!(
                g.problem(g.add(kind, &[int, int])),
                Problem::Inputs { want: 1, got: 2 }
            );
        }
        assert_eq!(
            g.problem(g.add(Kind::None(Int), &[int])),
            Problem::Inputs { want: 0, got: 1 }
        );
    }

    #[test]
    fn match_needs_one_branch_for_each_case() {
        use Type::Text;
        let g = Graph::default();
        let (int, text) = (g.int(1), literal(&g, &Text));
        let on_int = g.function(&[Int], Bool, g.add(Kind::Less, &[g.param(0, 0, Int), int]));
        let on_text = g.function(
            &[Text],
            Bool,
            g.add(Kind::Equal, &[g.param(0, 0, Text), text]),
        );
        let flag = literal(&g, &Bool);
        let (some, none) = (g.add(Kind::Some, &[int]), g.add(Kind::None(Int), &[]));
        let (ok, err) = (
            g.add(Kind::Ok(Text), &[int]),
            g.add(Kind::Err(Int), &[text]),
        );

        for option in [some, none] {
            assert_eq!(
                g.check(g.add(Kind::Match, &[option, on_int, flag])),
                Ok(Bool)
            );
        }
        for result in [ok, err] {
            assert_eq!(
                g.check(g.add(Kind::Match, &[result, on_int, on_text])),
                Ok(Bool)
            );
        }
        let wrong = |index, want, got| Problem::Input { index, want, got };
        let (int_branch, text_branch) = (Type::function([Int], Bool), Type::function([Text], Bool));
        // The branch must take the value inside, and both branches give one type.
        let bad = g.add(Kind::Match, &[some, on_text, flag]);
        assert_eq!(
            g.problem(bad),
            wrong(1, int_branch.clone(), text_branch.clone())
        );
        let bad = g.add(Kind::Match, &[some, on_int, int]);
        assert_eq!(g.problem(bad), wrong(2, Bool, Int));
        let bad = g.add(Kind::Match, &[ok, on_int, on_int]);
        assert_eq!(g.problem(bad), wrong(2, text_branch, int_branch));
        let bad = g.add(Kind::Match, &[ok, int, on_text]);
        assert_eq!(g.problem(bad), wrong(1, Type::function([Int], Int), Int));
        let bad = g.add(Kind::Match, &[some, on_int]);
        assert_eq!(g.problem(bad), Problem::Inputs { want: 3, got: 2 });
        let bad = g.add(Kind::Match, &[int, on_int, flag]);
        assert_eq!(g.problem(bad), Problem::NoRule { got: Int });
    }

    #[test]
    fn an_external_node_has_the_type_of_its_signature() {
        use crate::External;
        let g = Graph::default();
        let external = |symbol: &str| {
            let (package, version) = ("http".to_string(), "1.2".to_string());
            let (symbol, lock) = (symbol.to_string(), [7; 32]);
            Kind::External(Box::new(External {
                package,
                version,
                symbol,
                lock,
            }))
        };
        let params = vec![Type::Text];
        let signature = g.add(
            Kind::Signature(Signature {
                params,
                result: Int,
            }),
            &[],
        );
        let get = g.add(external("get"), &[signature]);
        assert_eq!(g.check(get), Ok(Type::function([Type::Text], Int)));
        // The same signature and another thing: another node.
        assert_ne!(g.add(external("post"), &[signature]), get);
        // It is called like any function.
        let url = g.add(Kind::Text("https://example.com".into()), &[]);
        assert_eq!(g.check(g.add(Kind::Call, &[get, url])), Ok(Int));
        let wrong = Problem::Input {
            index: 1,
            want: Type::Text,
            got: Int,
        };
        assert_eq!(g.problem(g.add(Kind::Call, &[get, g.int(1)])), wrong);

        assert_eq!(
            g.problem(g.add(external("get"), &[url])),
            Problem::NotSignature
        );
        let none = Problem::Inputs { want: 1, got: 0 };
        assert_eq!(g.problem(g.add(external("get"), &[])), none);
    }

    #[test]
    fn a_binding_is_only_for_an_external_node() {
        use crate::External;
        let g = Graph::default();
        let check_node =
            |hash| Checker::new(&|h| Ok(g.0.borrow().get(&h).cloned())).check_node(hash);
        let problem = |hash| match check_node(hash) {
            Err(TypeError::Node { problem, .. }) => problem,
            other => panic!("{other:?}"),
        };
        let binding = || Kind::Binding {
            target: "interpreter".into(),
            function: "text.length".into(),
        };
        let signature = g.add(
            Kind::Signature(Signature {
                params: vec![Type::Text],
                result: Int,
            }),
            &[],
        );
        let (package, version, symbol) = ("rust-std".into(), "1".into(), "len".into());
        let external = External {
            package,
            version,
            symbol,
            lock: [0; 32],
        };
        let external = g.add(Kind::External(Box::new(external)), &[signature]);

        let bound = g.add(binding(), &[external]);
        assert_eq!(check_node(bound), Ok(()));
        assert_eq!(check_node(signature), Ok(()));
        assert_eq!(check_node(external), Ok(()));
        // Our own code cannot hide behind a binding.
        let own = g.function(&[], Int, g.int(1));
        assert_eq!(problem(g.add(binding(), &[own])), Problem::NotExternal);
        assert_eq!(
            problem(g.add(binding(), &[])),
            Problem::Inputs { want: 1, got: 0 }
        );
        // A binding is not a value: nothing can read it or run it.
        assert_eq!(g.problem(bound), Problem::NotValue);
        assert_eq!(problem(g.add(Kind::Some, &[bound])), Problem::NotValue);
    }

    #[test]
    fn a_route_must_fit_its_handler() {
        use crate::Route;
        use Type::Text;
        let g = Graph::default();
        let check_node =
            |hash| Checker::new(&|h| Ok(g.0.borrow().get(&h).cloned())).check_node(hash);
        let problem = |hash| match check_node(hash) {
            Err(TypeError::Node { problem, .. }) => problem,
            other => panic!("{other:?}"),
        };
        let route = |path: &str, query: &[&str], body: bool| {
            let query = query.iter().map(|key| key.to_string()).collect();
            Kind::Route(Box::new(Route {
                method: "GET".into(),
                path: path.into(),
                query,
                body,
            }))
        };
        let handler = |params: &[Type]| g.function(params, Int, g.int(1));
        let two = handler(&[Int, Text]);

        for kind in [
            route("/a/{}/b/{}", &[], false),
            route("/a/{}", &["q"], false),
            route("/a", &["q"], true),
            route("/{}", &[], true),
        ] {
            assert_eq!(check_node(g.add(kind, &[two])), Ok(()));
        }
        assert_eq!(
            check_node(g.add(route("/", &[], false), &[handler(&[])])),
            Ok(())
        );
        assert_eq!(
            problem(g.add(route("/a", &[], false), &[two])),
            Problem::Values { want: 2, got: 0 }
        );
        assert_eq!(
            problem(g.add(route("/{}/{}", &["q"], false), &[two])),
            Problem::Values { want: 2, got: 3 }
        );
        // The body is text.
        let wrong = Problem::Input {
            index: 1,
            want: Text,
            got: Int,
        };
        assert_eq!(
            problem(g.add(route("/{}", &[], true), &[handler(&[Int, Int])])),
            wrong
        );
        let hard = handler(&[Type::option(Int)]);
        assert_eq!(
            problem(g.add(route("/{}", &[], false), &[hard])),
            Problem::NoRule {
                got: Type::option(Int)
            }
        );
        assert_eq!(
            problem(g.add(route("/", &[], false), &[g.int(1)])),
            Problem::NotFunction { got: Int }
        );
        assert_eq!(
            problem(g.add(route("/", &[], false), &[])),
            Problem::Inputs { want: 1, got: 0 }
        );
        // A handler is a whole program.
        let open = g.function(&[], Int, g.param(1, 0, Int));
        assert_eq!(
            problem(g.add(route("/", &[], false), &[open])),
            Problem::Unbound { depth: 0, index: 0 }
        );
        assert_eq!(
            g.problem(g.add(route("/", &[], false), &[handler(&[])])),
            Problem::NotValue
        );
    }

    #[test]
    fn a_wrong_input_type_is_rejected() {
        let g = Graph::default();
        let a = g.int(2);
        let less = g.add(Kind::Less, &[a, a]);
        let wrong = |index, want, got| Problem::Input { index, want, got };
        assert_eq!(g.problem(g.add(Kind::Add, &[a, less])), wrong(1, Int, Bool));
        let no_rule = Problem::NoRule { got: Bool };
        assert_eq!(g.problem(g.add(Kind::Mul, &[less, a])), no_rule);
        assert_eq!(g.problem(g.add(Kind::Less, &[less, a])), no_rule);
        assert_eq!(no_rule.to_string(), "does not work when input 0 is Bool");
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
    fn a_function_can_call_itself_through_self() {
        let g = Graph::default();
        let me = |depth, ty| g.add(Kind::Recur { depth, ty }, &[]);
        let int_to_int = Type::function([Int], Int);
        // factorial(n) = if n < 1 then 1 else n * factorial(n - 1)
        let n = g.param(0, 0, Int);
        let less = g.add(Kind::Less, &[n, g.int(1)]);
        let before = g.add(Kind::Sub, &[n, g.int(1)]);
        let again = g.add(Kind::Call, &[me(0, int_to_int.clone()), before]);
        let times = g.add(Kind::Mul, &[n, again]);
        let body = g.add(Kind::If, &[less, g.int(1), times]);
        let factorial = g.function(&[Int], Int, body);
        assert_eq!(g.check(factorial), Ok(int_to_int.clone()));
        // Self reads the frame of its function, like a parameter.
        let get = |h| Ok(g.0.borrow().get(&h).cloned());
        assert_eq!(Checker::new(&get).reach(again), Ok(Some(0)));

        // Self must have the type of the function it is in.
        let wrong = g.function(
            &[Bool],
            Int,
            g.add(Kind::Call, &[me(0, int_to_int.clone()), g.int(1)]),
        );
        let want = Type::function([Bool], Int);
        let problem = Problem::Me {
            want,
            got: int_to_int.clone(),
        };
        assert_eq!(g.problem(wrong), problem);
        assert_eq!(
            problem_text(&g, wrong),
            "Self is used as Fn(Int) -> Int, but the function is Fn(Bool) -> Int"
        );
        // It must be a function and inside one.
        assert_eq!(g.problem(me(0, Int)), Problem::NotFunction { got: Int });
        let outside = me(0, int_to_int.clone());
        assert_eq!(
            g.problem(outside),
            Problem::Unbound {
                depth: 0,
                index: SELF
            }
        );
        assert_eq!(
            problem_text(&g, outside),
            "Self at depth 0 is outside every Fn"
        );
    }

    fn problem_text(g: &Graph, hash: Hash) -> String {
        let text = g.check(hash).unwrap_err().to_string();
        text.split_once(": ").unwrap().1.to_owned()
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

    #[test]
    fn a_call_puts_real_types_in_place_of_type_parameters() {
        use Type::{Text, Tuple, Var};
        let g = Graph::default();
        let (a, b) = (Var(0), Var(1));
        // first(items: List<A>) -> Option<A>
        let items = g.param(0, 0, Type::list(a.clone()));
        let get = g.add(Kind::Get, &[items, g.int(0)]);
        let first = g.function(&[Type::list(a.clone())], Type::option(a.clone()), get);
        let first_type = Type::function([Type::list(a.clone())], Type::option(a.clone()));
        assert_eq!(g.check(first), Ok(first_type));
        let numbers = g.add(Kind::List(Int), &[g.int(1)]);
        assert_eq!(
            g.check(g.add(Kind::Call, &[first, numbers])),
            Ok(Type::option(Int))
        );
        let words = g.add(Kind::List(Text), &[g.add(Kind::Text("a".into()), &[])]);
        assert_eq!(
            g.check(g.add(Kind::Call, &[first, words])),
            Ok(Type::option(Text))
        );

        // swap(pair: (A, B)) -> (B, A)
        let pair = Tuple(vec![a.clone(), b.clone()]);
        let p = g.param(0, 0, pair.clone());
        let swapped = g.add(
            Kind::Tuple,
            &[g.add(Kind::Field(1), &[p]), g.add(Kind::Field(0), &[p])],
        );
        let swap = g.function(&[pair], Tuple(vec![b.clone(), a.clone()]), swapped);
        let real = g.add(Kind::Tuple, &[g.int(1), g.add(Kind::Text("x".into()), &[])]);
        assert_eq!(
            g.check(g.add(Kind::Call, &[swap, real])),
            Ok(Tuple(vec![Text, Int]))
        );

        // same(x: A, y: A) -> A: both inputs must get the same type.
        let same = g.function(&[a.clone(), a.clone()], a.clone(), g.param(0, 0, a.clone()));
        let text = g.add(Kind::Text("x".into()), &[]);
        let call = g.add(Kind::Call, &[same, g.int(1), text]);
        let want = Problem::Input {
            index: 2,
            want: Int,
            got: Text,
        };
        assert_eq!(g.problem(call), want);
        // A type parameter cannot be a function, so Equal never sees one.
        let call = g.add(Kind::Call, &[same, first, first]);
        let got = Type::function([Type::list(a.clone())], Type::option(a.clone()));
        assert_eq!(g.problem(call), Problem::Generic { ty: got });
        // nothing() -> Option<A>: the call cannot tell what A is.
        let nothing = g.function(
            &[],
            Type::option(a.clone()),
            g.add(Kind::None(a.clone()), &[]),
        );
        let call = g.add(Kind::Call, &[nothing]);
        assert_eq!(
            g.problem(call),
            Problem::Unsolved {
                ty: Type::option(a.clone())
            }
        );

        // Inside the function a type parameter is only equal to itself.
        let x = g.param(0, 0, a.clone());
        let add = g.add(Kind::Add, &[x, x]);
        assert_eq!(g.problem(add), Problem::NoRule { got: a.clone() });
        let bad = g.function(std::slice::from_ref(&a), a.clone(), g.int(1));
        assert!(matches!(g.problem(bad), Problem::Input { index: 1, .. }));
        let equal = g.add(Kind::Equal, &[x, x]);
        assert_eq!(g.check_part(equal).map(|c| c.ty), Ok(Bool));
        let parse = g.add(Kind::Parse(a.clone()), &[text]);
        assert_eq!(g.problem(parse), Problem::NoRule { got: a.clone() });
        // A function given as a parameter is not made real by a call:
        // apply(f: Fn(A) -> A, n: Int) cannot give n to f.
        let f = g.param(0, 0, Type::function([a.clone()], a.clone()));
        let call = g.add(Kind::Call, &[f, g.param(0, 1, Int)]);
        let apply = g.function(
            &[Type::function([a.clone()], a.clone()), Int],
            a.clone(),
            call,
        );
        assert!(g.check(apply).is_err());
    }
}
