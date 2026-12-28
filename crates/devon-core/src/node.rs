//! A node of the program graph.

use crate::{Currency, Date, DateTime, Decimal, Duration, Hash, Rounding, Signature, Type};

/// What a node does. A kind carries its own data, so data never
/// mismatches the kind.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A constant number.
    Int(i64),
    /// `true` or `false`.
    Bool(bool),
    Add,
    Sub,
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
    /// The function this node is in, `depth` functions out, as a value,
    /// so a function can call itself. It holds the function type.
    Recur {
        depth: u32,
        ty: Type,
    },
    /// A value of case `index` of the `Enum` type `ty`, from its input.
    Case {
        index: u32,
        ty: Type,
    },
    /// Inputs: an `Enum` value, then one function for each case. Only
    /// the function of its case runs.
    Switch,
    Text(String),
    Decimal(Decimal),
    Date(Date),
    DateTime(DateTime),
    Duration(Duration),
    /// Money from a decimal amount, in this currency.
    Money(Currency),
    /// Keep `places` digits of the fraction of a decimal or of money.
    Round {
        places: u8,
        mode: Rounding,
    },
    /// `a / b` with `places` digits of fraction, rounded with `mode`.
    /// `places` is 0 for `Int`.
    Div {
        places: u8,
        mode: Rounding,
    },
    /// The opposite of a `Bool`.
    Not,
    /// The second input runs only if the first is true.
    And,
    /// The second input runs only if the first is false.
    Or,
    /// The day of a moment, in its own offset.
    DateOf,
    /// The year of a date.
    Year,
    /// The month of a date, 1 to 12.
    Month,
    /// The day of the month of a date, 1 to 31.
    Day,
    /// The day of the week of a date: 1 is Monday, 7 is Sunday.
    Weekday,
    /// A date moved by a number of months. A day the month does not
    /// have becomes the last day of the month.
    AddMonths,
    /// The number of characters (Unicode code points) of a text.
    Length,
    /// The characters of a text from `start` up to `end`, not with `end`.
    /// Both are counted in characters and kept inside the text.
    Slice,
    /// Is the second text inside the first?
    Contains,
    /// The text form of a value, as in the table of types.
    Show,
    /// Read a value of this type from its text form: `None` if the
    /// text is not one.
    Parse(Type),
    /// A list of this item type, of the inputs in order.
    List(Type),
    /// The number of items of a list.
    Size,
    /// The item of a list at a place from 0, or `None` if there is none.
    Get,
    /// A list with one more item at the end.
    Append,
    /// Cut a text at each place of a separator. An empty separator
    /// cuts it into characters.
    Split,
    /// Join a list of texts, with a separator between them.
    Join,
    /// A tuple of the inputs, in order.
    Tuple,
    /// The item of a tuple at this place, from 0.
    Field(u32),
    /// An `Int` as a `Decimal`.
    ToDecimal,
    /// A whole `Decimal` as an `Int`. A fraction is an error.
    ToInt,
    /// The amount of money, as a `Decimal`.
    Amount,
    /// The currency of money, as `Text`.
    Currency,
    /// A list in `Less` order; equal items keep their order.
    Sort,
    /// An empty map of this `Map<K, V>` type.
    Map(Type),
    /// A map with one more key, or a new value for a key it has.
    Put,
    /// The value of a key in a map, as an `Option`.
    Lookup,
    /// The keys of a map, in order.
    Keys,
    /// Run a function on each item of a list, from the first: it gets
    /// the value so far and the item, and gives the next value.
    Fold,
    /// Are two values of one type the same?
    Equal,
    /// An `Option` with a value.
    Some,
    /// An `Option` with no value of this type.
    None(Type),
    /// A good `Result`. It holds the type of the error it could be.
    Ok(Type),
    /// An error `Result`. It holds the type of the good value it could be.
    Err(Type),
    /// Open an `Option` or a `Result`: one branch for each case.
    Match,
    /// A thing from a library, like an HTTP call. Input: its signature
    /// node. It has no body: a binding outside the graph does the work.
    External(Box<External>),
    /// Connects an external node (the input) to a real function of one
    /// target language. It is data for a build or a run, not a value.
    Binding {
        target: String,
        function: String,
    },
    /// One line of the web route table: which requests go to the
    /// handler function (the input). It is data, not a value.
    Route(Box<Route>),
}

/// How a web request becomes the arguments of a handler. The values
/// are given to the parameters in this order: path, query, body.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Route {
    pub method: String,
    /// Like `/orders/{}/items`: each `{}` is one value.
    pub path: String,
    /// The keys of the query string to read.
    pub query: Vec<String>,
    /// Give the request body to the last parameter, as text.
    pub body: bool,
}

impl Route {
    /// How many values the route gives to the handler.
    pub fn values(&self) -> usize {
        self.path.matches("{}").count() + self.query.len() + usize::from(self.body)
    }
}

/// Which library thing an external node stands for. All of it is part
/// of the hash, so a new library version is a new node.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct External {
    pub package: String,
    pub version: String,
    /// The name of the thing inside the package.
    pub symbol: String,
    /// The hash of the lock file that fixes every package under it.
    pub lock: [u8; 32],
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
            Self::Bool(_) => "Bool",
            Self::Add => "Add",
            Self::Sub => "Sub",
            Self::Div { .. } => "Div",
            Self::Not => "Not",
            Self::And => "And",
            Self::Or => "Or",
            Self::DateOf => "DateOf",
            Self::Year => "Year",
            Self::Month => "Month",
            Self::Day => "Day",
            Self::Weekday => "Weekday",
            Self::AddMonths => "AddMonths",
            Self::Length => "Length",
            Self::Slice => "Slice",
            Self::Contains => "Contains",
            Self::Show => "Show",
            Self::Parse(_) => "Parse",
            Self::List(_) => "List",
            Self::Size => "Size",
            Self::Get => "Get",
            Self::Append => "Append",
            Self::Fold => "Fold",
            Self::Split => "Split",
            Self::Join => "Join",
            Self::Tuple => "Tuple",
            Self::Field(_) => "Field",
            Self::ToDecimal => "ToDecimal",
            Self::ToInt => "ToInt",
            Self::Amount => "Amount",
            Self::Currency => "Currency",
            Self::Sort => "Sort",
            Self::Map(_) => "Map",
            Self::Put => "Put",
            Self::Lookup => "Lookup",
            Self::Keys => "Keys",
            Self::Mul => "Mul",
            Self::Less => "Less",
            Self::If => "If",
            Self::Loop => "Loop",
            Self::Call => "Call",
            Self::Signature(_) => "Signature",
            Self::Fn => "Fn",
            Self::Param { .. } => "Param",
            Self::Recur { .. } => "Self",
            Self::Case { .. } => "Case",
            Self::Switch => "Switch",
            Self::Text(_) => "Text",
            Self::Decimal(_) => "Decimal",
            Self::Date(_) => "Date",
            Self::DateTime(_) => "DateTime",
            Self::Duration(_) => "Duration",
            Self::Money(_) => "Money",
            Self::Round { .. } => "Round",
            Self::Equal => "Equal",
            Self::Some => "Some",
            Self::None(_) => "None",
            Self::Ok(_) => "Ok",
            Self::Err(_) => "Err",
            Self::Match => "Match",
            Self::External(_) => "External",
            Self::Binding { .. } => "Binding",
            Self::Route(_) => "Route",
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
