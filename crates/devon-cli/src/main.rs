//! The `devon` command-line tool.

mod build;
mod draw;
mod json;
mod kit;
mod optimize;
mod records;
mod short;
mod syntax;
mod target;
mod web;

use clap::{Parser, Subcommand, ValueEnum};
use devon_core::DateTime;
use devon_core::{Checker, Hash, Kind, Node, Route, Type};
use devon_eval::compiled::generate;
use devon_eval::{FUNCTIONS, Interpreter, TARGET, Value, host};
use devon_store::{
    Drevo, GraphIndex, Name, NameStore, NodeStore, RecordStore, Result, reindex, save,
};
use records::{Example, Link};
use serde_json::json;
use short::Hashes;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use target::Target;

#[derive(Parser)]
#[command(about = "Programs as a graph of nodes")]
struct Cli {
    /// Where the store is on disk.
    #[arg(long, global = true, default_value = ".devon/db")]
    store: PathBuf,
    #[command(subcommand)]
    command: Command,
}

/// `factorial IMPLEMENTS REQ-12 at 1d808845`, and `stale, now ...`
/// when the name moved since.
fn link_line(store: &impl NameStore, known: &Hashes, link: &Link) -> Result<String> {
    let Link {
        subject,
        relation,
        target,
        at,
    } = link;
    let subject = subject
        .parse()
        .map_or(subject.clone(), |hash| known.short(hash));
    let mut line = format!("{subject} {relation} {target} at {}", known.short(*at));
    if let Some(name) = store.name(&subject)?.filter(|name| name.hash != *at) {
        line += &format!(", stale: now {}", known.short(name.hash));
    }
    Ok(line)
}

/// The review status of a hash. A hash with no review is open.
#[derive(Clone, Copy, ValueEnum)]
enum Status {
    Approved,
    Rejected,
}

#[derive(Clone, Copy, ValueEnum)]
enum Relation {
    Implements,
    DocumentedBy,
    DecidedIn,
}

#[derive(Subcommand)]
enum Command {
    /// Check a node, save it, print its hash
    AddNode { json: String },
    /// Bind an external node to a real function of a target language
    Bind {
        external: String,
        function: String,
        #[arg(long, default_value = TARGET)]
        target: String,
    },
    /// Send web requests that fit a path to a handler function
    Route {
        method: String,
        /// Like `/orders/{}`: each `{}` is one value for the handler
        path: String,
        handler: String,
        /// Query keys to read, like `page,size`
        #[arg(long, value_delimiter = ',')]
        query: Vec<String>,
        /// Give the request body to the last parameter
        #[arg(long)]
        body: bool,
    },
    /// Write the routes and their handlers as one web app
    Export {
        file: PathBuf,
        #[arg(long, default_value = "python")]
        target: String,
    },
    /// List the target languages: rust and the data targets
    Targets,
    /// Copy a data target to the targets folder to change it
    NewTarget {
        name: String,
        #[arg(long, default_value = "python")]
        from: String,
    },
    /// Run the test kit of a data target: many small programs must give
    /// the same lines as the interpreter
    Kit { target: String },
    /// Serve the routes over HTTP on this machine
    Serve {
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
    /// Print every place a name had, oldest first
    History { name: String },
    /// Say what a function gives for these arguments. Prints if it passes
    Example {
        node: String,
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
        /// The result, in the text form of its type. Put it before the node
        #[arg(long, allow_hyphen_values = true)]
        gives: String,
    },
    /// Run the examples of a node. For a name, also the examples of its
    /// earlier hashes
    Examples {
        node: String,
        /// Run them as code in this language
        #[arg(long)]
        target: Option<String>,
    },
    /// Run every example of a name on the old code and on the graph. It
    /// passes only if both give every expected result
    ImportCheck {
        name: String,
        /// The old code: a command that takes the arguments and prints
        /// the result
        #[arg(last = true, required = true)]
        old: Vec<String>,
    },
    /// Run the examples of every name. A result is kept by the hash of
    /// the function and the example, so only changed code runs again
    Test {
        /// Run them as code in this language
        #[arg(long)]
        target: Option<String>,
    },
    /// Set the review status of a node, or print what a review needs
    Review {
        node: String,
        status: Option<Status>,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Link a name or a hash to knowledge: a requirement, a document or
    /// a decision
    Link {
        node: String,
        relation: Relation,
        /// What the node is linked to, like `REQ-12` or a URL
        target: String,
    },
    /// Print the links of a node, or every link. A link is stale when its
    /// name moved after the link was made
    Links { node: Option<String> },
    /// Print what an AI agent needs to work on one node, inside a budget:
    /// its type, review, links, examples, users and body
    Context {
        node: String,
        /// The most tokens to print; a token is about 4 characters
        #[arg(long, default_value_t = 1000)]
        budget: usize,
    },
    /// Type-check a node and everything under it, print its type
    Check { node: String },
    /// Run a program and print the result
    Run {
        /// Make code in this language and run that. Put it before the node
        #[arg(long)]
        target: Option<String>,
        node: String,
        /// Arguments of the function, in the text form of their types
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Print a node and what it depends on
    Deps {
        node: String,
        /// How many steps down to go
        #[arg(long, default_value_t = 1)]
        depth: usize,
    },
    /// Print the nodes that use this node
    Dependents {
        node: String,
        /// Only the nearest named functions that use it, through any nodes
        #[arg(long)]
        names: bool,
    },
    /// Build the graph index again from the node store
    Reindex,
    /// Show which named nodes would change if `old` became `new`
    Replace { old: String, new: String },
    /// Move a name to a new hash, and every named node that uses the old
    /// one to a new hash too, if the types match and the examples pass
    Update { name: String, node: String },
    /// List the named functions of a type, like `Fn(Int) -> Int`
    Find { ty: String },
    /// List nodes without a name that two or more nodes read: each one
    /// is a good new function
    Clones,
    /// List nodes of known shapes: strategy, match, state machine, fold
    /// and pipeline
    Patterns,
    /// List nodes of the shape of the body of a function: each parameter
    /// is a hole that matches any node of its type
    Match { pattern: String },
    /// Print a function as a draw.io file
    Draw {
        node: Option<String>,
        /// A new version of `node`: draw it, and color what changed
        new: Option<String>,
        /// How many names down to open named functions
        #[arg(long, default_value_t = 0)]
        depth: u32,
        /// Draw one box for each group of functions that read each other
        #[arg(long)]
        systems: bool,
        /// Draw the functions of the group of this name
        #[arg(long)]
        system: Option<String>,
    },
    /// Print only the nodes that differ between two nodes, and where
    Diff { old: String, new: String },
    /// Compute what is known before a run, then move the name as
    /// `update` does
    Optimize { name: String },
    /// Set or move a name
    Name {
        name: String,
        node: String,
        /// Names of the function parameters, like `a,b`
        #[arg(long, value_delimiter = ',')]
        params: Vec<String>,
    },
    /// Print one node
    Show { node: String },
    /// Read functions written as text from a file, save them with names
    Add { file: PathBuf },
    /// Write a named function as text
    Print {
        name: Option<String>,
        /// Every type name and named function, in an order `add` reads
        #[arg(long, conflicts_with = "name")]
        all: bool,
    },
}

/// A name or the start of a hash, as the user typed it.
fn resolve(store: &impl NameStore, known: &Hashes, text: &str) -> Result<Hash> {
    match store.name(text)? {
        Some(name) => Ok(name.hash),
        None => known.find(text),
    }
}

/// The known shapes of a node, by the kinds of the node and its inputs.
fn patterns<S: NodeStore + GraphIndex>(store: &S, hash: Hash) -> Result<Vec<&'static str>> {
    let node = stored(store, hash)?;
    let kind = |at: usize| -> Result<Option<Kind>> {
        let input = node.inputs.get(at).map(|input| stored(store, *input));
        Ok(input.transpose()?.map(|input| input.kind))
    };
    let mut found = vec![];
    match node.kind {
        Kind::Call if matches!(kind(0)?, Some(Kind::Param { .. })) => found.push("strategy"),
        Kind::Fn => {
            if let Some(Kind::Signature(signature)) = kind(0)? {
                let is_fn = |ty: &Type| matches!(ty, Type::Fn(_));
                if signature.params.iter().any(is_fn) && is_fn(&signature.result) {
                    found.push("decorator");
                }
            }
            // A call of its own parameter between fixed steps.
            if let [_, body] = node.inputs[..]
                && !param_call(store, body)?
                && calls_param(store, body)?
            {
                found.push("template method");
            }
        }
        Kind::List(_) | Kind::Tuple | Kind::Put => {
            for at in 0..node.inputs.len() {
                if kind(at)? == Some(Kind::Fn) {
                    found.push("command");
                    break;
                }
            }
        }
        Kind::Switch => found.push("match"),
        Kind::Loop | Kind::Fold => {
            // The body is an `Fn`: its signature, then what it gives.
            let body = node.inputs.get(2).map(|body| stored(store, *body));
            let body = body
                .transpose()?
                .and_then(|body| body.inputs.get(1).copied());
            let body = body.map(|body| stored(store, body)).transpose()?;
            if body.is_some_and(|body| body.kind == Kind::Switch) {
                found.push("state machine");
            } else if node.kind == Kind::Fold {
                found.push("fold");
            }
        }
        _ => {}
    }
    if calls(store, hash)? > 2 {
        let mut top = true;
        for user in store.dependents(hash)? {
            let user = stored(store, user)?;
            top &= !(user.kind == Kind::Call && user.inputs[1..].contains(&hash));
        }
        found.extend(top.then_some("pipeline"));
    }
    Ok(found)
}

/// Does `node` have the shape of `pattern`? A parameter of the pattern
/// function (`depth` functions out) is a hole: it matches any node of its
/// type, and the same node at each place it is used.
fn fits(
    store: &impl NodeStore,
    checker: &mut Checker,
    (pattern, node): (Hash, Hash),
    depth: u32,
    holes: &mut HashMap<u32, Hash>,
) -> Result<bool> {
    let shape = stored(store, pattern)?;
    if let Kind::Param {
        depth: at,
        index,
        ty,
    } = &shape.kind
        && *at == depth
    {
        let typed = checker
            .check_part(node)
            .is_ok_and(|checked| checked.ty == *ty);
        return Ok(typed && *holes.entry(*index).or_insert(node) == node);
    }
    let found = stored(store, node)?;
    if shape.kind != found.kind || shape.inputs.len() != found.inputs.len() {
        return Ok(false);
    }
    let depth = depth + u32::from(shape.kind == Kind::Fn);
    for pair in shape.inputs.iter().zip(&found.inputs) {
        if !fits(store, checker, (*pair.0, *pair.1), depth, holes)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Is this a `Call` of a parameter of the function it is in?
fn param_call(store: &impl NodeStore, hash: Hash) -> Result<bool> {
    let node = stored(store, hash)?;
    let callee = match (&node.kind, node.inputs.first()) {
        (Kind::Call, Some(callee)) => stored(store, *callee)?.kind,
        _ => return Ok(false),
    };
    Ok(matches!(callee, Kind::Param { depth: 0, .. }))
}

/// Does this body call a parameter of its function, outside inner
/// functions?
fn calls_param(store: &impl NodeStore, hash: Hash) -> Result<bool> {
    if param_call(store, hash)? {
        return Ok(true);
    }
    let node = stored(store, hash)?;
    if node.kind == Kind::Fn {
        return Ok(false);
    }
    for input in &node.inputs {
        if calls_param(store, *input)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How many `Call` nodes are in a row from this one, each an argument of
/// the one before.
fn calls(store: &impl NodeStore, hash: Hash) -> Result<usize> {
    let node = stored(store, hash)?;
    if node.kind != Kind::Call {
        return Ok(0);
    }
    let mut most = 0;
    for input in &node.inputs[1..] {
        most = most.max(calls(store, *input)?);
    }
    Ok(most + 1)
}

/// Every node that uses `old`, also through other nodes, and `old`. The
/// new node must have the same type.
fn above<S: NodeStore + GraphIndex>(store: &S, old: Hash, new: Hash) -> Result<HashSet<Hash>> {
    let get = |hash| store.node(hash);
    let mut checker = Checker::new(&get);
    let (was, will) = (checker.check_part(old)?, checker.check_part(new)?);
    if was != will {
        return Err(format!("the types differ: {} and {}", was.ty, will.ty).into());
    }
    let (mut changed, mut todo) = (HashSet::from([old]), vec![old]);
    while let Some(hash) = todo.pop() {
        let users = store.dependents(hash)?;
        todo.extend(users.into_iter().filter(|user| changed.insert(*user)));
    }
    Ok(changed)
}

/// Save `hash` again with the new inputs; `moved` gives the new hash of
/// each node done so far.
fn rewrite<S: NodeStore + GraphIndex>(
    store: &mut S,
    hash: Hash,
    changed: &HashSet<Hash>,
    moved: &mut HashMap<Hash, Hash>,
) -> Result<Hash> {
    if let Some(new) = moved.get(&hash) {
        return Ok(*new);
    }
    if !changed.contains(&hash) {
        return Ok(hash);
    }
    let mut node = stored(store, hash)?;
    for input in &mut node.inputs {
        *input = rewrite(store, *input, changed, moved)?;
    }
    let new = save(store, &node)?;
    moved.insert(hash, new);
    Ok(new)
}

/// Walk two nodes side by side. Where the kinds or the number of inputs
/// differ, keep the pair and its place: input numbers from the root.
fn diff(
    store: &impl NodeStore,
    (old, new): (Hash, Hash),
    place: &mut Vec<usize>,
    found: &mut Vec<(String, Hash, Hash)>,
) -> Result<()> {
    if old == new || found.iter().any(|(_, a, b)| (*a, *b) == (old, new)) {
        return Ok(());
    }
    let (a, b) = (stored(store, old)?, stored(store, new)?);
    if a.kind != b.kind || a.inputs.len() != b.inputs.len() {
        let at = place.iter().map(usize::to_string).collect::<Vec<_>>();
        let at = if at.is_empty() {
            "root".into()
        } else {
            at.join(".")
        };
        found.push((at, old, new));
        return Ok(());
    }
    for (i, pair) in a.inputs.into_iter().zip(b.inputs).enumerate() {
        place.push(i);
        diff(store, pair, place, found)?;
        place.pop();
    }
    Ok(())
}

/// The node with this hash, or an error.
fn stored(store: &impl NodeStore, hash: Hash) -> Result<Node> {
    Ok(store
        .node(hash)?
        .ok_or_else(|| format!("node {hash} is not in the store"))?)
}

/// How many parameters a node has: `None` if it is not a function.
fn param_count(store: &impl NodeStore, node: &Node) -> Result<Option<usize>> {
    // A function and an external node start with their signature.
    let (Kind::Fn | Kind::External(_), Some(signature)) = (&node.kind, node.inputs.first()) else {
        return Ok(None);
    };
    Ok(match stored(store, *signature)?.kind {
        Kind::Signature(signature) => Some(signature.params.len()),
        _ => None,
    })
}

/// One line about a node: hash, kind, data and names.
fn line(store: &(impl NodeStore + NameStore), known: &Hashes, hash: Hash) -> Result<String> {
    let node = stored(store, hash)?;
    // Names after the first `count` are of the functions inside.
    let count = param_count(store, &node)?.unwrap_or(0);
    let mut line = format!("{} {}", known.short(hash), node.kind.name());
    match node.kind {
        Kind::Int(value) => line += &format!(" {value}"),
        Kind::Bool(value) => line += &format!(" {value}"),
        Kind::Text(text) => line += &format!(" {text:?}"),
        Kind::Decimal(decimal) => line += &format!(" {decimal}"),
        Kind::Date(date) => line += &format!(" {date}"),
        Kind::DateTime(moment) => line += &format!(" {moment}"),
        Kind::Duration(duration) => line += &format!(" {duration}"),
        Kind::Money(currency) => line += &format!(" {currency}"),
        Kind::Binding { target, function } => line += &format!(" {target} {function}"),
        Kind::Route(route) => line += &format!(" {} {}", route.method, route.path),
        Kind::External(external) => {
            line += &format!(
                " {} {} {}",
                external.package, external.version, external.symbol
            );
        }
        Kind::Round { places, mode } => line += &format!(" {places} {mode}"),
        Kind::None(ty) | Kind::Ok(ty) | Kind::Err(ty) | Kind::Map(ty) => line += &format!(" {ty}"),
        Kind::Param { depth, index, ty } => line += &format!(" {depth}.{index}: {ty}"),
        Kind::Recur { depth, ty } => line += &format!(" {depth}: {ty}"),
        Kind::Case { index, ty } => line += &format!(" {index} of {ty}"),
        Kind::Signature(signature) => line += &format!(" {}", Type::Fn(Box::new(signature))),
        _ => {}
    }
    for name in store.names()?.iter().filter(|name| name.hash == hash) {
        line += &format!(" = {}", name.name);
        let params = param_names(name);
        if !params.is_empty() {
            line += &format!("({})", params[..count.min(params.len())].join(", "));
        }
    }
    Ok(line)
}

/// Add the lines of a node and its inputs, `depth` steps down.
/// A node that was printed before is not opened again.
fn deps<S: NodeStore + GraphIndex + NameStore>(
    (store, known): (&S, &Hashes),
    hash: Hash,
    (level, depth): (usize, usize),
    seen: &mut HashSet<Hash>,
    out: &mut Vec<String>,
) -> Result<()> {
    out.push(format!(
        "{}{}",
        "  ".repeat(level),
        line(store, known, hash)?
    ));
    if level < depth && seen.insert(hash) {
        for input in store.inputs(hash)? {
            deps((store, known), input, (level + 1, depth), seen, out)?;
        }
    }
    Ok(())
}

/// The name that makes a binding the active one for its external node.
fn binding_name(target: &str, external: Hash) -> String {
    format!("bind/{target}/{external}")
}

/// A binding for the interpreter must name a real host function with
/// the signature of the external node.
fn check_binding(store: &(impl NodeStore + RecordStore), node: &Node) -> Result<()> {
    let (Kind::Binding { target, function }, [external]) = (&node.kind, &node.inputs[..]) else {
        return Ok(());
    };
    let Some(Kind::External(_)) = store.node(*external)?.map(|node| node.kind) else {
        return Ok(()); // `save` gives the error.
    };
    let Kind::Signature(want) = stored(store, stored(store, *external)?.inputs[0])?.kind else {
        return Ok(());
    };
    match host(function) {
        _ if target != TARGET => Ok(()),
        // The signature fits; now the examples of the node must pass.
        Some((signature, call)) if signature == want => {
            for example in records::examples(store, *external)? {
                let args = records::arguments(store, *external, &example.args)?;
                let got = call(&args).map(|value| value.to_string());
                if let (false, line) = records::line(&example, got.map_err(Into::into)) {
                    return Err(
                        format!("the binding to {function} breaks an example: {line}").into(),
                    );
                }
            }
            Ok(())
        }
        Some((signature, _)) => {
            Err(format!("the function {function} is {signature}, but the node is {want}").into())
        }
        None => {
            let known = FUNCTIONS.join(", ");
            Err(format!("the interpreter has no function \"{function}\"; it has: {known}").into())
        }
    }
}

/// The type of a whole program and the types of its parameters.
fn params(store: &impl NodeStore, hash: Hash) -> Result<(Type, Vec<Type>)> {
    let program = Checker::new(&|hash| store.node(hash)).check(hash)?;
    let params = match &program {
        Type::Fn(signature) => signature.params.clone(),
        _ => vec![],
    };
    Ok((program, params))
}

/// The function that the active binding of an external node names.
/// The folder of the data targets that users add or change. It is next
/// to the store, like the build folder.
fn targets(build: &Path) -> PathBuf {
    build.with_file_name("targets")
}

/// The parameter names kept with a name, without the field names.
fn param_names(name: &Name) -> Vec<&str> {
    let names = name.params.iter().filter(|param| !param.starts_with('('));
    names.map(String::as_str).collect()
}

fn bound<S: NodeStore + NameStore>(
    store: &S,
    target: &str,
    external: Hash,
) -> Result<Option<String>> {
    let Some(name) = store.name(&binding_name(target, external))? else {
        return Ok(None);
    };
    match store
        .node(name.hash)?
        .ok_or("a name points to a node that is not stored")?
        .kind
    {
        Kind::Binding { function, .. } => Ok(Some(function)),
        _ => Ok(None),
    }
}

/// Run a program. The active binding of an external node is found by
/// its name.
fn execute<S: NodeStore + NameStore>(store: &S, hash: Hash, args: Vec<Value>) -> Result<Value> {
    let get = |hash| store.node(hash);
    let bindings = |external| {
        let function = bound(store, TARGET, external)?;
        Ok(function
            .and_then(|function| host(&function))
            .map(|(_, call)| call))
    };
    let mut interpreter = Interpreter::new(&get).with_bindings(&bindings);
    Ok(interpreter.run_program(hash, args)?)
}

/// Run a program as code of a target. `build` is the folder for
/// compiled programs.
fn in_target<S: NodeStore + NameStore>(
    store: &S,
    build: &Path,
    name: &str,
    hash: Hash,
    args: &[String],
) -> Result<String> {
    let get = |hash| store.node(hash);
    if name == "rust" {
        let source = generate(&get, hash, &|node| bound(store, TARGET, node))?;
        return build::run(build, &format!("p{hash}"), &source, args);
    }
    let target = Target::load(&targets(build), name)?;
    let source = target.program(&get, hash, &|node| bound(store, name, node))?;
    build::script(build, &target, &format!("p{hash}"), &source, args)
}

/// The examples of a node, and of the earlier hashes of its name, run
/// on the node: a changed function must still give what the old one
/// gave. A result is kept by the hash of the node and the example, so
/// each line says if it ran now.
fn examples<S: NodeStore + GraphIndex + RecordStore>(
    store: &mut S,
    name: &str,
    function: Hash,
    (build, target): (&Path, Option<&str>),
) -> Result<Vec<(bool, String)>> {
    let mut lines = vec![];
    for example in name_examples(store, name, function)? {
        if let Some(line) = records::kept(store, target, function, &example)? {
            lines.push((false, line));
            continue;
        }
        let got =
            records::arguments(store, function, &example.args).and_then(|args| match target {
                Some(name) => in_target(store, build, name, function, &example.args),
                None => Ok(execute(store, function, args)?.to_string()),
            });
        let (_, line) = records::line(&example, got);
        records::keep(store, target, function, &example, &line)?;
        lines.push((true, line));
    }
    Ok(lines)
}

/// The examples of `function` and of every hash `name` had before.
fn name_examples<S: NameStore + RecordStore>(
    store: &S,
    name: &str,
    function: Hash,
) -> Result<Vec<Example>> {
    let mut hashes: Vec<_> = store
        .history(name)?
        .into_iter()
        .map(|(_, name)| name.hash)
        .collect();
    hashes.push(function);
    let mut seen = HashSet::new();
    let mut found = vec![];
    for hash in hashes.into_iter().filter(|hash| seen.insert(*hash)) {
        found.extend(records::examples(store, hash)?);
    }
    Ok(found)
}

/// One line about an example on the old code and on the graph. The old
/// code is a command that takes the arguments and prints the result.
fn import_line<S: NodeStore + NameStore>(
    store: &S,
    function: Hash,
    old: &[String],
    example: &Example,
) -> Result<(bool, String)> {
    let output = std::process::Command::new(&old[0])
        .args(&old[1..])
        .args(&example.args)
        .output()
        .map_err(|error| format!("cannot run {}: {error}", old[0]))?;
    let gave = String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string();
    let (args, gives) = (&example.args, &example.gives);
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        let line = format!(
            "fail {args:?} -> {gives}, old code gave an error: {}",
            error.trim_end()
        );
        return Ok((false, line));
    }
    if gave != *gives {
        return Ok((
            false,
            format!("fail {args:?} -> {gives}, old code gave {gave}"),
        ));
    }
    let got = records::arguments(store, function, args)
        .and_then(|args| Ok(execute(store, function, args)?.to_string()));
    let (pass, line) = records::line(example, got);
    Ok((pass, line.replacen(", got", ", the graph gave", 1)))
}

fn run<S: NodeStore + GraphIndex + RecordStore>(
    store: &mut S,
    command: Command,
    build: &Path,
) -> Result<String> {
    let mut known = Hashes(store.hashes()?);
    match command {
        Command::AddNode { json } => {
            let node = json::to_node(&serde_json::from_str(&json)?, |text| {
                resolve(store, &known, text)
            })?;
            check_binding(store, &node)?;
            let hash = save(store, &node)?;
            known.add(hash);
            Ok(known.short(hash))
        }
        Command::Bind {
            external,
            function,
            target,
        } => {
            let external = resolve(store, &known, &external)?;
            let text = format!("{} -> {target} {function}", known.short(external));
            let name = binding_name(&target, external);
            let node = Node::new(Kind::Binding { target, function }, [external]);
            check_binding(store, &node)?;
            let (hash, params) = (save(store, &node)?, vec![]);
            store.set(Name { name, hash, params })?;
            Ok(text)
        }
        Command::History { name } => {
            let history = store.history(&name)?;
            if history.is_empty() {
                return Err(format!("no name \"{name}\"").into());
            }
            let line = |(time, name): (i64, Name)| {
                let time = DateTime::new(time, 0).map_or(time.to_string(), |time| time.to_string());
                format!("{time} {}", known.short(name.hash))
            };
            Ok(history.into_iter().map(line).collect::<Vec<_>>().join("\n"))
        }
        Command::Example { node, args, gives } => {
            let function = resolve(store, &known, &node)?;
            let values = records::arguments(store, function, &args)?;
            let example = Example {
                function,
                args,
                gives,
            };
            records::save_example(store, &example)?;
            let got = execute(store, function, values).map(|value| value.to_string());
            Ok(records::line(&example, got).1)
        }
        Command::Examples { node, target } => {
            let function = resolve(store, &known, &node)?;
            let mut lines: Vec<_> = examples(store, &node, function, (build, target.as_deref()))?
                .into_iter()
                .map(|(_, line)| line)
                .collect();
            let failed = lines.iter().filter(|line| line.starts_with("fail")).count();
            lines.push(format!("{} pass, {failed} fail", lines.len() - failed));
            Ok(lines.join("\n"))
        }
        Command::ImportCheck { name, old } => {
            let function = resolve(store, &known, &name)?;
            let examples = name_examples(store, &name, function)?;
            if examples.is_empty() {
                return Err(format!("{name} has no examples: add some with devon example").into());
            }
            let mut lines = vec![];
            for example in &examples {
                lines.push(import_line(store, function, &old, example)?);
            }
            let failed = lines.iter().filter(|(pass, _)| !pass).count();
            let mut lines: Vec<_> = lines.into_iter().map(|(_, line)| line).collect();
            lines.push(format!("{} pass, {failed} fail", lines.len() - failed));
            let text = lines.join("\n");
            match failed {
                0 => Ok(text),
                _ => Err(text.into()),
            }
        }
        Command::Test { target } => {
            let (mut lines, mut failed, mut ran) = (vec![], 0, 0);
            for name in store.names()? {
                for (run, line) in
                    examples(store, &name.name, name.hash, (build, target.as_deref()))?
                {
                    ran += usize::from(run);
                    if line.starts_with("fail") {
                        failed += 1;
                    }
                    lines.push(format!("{}: {line}", name.name));
                }
            }
            let kept = lines.len() - ran;
            lines.push(format!(
                "{} pass, {failed} fail ({ran} run, {kept} kept)",
                lines.len() - failed
            ));
            let text = lines.join("\n");
            if failed > 0 {
                return Err(text.into());
            }
            Ok(text)
        }
        Command::Review { node, status, note } => {
            let hash = resolve(store, &known, &node)?;
            if let Some(status) = status {
                let status = status.to_possible_value().unwrap();
                records::set_review(store, hash, status.get_name(), &note)?;
            }
            // What a review looks at: the hash, did the signature change,
            // do the examples pass, and the status.
            let ty = |hash| params(store, hash).map(|(program, _)| program.to_string());
            let mut lines = vec![format!("node {} {}", known.short(hash), ty(hash)?)];
            let before = store
                .history(&node)?
                .into_iter()
                .rev()
                .map(|(_, name)| name.hash);
            if let Some(before) = before.into_iter().find(|old| *old != hash) {
                let (old, new) = (ty(before)?, ty(hash)?);
                let change = if old == new {
                    "same signature".into()
                } else {
                    format!("signature was {old}")
                };
                lines.push(format!("before {} {change}", known.short(before)));
            }
            let links = run(
                store,
                Command::Links {
                    node: Some(node.clone()),
                },
                build,
            )?;
            let examples = run(store, Command::Examples { node, target: None }, build)?;
            lines.push(format!(
                "examples: {}",
                examples.lines().last().unwrap_or_default()
            ));
            if !links.is_empty() {
                let stale = links.matches(", stale: ").count();
                lines.push(format!("links: {}, {stale} stale", links.lines().count()));
            }
            let (status, note) = records::review(store, hash)?;
            lines.push(format!("status: {status} {note}").trim_end().into());
            Ok(lines.join("\n"))
        }
        Command::Link {
            node,
            relation,
            target,
        } => {
            let at = resolve(store, &known, &node)?;
            // A name follows the code through changes; a hash never changes.
            let subject = match store.name(&node)? {
                Some(_) => node,
                None => at.to_string(),
            };
            let relation = relation.to_possible_value().unwrap();
            let relation = relation.get_name().to_uppercase().replace('-', "_");
            let link = Link {
                subject,
                relation,
                target,
                at,
            };
            records::save_link(store, &link)?;
            link_line(store, &known, &link)
        }
        Command::Links { node } => {
            let subject = match &node {
                Some(node) if store.name(node)?.is_some() => Some(node.clone()),
                Some(node) => Some(resolve(store, &known, node)?.to_string()),
                None => None,
            };
            let mut lines = vec![];
            for link in records::links(store)? {
                if subject
                    .as_ref()
                    .is_none_or(|subject| *subject == link.subject)
                {
                    lines.push(link_line(store, &known, &link)?);
                }
            }
            Ok(lines.join("\n"))
        }
        Command::Context { node, budget } => {
            let hash = resolve(store, &known, &node)?;
            let (program, _) = params(store, hash)?;
            let (status, note) = records::review(store, hash)?;
            let mut text = |command| run(store, command, build);
            // The most useful parts first: what is cut is at the end.
            let parts = [
                (
                    "",
                    format!("{node}: {program}\nhash {hash}\nreview {status} {note}"),
                ),
                (
                    "links",
                    text(Command::Links {
                        node: Some(node.clone()),
                    })?,
                ),
                (
                    "examples",
                    text(Command::Examples {
                        node: node.clone(),
                        target: None,
                    })?,
                ),
                (
                    "used by",
                    text(Command::Dependents {
                        node: node.clone(),
                        names: false,
                    })?,
                ),
                ("body", text(Command::Deps { node, depth: 9 })?),
            ];
            let mut lines = vec![];
            for (title, part) in parts.iter().filter(|(_, part)| !part.is_empty()) {
                lines.extend((!title.is_empty()).then(|| format!("## {title}")));
                lines.extend(part.lines().map(|line| line.trim_end().to_owned()));
            }
            let cost = |line: &String| line.len().div_ceil(4) + 1;
            let (mut out, mut used) = (lines.clone(), lines.iter().map(cost).sum::<usize>());
            // Cut from the end until the rest and a note fit.
            let note = |cut| format!("... {cut} lines cut to fit {budget} tokens");
            if used > budget {
                while let Some(line) = out.pop() {
                    used -= cost(&line);
                    let cut = note(lines.len() - out.len());
                    if used + cost(&cut) <= budget {
                        out.push(cut);
                        break;
                    }
                }
            }
            if out.is_empty() {
                return Err(format!("{budget} tokens are too few for this node").into());
            }
            Ok(out.join("\n"))
        }
        Command::Check { node } => {
            let hash = resolve(store, &known, &node)?;
            Ok(Checker::new(&|hash| store.node(hash))
                .check(hash)?
                .to_string())
        }
        Command::Run { node, args, target } => {
            // Arguments may start with "-", so clap takes a late flag as one.
            if args
                .iter()
                .any(|arg| arg.split('=').next() == Some("--target"))
            {
                return Err("put --target before the name".into());
            }
            let hash = resolve(store, &known, &node)?;
            // The signature says how to read each argument.
            let (program, params) = params(store, hash)?;
            if params.len() != args.len() {
                return Err(
                    format!("the arguments do not match the program type {program}").into(),
                );
            }
            let values = params.iter().zip(&args);
            let values = values.map(|(ty, text)| Value::parse(ty, text));
            let values = values.collect::<std::result::Result<_, _>>()?;
            if let Some(name) = target {
                return in_target(store, build, &name, hash, &args);
            }
            Ok(execute(store, hash, values)?.to_string())
        }
        Command::Route {
            method,
            path,
            handler,
            query,
            body,
        } => {
            let handler = resolve(store, &known, &handler)?;
            let text = format!("{method} {path} -> {}", known.short(handler));
            let name = format!("{}{method} {path}", web::PREFIX);
            let route = Route {
                method,
                path,
                query,
                body,
            };
            let hash = save(store, &Node::new(Kind::Route(Box::new(route)), [handler]))?;
            let params = vec![];
            store.set(Name { name, hash, params })?;
            Ok(text)
        }
        Command::Export { file, target } => {
            let routes = web::routes(store)?;
            let external = |node| bound(store, &target, node);
            let app = Target::load(&targets(build), &target)?;
            std::fs::write(
                &file,
                app.app(&|hash| store.node(hash), &routes, &external)?,
            )?;
            Ok(format!("{} routes -> {}", routes.len(), file.display()))
        }
        Command::Targets => {
            let folder = targets(build);
            let names = target::names(&folder).join(", ");
            Ok(format!("rust, {names}\nfolder: {}", folder.display()))
        }
        Command::NewTarget { name, from } => {
            let folder = targets(build).join(&name);
            if folder.exists() {
                return Err(format!("{} is there already", folder.display()).into());
            }
            target::copy(&targets(build), &from, &folder)?;
            Ok(format!("{from} -> {}", folder.display()))
        }
        Command::Kit { target: name } => {
            let target = match &*name {
                "rust" => None,
                _ => Some(Target::load(&targets(build), &name)?),
            };
            let count = kit::check(target.as_ref(), build)?;
            Ok(format!(
                "{name}: {count} cases, all the same as the interpreter"
            ))
        }
        Command::Serve { port } => web::serve(store, port).map(|()| String::new()),
        Command::Deps { node, depth } => {
            let mut lines = vec![];
            let hash = resolve(store, &known, &node)?;
            deps(
                (store, &known),
                hash,
                (0, depth),
                &mut HashSet::new(),
                &mut lines,
            )?;
            Ok(lines.join("\n"))
        }
        Command::Dependents { node, names } => {
            let hash = resolve(store, &known, &node)?;
            let users = store.dependents(hash)?;
            if !names {
                let lines = users.iter().map(|user| line(store, &known, *user));
                return Ok(lines.collect::<Result<Vec<_>>>()?.join("\n"));
            }
            // Go up until a name; do not go above it.
            let named: HashSet<_> = store.names()?.into_iter().map(|name| name.hash).collect();
            let (mut found, mut seen, mut next) = (BTreeSet::new(), HashSet::new(), users);
            while let Some(user) = next.pop() {
                if !seen.insert(user) {
                    continue;
                }
                match named.contains(&user) {
                    true => _ = found.insert(user),
                    false => next.extend(store.dependents(user)?),
                }
            }
            let mut lines = vec![];
            for hash in &found {
                lines.push(line(store, &known, *hash)?);
            }
            lines.push(format!("{} found", found.len()));
            Ok(lines.join("\n"))
        }
        Command::Reindex => Ok(format!("{} nodes", reindex(store)?)),
        // A preview: nothing is stored.
        Command::Replace { old, new } => {
            let (old, new) = (resolve(store, &known, &old)?, resolve(store, &known, &new)?);
            let changed = above(store, old, new)?;
            let names = store.names()?;
            let named = names.iter().filter(|name| changed.contains(&name.hash));
            let (count, named) = (named.clone().count(), named.map(|name| name.hash));
            let mut lines = vec![format!(
                "{} nodes and {count} names would change",
                changed.len()
            )];
            for hash in named.collect::<BTreeSet<_>>() {
                lines.push(line(store, &known, hash)?);
            }
            Ok(lines.join("\n"))
        }
        // New nodes are saved first; names move only if every example
        // passes. Nodes without a name harm nothing.
        Command::Update { name, node } => {
            let old = store
                .name(&name)?
                .ok_or(format!("no name \"{name}\""))?
                .hash;
            let new = resolve(store, &known, &node)?;
            let changed = above(store, old, new)?;
            let mut moved = HashMap::from([(old, new)]);
            let mut names = vec![];
            for name in store.names()? {
                if changed.contains(&name.hash) {
                    let hash = rewrite(store, name.hash, &changed, &mut moved)?;
                    names.push(Name { hash, ..name });
                }
            }
            names.sort_by(|a, b| a.name.cmp(&b.name));
            let mut failed = vec![];
            for name in &names {
                for (_, line) in examples(store, &name.name, name.hash, (build, None))? {
                    if line.starts_with("fail") {
                        failed.push(format!("{}: {line}", name.name));
                    }
                }
            }
            if !failed.is_empty() {
                failed.push("no name moved".into());
                return Err(failed.join("\n").into());
            }
            let mut known = Hashes(store.hashes()?);
            let mut lines = vec![];
            for name in names {
                known.add(name.hash);
                lines.push(format!("{} -> {}", name.name, known.short(name.hash)));
                store.set(name)?;
            }
            lines.push(format!("{} names moved", lines.len()));
            Ok(lines.join("\n"))
        }
        // The signature node is made, not looked for: a function of this
        // type points to its hash.
        Command::Find { ty } => {
            let read = syntax::read_type_named(store, &ty)?;
            let read = read.ok_or(format!("{ty:?} is not a type"))?;
            let Type::Fn(signature) = read else {
                return Err(format!("{ty} is not a function type").into());
            };
            let signature = Node::new(Kind::Signature(*signature), []).hash();
            let mut found = BTreeSet::new();
            for name in store.names()? {
                let node = store.node(name.hash)?;
                if node.is_some_and(|node| node.inputs.first() == Some(&signature)) {
                    found.insert(name.hash);
                }
            }
            let mut lines = vec![];
            for hash in &found {
                lines.push(line(store, &known, *hash)?);
            }
            lines.push(format!("{} found", found.len()));
            Ok(lines.join("\n"))
        }
        // A leaf (a parameter, a constant, a signature) is cheap to repeat.
        Command::Clones => {
            let names: HashSet<Hash> = store.names()?.iter().map(|name| name.hash).collect();
            let mut found = vec![];
            for hash in store.hashes()? {
                let leaf = stored(store, hash)?.inputs.is_empty();
                let readers = store.dependents(hash)?.len();
                if !leaf && readers > 1 && !names.contains(&hash) {
                    found.push((std::cmp::Reverse(readers), hash));
                }
            }
            found.sort();
            let mut lines = vec![];
            for (readers, hash) in &found {
                lines.push(format!(
                    "{}, read by {}",
                    line(store, &known, *hash)?,
                    readers.0
                ));
            }
            lines.push(format!("{} found", found.len()));
            Ok(lines.join("\n"))
        }
        Command::Patterns => {
            let mut found = vec![];
            for hash in store.hashes()? {
                for pattern in patterns(store, hash)? {
                    found.push((pattern, hash));
                }
            }
            found.sort();
            let mut lines = vec![];
            for (pattern, hash) in &found {
                lines.push(format!("{pattern}: {}", line(store, &known, *hash)?));
            }
            lines.push(format!("{} found", found.len()));
            Ok(lines.join("\n"))
        }
        Command::Match { pattern } => {
            let function = stored(store, resolve(store, &known, &pattern)?)?;
            if function.kind != Kind::Fn {
                return Err(format!("{pattern} is not a function").into());
            }
            let get = |hash| store.node(hash);
            let mut checker = Checker::new(&get);
            let mut lines = vec![];
            for hash in store.hashes()? {
                let pair = (function.inputs[1], hash);
                if fits(store, &mut checker, pair, 0, &mut HashMap::new())? {
                    lines.push(line(store, &known, hash)?);
                }
            }
            lines.sort();
            lines.push(format!("{} found", lines.len()));
            Ok(lines.join("\n"))
        }
        Command::Draw {
            node,
            new,
            depth,
            systems,
            system,
        } => {
            let xml = match (node, systems, system) {
                (Some(node), false, None) => {
                    let node = resolve(store, &known, &node)?;
                    match new {
                        Some(new) => {
                            let new = resolve(store, &known, &new)?;
                            draw::draw(store, &known, new, depth, Some(node))?
                        }
                        None => draw::draw(store, &known, node, depth, None)?,
                    }
                }
                (None, true, None) => draw::systems(store)?,
                (None, false, Some(name)) => draw::system(store, resolve(store, &known, &name)?)?,
                _ => return Err("give one of: a name, --systems, --system <name>".into()),
            };
            Ok(xml.trim_end().to_owned())
        }
        Command::Optimize { name } => {
            let old = store.name(&name)?.ok_or(format!("no name \"{name}\""))?;
            let new = optimize::kept(store, old.hash)?;
            if new == old.hash {
                return Ok(format!("{name} is optimized"));
            }
            let node = new.to_string();
            run(store, Command::Update { name, node }, build)
        }
        Command::Diff { old, new } => {
            let pair = (resolve(store, &known, &old)?, resolve(store, &known, &new)?);
            let mut found = vec![];
            diff(store, pair, &mut vec![], &mut found)?;
            let mut lines = vec![];
            for (at, old, new) in &found {
                lines.push(format!("at {at}"));
                lines.push(format!("- {}", line(store, &known, *old)?));
                lines.push(format!("+ {}", line(store, &known, *new)?));
            }
            lines.push(format!("{} changes", found.len()));
            Ok(lines.join("\n"))
        }
        Command::Name { name, node, params } => {
            let hash = resolve(store, &known, &node)?;
            let count = param_count(store, &stored(store, hash)?)?;
            if !params.is_empty() && count != Some(params.len()) {
                let have = count.map_or("is not a function".into(), |n| format!("has {n}"));
                let given = params.len();
                return Err(format!("{given} parameter names given, but the node {have}").into());
            }
            let text = format!("{name} -> {}", known.short(hash));
            store.set(Name { name, hash, params })?;
            Ok(text)
        }
        Command::Add { file } => {
            let added = syntax::add(store, &std::fs::read_to_string(&file)?)?;
            let lines = added.iter().map(|(name, hash)| {
                known.add(*hash);
                format!("{name} -> {}", known.short(*hash))
            });
            Ok(lines.collect::<Vec<_>>().join("\n"))
        }
        Command::Print { all: true, .. } => syntax::print_all(store),
        Command::Print { name, .. } => syntax::print(store, &name.ok_or("give a name or --all")?),
        Command::Show { node } => {
            let hash = resolve(store, &known, &node)?;
            let mut json = json::from_node(&stored(store, hash)?, |hash| known.short(hash));
            // Names are labels next to the node, not a part of it.
            let names = store.names()?.into_iter().filter(|name| name.hash == hash);
            let names: Vec<_> = names
                .map(|name| json!({ "name": name.name, "params": param_names(&name) }))
                .collect();
            if !names.is_empty() {
                json["names"] = names.into();
            }
            Ok(json.to_string())
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let build = cli.store.with_file_name("build");
    match Drevo::open(&cli.store).and_then(|mut store| run(&mut store, cli.command, &build)) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devon_store::Memory;

    /// Run `devon` with these words on a store.
    fn devon(store: &mut Memory, args: &[&str]) -> Result<String> {
        let cli = Cli::try_parse_from([&["devon"], args].concat())?;
        run(
            store,
            cli.command,
            Path::new("no compiled programs in unit tests"),
        )
    }

    fn error(store: &mut Memory, args: &[&str]) -> String {
        devon(store, args).unwrap_err().to_string()
    }

    #[test]
    fn a_flag_after_the_arguments_is_a_clear_error() {
        let mut store = Memory::default();
        syntax::add(&mut store, "fn double(n: Int) -> Int = n * 2").unwrap();
        for flag in [&["--target", "python"][..], &["--target=python"]] {
            let args = [&["run", "double", "2"][..], flag].concat();
            assert_eq!(error(&mut store, &args), "put --target before the name");
        }
        assert_eq!(devon(&mut store, &["run", "double", "-3"]).unwrap(), "-6");
    }

    #[test]
    fn import_check_runs_examples_on_old_code_and_on_the_graph() {
        let mut store = Memory::default();
        syntax::add(&mut store, "fn double(n: Int) -> Int = n * 2").unwrap();
        let check = |store: &mut Memory, rule: &str| {
            let old = format!("echo $(( $0 {rule} ))");
            devon(store, &["import-check", "double", "--", "sh", "-c", &old])
        };
        assert!(error(&mut store, &["import-check", "double", "--", "sh"]).contains("no examples"));
        devon(&mut store, &["example", "--gives", "4", "double", "2"]).unwrap();
        devon(&mut store, &["example", "--gives", "-6", "double", "-3"]).unwrap();
        assert_eq!(
            check(&mut store, "* 2").unwrap(),
            "pass [\"-3\"] -> -6\npass [\"2\"] -> 4\n2 pass, 0 fail"
        );
        let wrong = check(&mut store, "* 3").unwrap_err().to_string();
        assert!(
            wrong.contains("fail [\"2\"] -> 4, old code gave 6"),
            "{wrong}"
        );
        assert!(wrong.ends_with("0 pass, 2 fail"), "{wrong}");
        let broken = check(&mut store, "* * 2").unwrap_err().to_string();
        assert!(broken.contains("old code gave an error"), "{broken}");
    }

    #[test]
    fn add_node_saves_a_node_and_prints_its_hash() {
        let mut store = Memory::default();
        let five = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 5}"#]).unwrap();
        assert_eq!(five, Node::new(Kind::Int(5), []).hash().to_string()[..8]);
        // The same node again gives the same hash and is stored once.
        let again = devon(&mut store, &["add-node", r#"{"value": 5, "kind": "Int"}"#]).unwrap();
        assert_eq!(again, five);
        assert_eq!(store.hashes().unwrap().len(), 1);

        let sum = format!(r#"{{"kind": "Add", "inputs": ["{five}", "{five}"]}}"#);
        let sum = devon(&mut store, &["add-node", &sum]).unwrap();
        let shown = devon(&mut store, &["show", &sum]).unwrap();
        let want = format!(r#"{{"hash":"{sum}","inputs":["{five}","{five}"],"kind":"Add"}}"#);
        assert_eq!(shown, want);
    }

    #[test]
    fn every_kind_goes_to_json_and_back() {
        let mut store = Memory::default();
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let int = r#""Int""#;
        let step = format!(r#"{{"params": [{int}, {int}], "result": {int}}}"#);
        let value = add(&format!(
            r#"{{"kind": "Param", "depth": 0, "index": 0, "type": {int}}}"#
        ));
        let n = add(&format!(
            r#"{{"kind": "Param", "depth": 1, "index": 0, "type": {int}}}"#
        ));
        let body = add(&format!(
            r#"{{"kind": "Param", "depth": 0, "index": 1, "type": {step}}}"#
        ));
        let one = add(r#"{"kind": "Int", "value": -1}"#);
        let less = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{value}", "{one}"]}}"#
        ));
        let call = add(&format!(
            r#"{{"kind": "Call", "inputs": ["{body}", "{value}", "{one}"]}}"#
        ));
        let sub = add(&format!(
            r#"{{"kind": "Sub", "inputs": ["{value}", "{one}"]}}"#
        ));
        let div = add(&format!(
            r#"{{"kind": "Div", "places": 0, "mode": "down", "inputs": ["{sub}", "{one}"]}}"#
        ));
        let mul = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{div}", "{one}"]}}"#
        ));
        let not = add(&format!(r#"{{"kind": "Not", "inputs": ["{less}"]}}"#));
        let and = add(&format!(
            r#"{{"kind": "And", "inputs": ["{less}", "{not}"]}}"#
        ));
        let or = add(&format!(
            r#"{{"kind": "Or", "inputs": ["{and}", "{less}"]}}"#
        ));
        let pick = add(&format!(
            r#"{{"kind": "If", "inputs": ["{or}", "{call}", "{mul}"]}}"#
        ));
        let looped = add(&format!(
            r#"{{"kind": "Loop", "inputs": ["{n}", "{pick}", "{body}"]}}"#
        ));
        let signature = add(&format!(
            r#"{{"kind": "Signature", "params": [{int}, {step}], "result": {int}}}"#
        ));
        let function = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{looped}"]}}"#
        ));

        let moment = add(r#"{"kind": "DateTime", "value": "2026-12-20T10:00:00Z"}"#);
        let day = add(&format!(r#"{{"kind": "DateOf", "inputs": ["{moment}"]}}"#));
        let later = add(&format!(
            r#"{{"kind": "AddMonths", "inputs": ["{day}", "{one}"]}}"#
        ));
        let word = add(r#"{"kind": "Text", "value": "мир"}"#);
        let length = add(&format!(r#"{{"kind": "Length", "inputs": ["{word}"]}}"#));
        let slice = add(&format!(
            r#"{{"kind": "Slice", "inputs": ["{word}", "{one}", "{length}"]}}"#
        ));
        let contains = add(&format!(
            r#"{{"kind": "Contains", "inputs": ["{word}", "{slice}"]}}"#
        ));
        let shown = add(&format!(r#"{{"kind": "Show", "inputs": ["{day}"]}}"#));
        let parse = add(&format!(
            r#"{{"kind": "Parse", "type": "Date", "inputs": ["{shown}"]}}"#
        ));
        let empty = add(r#"{"kind": "List", "type": "Int"}"#);
        let list = add(&format!(
            r#"{{"kind": "List", "type": {{"list": "Int"}}, "inputs": ["{empty}"]}}"#
        ));
        let size = add(&format!(r#"{{"kind": "Size", "inputs": ["{list}"]}}"#));
        let first = add(&format!(
            r#"{{"kind": "Get", "inputs": ["{list}", "{one}"]}}"#
        ));
        let longer = add(&format!(
            r#"{{"kind": "Append", "inputs": ["{list}", "{empty}"]}}"#
        ));
        let lists = add(
            r#"{"kind": "Signature", "params": [{"list": "Int"}, {"list": "Int"}], "result": {"list": "Int"}}"#,
        );
        let kept = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": {"list": "Int"}}"#);
        let keep = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{lists}", "{kept}"]}}"#
        ));
        let fold = add(&format!(
            r#"{{"kind": "Fold", "inputs": ["{longer}", "{empty}", "{keep}"]}}"#
        ));
        let split = add(&format!(
            r#"{{"kind": "Split", "inputs": ["{word}", "{slice}"]}}"#
        ));
        let join = add(&format!(
            r#"{{"kind": "Join", "inputs": ["{split}", "{word}"]}}"#
        ));
        let tuple = add(&format!(
            r#"{{"kind": "Tuple", "inputs": ["{word}", "{list}"]}}"#
        ));
        let field = add(&format!(
            r#"{{"kind": "Field", "index": 1, "inputs": ["{tuple}"]}}"#
        ));
        let pairs =
            add(r#"{"kind": "List", "type": {"tuple": ["Text", {"list": {"list": "Int"}}]}}"#);
        let to_decimal = add(&format!(r#"{{"kind": "ToDecimal", "inputs": ["{one}"]}}"#));
        let to_int = add(&format!(
            r#"{{"kind": "ToInt", "inputs": ["{to_decimal}"]}}"#
        ));
        let parts = ["Year", "Month", "Day", "Weekday"]
            .map(|kind| add(&format!(r#"{{"kind": "{kind}", "inputs": ["{later}"]}}"#)));

        for hash in [
            value, n, body, one, less, call, mul, pick, looped, signature, function, day, later,
            length, slice, contains, shown, parse, list, size, first, longer, fold, split, join,
            tuple, field, pairs, to_decimal, to_int,
        ]
        .into_iter()
        .chain(parts)
        {
            let shown = devon(&mut store, &["show", &hash]).unwrap();
            assert_eq!(
                devon(&mut store, &["add-node", &shown]).unwrap(),
                hash,
                "{shown}"
            );
        }
    }

    #[test]
    fn a_bad_node_is_rejected_with_a_clear_error() {
        let mut store = Memory::default();
        let five = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 5}"#]).unwrap();
        let cases = [
            (r#"{"kind": "Pow"}"#, r#"unknown kind "Pow""#),
            (r#"{"value": 5}"#, r#"a node needs a "kind""#),
            (
                r#"{"kind": "Int", "value": 1.5}"#,
                r#"Int needs a whole number "value""#,
            ),
            (
                r#"{"kind": "Add", "inputs": ["max", "max"]}"#,
                r#""max" is not a name or the start of a stored hash"#,
            ),
            (
                r#"{"kind": "Add", "inputs": "max"}"#,
                r#""inputs" is a list"#,
            ),
            (
                r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Word"}"#,
                r#""Word" is not a type"#,
            ),
            (
                r#"{"kind": "Param", "depth": -1, "index": 0, "type": "Int"}"#,
                r#"Param needs a small whole number "depth""#,
            ),
            (
                r#"{"kind": "Signature", "result": "Int"}"#,
                r#"a signature needs a "params" list"#,
            ),
            ("{", "EOF"),
        ];
        for (json, want) in cases {
            let text = error(&mut store, &["add-node", json]);
            assert!(text.contains(want), "{json}: {text}");
        }
        let text = error(
            &mut store,
            &[
                "add-node",
                &format!(r#"{{"kind": "Add", "inputs": ["{five}"]}}"#),
            ],
        );
        assert!(text.ends_with("needs 2 inputs, but has 1"), "{text}");
        assert_eq!(store.hashes().unwrap().len(), 1, "nothing bad is stored");
    }

    /// Save `max(a, b)` and give the hashes of the function and of `Int(5)`.
    fn max(store: &mut Memory) -> (String, String) {
        let mut add = |json: &str| devon(store, &["add-node", json]).unwrap();
        let a = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#);
        let b = add(r#"{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}"#);
        let less = add(&format!(r#"{{"kind": "Less", "inputs": ["{a}", "{b}"]}}"#));
        let pick = add(&format!(
            r#"{{"kind": "If", "inputs": ["{less}", "{b}", "{a}"]}}"#
        ));
        let signature = add(r#"{"kind": "Signature", "params": ["Int", "Int"], "result": "Int"}"#);
        let function = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{pick}"]}}"#
        ));
        (function, add(r#"{"kind": "Int", "value": 5}"#))
    }

    #[test]
    fn a_type_parameter_is_one_capital_letter_in_json() {
        let mut store = Memory::default();
        let json = r#"{"kind": "Signature", "params": ["A", {"list": "B"}], "result": "A"}"#;
        let hash = devon(&mut store, &["add-node", json]).unwrap();
        let shown = devon(&mut store, &["show", &hash]).unwrap();
        assert!(
            shown.contains(r#""params":["A",{"list":"B"}],"result":"A""#),
            "{shown}"
        );
        let json = r#"{"kind": "Signature", "params": ["AB"], "result": "Int"}"#;
        assert_eq!(
            error(&mut store, &["add-node", json]),
            "\"AB\" is not a type"
        );
    }

    #[test]
    fn find_lists_the_named_functions_of_a_type() {
        let mut store = Memory::default();
        let (max, five) = max(&mut store);
        devon(&mut store, &["name", "max", &max]).unwrap();
        devon(&mut store, &["name", "biggest", &max]).unwrap();
        devon(&mut store, &["name", "five", &five]).unwrap();
        let text = devon(&mut store, &["find", "Fn(Int, Int) -> Int"]).unwrap();
        assert_eq!(text, format!("{max} Fn = biggest = max\n1 found"));
        let text = devon(&mut store, &["find", "Fn(Int) -> Int"]).unwrap();
        assert_eq!(text, "0 found");
        let text = error(&mut store, &["find", "Int"]);
        assert_eq!(text, "Int is not a function type");
        let text = error(&mut store, &["find", "Fn(Int -> Int"]);
        assert_eq!(text, "\"Fn(Int -> Int\" is not a type");
        // Type names and field names work as in the text syntax.
        let typed =
            "type Order = (price: Decimal, count: Int)\nfn cost(o: Order) -> Decimal = o.price";
        let added = syntax::add(&mut store, typed).unwrap();
        let cost = Hashes(store.hashes().unwrap()).short(added[0].1);
        for ty in [
            "Fn(Order) -> Decimal",
            "Fn((p: Decimal, n: Int)) -> Decimal",
        ] {
            let text = devon(&mut store, &["find", ty]).unwrap();
            assert_eq!(text, format!("{cost} Fn = cost(o)\n1 found"), "{ty}");
        }
    }

    #[test]
    fn clones_lists_unnamed_nodes_that_many_nodes_read() {
        let mut store = Memory::default();
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let a = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#);
        let b = add(r#"{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}"#);
        let sum = add(&format!(r#"{{"kind": "Add", "inputs": ["{a}", "{b}"]}}"#));
        // One node that reads it twice counts once.
        let square = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{sum}", "{sum}"]}}"#
        ));
        let less = add(&format!(r#"{{"kind": "Sub", "inputs": ["{sum}", "{a}"]}}"#));
        add(&format!(
            r#"{{"kind": "Sub", "inputs": ["{square}", "{less}"]}}"#
        ));
        add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{square}", "{less}"]}}"#
        ));
        add(&format!(r#"{{"kind": "Add", "inputs": ["{sum}", "{b}"]}}"#));
        // Most read first. Leaves (`a` is read by 2) are not listed.
        let text = devon(&mut store, &["clones"]).unwrap();
        let mut two = [format!("{less} Sub"), format!("{square} Mul")];
        two.sort();
        let [first, second] = two;
        assert_eq!(
            text,
            format!("{sum} Add, read by 3\n{first}, read by 2\n{second}, read by 2\n3 found")
        );
        // A named node is not a clone.
        devon(&mut store, &["name", "sum", &sum]).unwrap();
        let text = devon(&mut store, &["clones"]).unwrap();
        assert!(
            text.ends_with("\n2 found") && !text.contains("Add"),
            "{text}"
        );
    }

    #[test]
    fn patterns_finds_known_shapes() {
        let mut store = Memory::default();
        let source = "fn apply(f: Fn(Int) -> Int, x: Int) -> Int = f(x)\n\
            fn inc(n: Int) -> Int = n + 1\n\
            fn three(n: Int) -> Int = inc(inc(inc(n)))\n\
            fn total(items: List<Int>) -> Int = Fold(items, 0, fn(sum: Int, item: Int) -> Int = sum + item)\n\
            fn flip(n: Int) -> Enum<Int, Int> = Loop(n, Case[0, Enum<Int, Int>](0), \
              fn(s: Enum<Int, Int>, i: Int) -> Enum<Int, Int> = Switch(s, \
                fn(a: Int) -> Enum<Int, Int> = Case[1, Enum<Int, Int>](a + i), \
                fn(b: Int) -> Enum<Int, Int> = Case[0, Enum<Int, Int>](b)))\n\
            fn logged(f: Fn(Int) -> Int) -> Fn(Int) -> Int = fn(x: Int) -> Int = f(x) + 1\n\
            fn steps(f: Fn(Int) -> Int, x: Int) -> Int = f(x + 1) * 2\n\
            fn tools(n: Int) -> (Fn(Int) -> Int, Int) = Tuple(inc, n)";
        syntax::add(&mut store, source).unwrap();
        let text = devon(&mut store, &["patterns"]).unwrap();
        let found: Vec<_> = text
            .lines()
            .map(|line| {
                let (pattern, node) = line.split_once(": ").unwrap_or((line, ""));
                (pattern, node.split_whitespace().nth(1).unwrap_or(""))
            })
            .collect();
        // Only the top of a chain of calls is a pipeline.
        assert_eq!(
            found,
            [
                ("command", "Tuple"),
                ("decorator", "Fn"),
                ("fold", "Fold"),
                ("match", "Switch"),
                ("pipeline", "Call"),
                ("state machine", "Loop"),
                ("strategy", "Call"),
                ("strategy", "Call"),
                ("strategy", "Call"),
                ("template method", "Fn"),
                ("10 found", "")
            ],
            "{text}"
        );
    }

    #[test]
    fn match_finds_nodes_of_the_shape_of_a_function() {
        let mut store = Memory::default();
        let source = "fn shape(a: Int, b: Int) -> Int = a * 10 + b\n\
            fn score(severity: Int, votes: Int) -> Int = severity * 10 + votes\n\
            fn late(days: Int) -> Int = (days + 1) * 10 + 3\n\
            fn other(x: Int) -> Int = x * 20 + x\n\
            fn double(a: Int) -> Int = a + a\n\
            fn pair(x: Int, y: Int) -> Int = x + y\n\
            fn money(d: Decimal) -> Decimal = d + d";
        syntax::add(&mut store, source).unwrap();
        // The parameters are holes. `shape` and `score` have one body.
        let text = devon(&mut store, &["match", "shape"]).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(
            lines[..2].iter().all(|line| line.ends_with(" Add")),
            "{text}"
        );
        assert_eq!(lines[2], "2 found");
        // A hole used twice is one node; a hole has a type.
        let text = devon(&mut store, &["match", "double"]).unwrap();
        assert!(text.ends_with(" Add\n1 found"), "{text}");
        let ten = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 10}"#]).unwrap();
        let text = error(&mut store, &["match", &ten]);
        assert!(text.contains("is not a function"), "{text}");
    }

    #[test]
    fn optimize_moves_the_name_and_keeps_the_result() {
        let mut store = Memory::default();
        let source = "fn f(x: Int) -> Int = x + 2 * 3\nfn g(x: Int) -> Int = f(x) + 1";
        syntax::add(&mut store, source).unwrap();
        let old = store.name("f").unwrap().unwrap().hash;
        devon(&mut store, &["example", "--gives", "7", "f", "1"]).unwrap();
        let text = devon(&mut store, &["optimize", "f"]).unwrap();
        // `g` reads `f`, so it moves too.
        assert!(
            text.contains("f -> ") && text.ends_with("2 names moved"),
            "{text}"
        );
        let new = store.name("f").unwrap().unwrap().hash;
        assert_eq!(
            syntax::print(&store, "f").unwrap().trim_end(),
            "fn f(x: Int) -> Int = x + 6"
        );
        let kept = store.versions("optimized", &old.to_string()).unwrap();
        assert_eq!(kept[0].fields, [new.to_string()]);
        assert_eq!(
            devon(&mut store, &["optimize", "f"]).unwrap(),
            "f is optimized"
        );
    }

    #[test]
    fn a_name_points_to_a_node_and_can_move() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        let said = devon(&mut store, &["name", "max", &function, "--params", "a,b"]).unwrap();
        assert_eq!(said, format!("max -> {function}"));
        let shown = devon(&mut store, &["show", "max"]).unwrap();
        assert!(
            shown.contains(r#""names":[{"name":"max","params":["a","b"]}]"#),
            "{shown}"
        );
        assert!(
            shown.contains(&format!(r#""hash":"{function}""#)),
            "{shown}"
        );

        // A name works where a hash works.
        devon(&mut store, &["name", "five", &five]).unwrap();
        let call = r#"{"kind": "Call", "inputs": ["max", "five", "five"]}"#;
        let call = devon(&mut store, &["add-node", call]).unwrap();
        let shown = devon(&mut store, &["show", &call]).unwrap();
        assert!(
            shown.contains(&format!(r#""inputs":["{function}","{five}","{five}"]"#)),
            "{shown}"
        );

        devon(&mut store, &["name", "max", "five"]).unwrap();
        assert!(
            store
                .name("max")
                .unwrap()
                .unwrap()
                .hash
                .to_string()
                .starts_with(&five)
        );
    }

    #[test]
    fn names_change_no_hash() {
        let mut store = Memory::default();
        let (function, _) = max(&mut store);
        let before = store.hashes().unwrap();
        devon(&mut store, &["name", "max", &function, "--params", "a,b"]).unwrap();
        devon(
            &mut store,
            &["name", "biggest", &function, "--params", "left,right"],
        )
        .unwrap();
        devon(&mut store, &["name", "max", &function, "--params", "x,y"]).unwrap();
        assert_eq!(store.hashes().unwrap(), before);
        // The shown node, with its names, still has the same hash.
        let shown = devon(&mut store, &["show", "biggest"]).unwrap();
        assert_eq!(devon(&mut store, &["add-node", &shown]).unwrap(), function);
    }

    #[test]
    fn a_wrong_name_command_is_rejected() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        let gone = "ab".repeat(32);
        let cases = [
            (
                vec!["name", "max", &function, "--params", "a"],
                "1 parameter names given, but the node has 2".to_string(),
            ),
            (
                vec!["name", "five", &five, "--params", "a"],
                "1 parameter names given, but the node is not a function".into(),
            ),
            (
                vec!["name", "x", &gone],
                format!(r#""{gone}" is not a name or the start of a stored hash"#),
            ),
            (
                vec!["name", "x", "y"],
                r#""y" is not a name or the start of a stored hash"#.into(),
            ),
        ];
        for (args, want) in cases {
            assert_eq!(error(&mut store, &args), want);
        }
        assert_eq!(store.names().unwrap(), []);
    }

    /// Save `(2 + 3) * (2 + 3)` and give the hashes of 2, 3, sum, product.
    fn square(store: &mut Memory) -> [String; 4] {
        let mut add = |json: &str| devon(store, &["add-node", json]).unwrap();
        let two = add(r#"{"kind": "Int", "value": 2}"#);
        let three = add(r#"{"kind": "Int", "value": 3}"#);
        let sum = add(&format!(
            r#"{{"kind": "Add", "inputs": ["{two}", "{three}"]}}"#
        ));
        let product = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{sum}", "{sum}"]}}"#
        ));
        [two, three, sum, product]
    }

    #[test]
    fn deps_prints_a_node_and_its_inputs_to_a_depth() {
        let mut store = Memory::default();
        let [two, three, sum, product] = square(&mut store);
        // Depth 1: only the node and its direct inputs.
        let want = format!("{product} Mul\n  {sum} Add\n  {sum} Add");
        assert_eq!(devon(&mut store, &["deps", &product]).unwrap(), want);
        assert_eq!(
            devon(&mut store, &["deps", &product, "--depth", "1"]).unwrap(),
            want
        );
        assert_eq!(
            devon(&mut store, &["deps", &product, "--depth", "0"]).unwrap(),
            format!("{product} Mul")
        );
        // A node that is used twice is opened once.
        let want =
            format!("{product} Mul\n  {sum} Add\n    {two} Int 2\n    {three} Int 3\n  {sum} Add");
        for depth in ["2", "9"] {
            assert_eq!(
                devon(&mut store, &["deps", &product, "--depth", depth]).unwrap(),
                want
            );
        }
    }

    #[test]
    fn named_dependents_stop_at_the_nearest_names() {
        let mut store = Memory::default();
        let text = "fn tax(x: Int) -> Int = x * 20 + 1
fn price(x: Int) -> Int = tax(x) + 1
fn total(x: Int) -> Int = price(x) + price(x)
fn fee(x: Int) -> Int = x * 20";
        let added = syntax::add(&mut store, text).unwrap();
        let known = Hashes(store.hashes().unwrap());
        let short = |at: usize| known.short(added[at].1);
        // `20` is in tax and fee; price is above tax, so it is not listed.
        let mut want = [
            format!("{} Fn = tax(x)", short(0)),
            format!("{} Fn = fee(x)", short(3)),
        ];
        want.sort();
        let twenty = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 20}"#]).unwrap();
        let text = devon(&mut store, &["dependents", &twenty, "--names"]).unwrap();
        assert_eq!(text, format!("{}\n2 found", want.join("\n")));
        let text = devon(&mut store, &["dependents", "price", "--names"]).unwrap();
        assert_eq!(text, format!("{} Fn = total(x)\n1 found", short(2)));
    }

    #[test]
    fn dependents_lists_every_node_that_uses_a_hash() {
        let mut store = Memory::default();
        let [two, _, sum, product] = square(&mut store);
        let double = format!(r#"{{"kind": "Add", "inputs": ["{two}", "{two}"]}}"#);
        let double = devon(&mut store, &["add-node", &double]).unwrap();
        let mut want = [format!("{sum} Add"), format!("{double} Add")];
        want.sort();
        assert_eq!(
            devon(&mut store, &["dependents", &two]).unwrap(),
            want.join("\n")
        );
        assert_eq!(
            devon(&mut store, &["dependents", &sum]).unwrap(),
            format!("{product} Mul")
        );
        assert_eq!(devon(&mut store, &["dependents", &product]).unwrap(), "");
        let gone = "ab".repeat(32);
        assert_eq!(
            error(&mut store, &["dependents", &gone]),
            format!(r#""{gone}" is not a name or the start of a stored hash"#)
        );
    }

    #[test]
    fn a_line_shows_data_and_names() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        devon(&mut store, &["name", "max", &function, "--params", "a,b"]).unwrap();
        devon(&mut store, &["name", "biggest", &function]).unwrap();
        let call = r#"{"kind": "Call", "inputs": ["max", "max", "max"]}"#;
        assert!(devon(&mut store, &["add-node", call]).is_err());
        let call = format!(r#"{{"kind": "Call", "inputs": ["max", "{five}", "{five}"]}}"#);
        let call = devon(&mut store, &["add-node", &call]).unwrap();

        let lines = devon(&mut store, &["deps", &call, "--depth", "3"]).unwrap();
        let lines: Vec<_> = lines.lines().collect();
        assert_eq!(lines[0], format!("{call} Call"));
        assert_eq!(lines[1], format!("  {function} Fn = biggest = max(a, b)"));
        assert!(
            lines[2].ends_with(" Signature Fn(Int, Int) -> Int"),
            "{}",
            lines[2]
        );
        assert!(lines[3].ends_with(" If"), "{}", lines[3]);
        assert!(lines[4].ends_with(" Less"), "{}", lines[4]);
        assert!(lines[5].ends_with(" Param 0.1: Int"), "{}", lines[5]);
        assert_eq!(lines[7], format!("  {five} Int 5"));
        assert_eq!(devon(&mut store, &["dependents", "max"]).unwrap(), lines[0]);
    }

    #[test]
    fn check_prints_the_type() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        devon(&mut store, &["name", "max", &function]).unwrap();
        assert_eq!(
            devon(&mut store, &["check", "max"]).unwrap(),
            "Fn(Int, Int) -> Int"
        );
        assert_eq!(devon(&mut store, &["check", &five]).unwrap(), "Int");

        // Self is a node of its own, with JSON and a line in deps.
        let me = r#"{"kind": "Self", "depth": 0, "type": {"params": ["Int"], "result": "Int"}}"#;
        let me = devon(&mut store, &["add-node", me]).unwrap();
        let shown = devon(&mut store, &["show", &me]).unwrap();
        assert!(shown.contains(r#""kind":"Self""#), "{shown}");
        assert_eq!(devon(&mut store, &["add-node", &shown]).unwrap(), me);
        let line = devon(&mut store, &["deps", &me, "--depth", "0"]).unwrap();
        assert!(line.ends_with(" Self 0: Fn(Int) -> Int"), "{line}");
        let text = error(&mut store, &["check", &me]);
        assert!(
            text.ends_with("Self at depth 0 is outside every Fn"),
            "{text}"
        );

        // A parameter outside every function can be stored, but it is not a program.
        let open = r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#;
        let open = devon(&mut store, &["add-node", open]).unwrap();
        let text = error(&mut store, &["check", &open]);
        assert!(
            text.ends_with("parameter (0, 0) is outside every Fn"),
            "{text}"
        );
    }

    #[test]
    fn run_prints_the_result() {
        let mut store = Memory::default();
        let (function, five) = max(&mut store);
        devon(&mut store, &["name", "max", &function]).unwrap();
        assert_eq!(devon(&mut store, &["run", "max", "2", "3"]).unwrap(), "3");
        assert_eq!(
            devon(&mut store, &["run", "max", "-2", "-3"]).unwrap(),
            "-2"
        );
        assert_eq!(
            devon(&mut store, &["run", &function, "7", "7"]).unwrap(),
            "7"
        );
        assert_eq!(devon(&mut store, &["run", &five]).unwrap(), "5");

        let less = format!(r#"{{"kind": "Less", "inputs": ["{five}", "{five}"]}}"#);
        let less = devon(&mut store, &["add-node", &less]).unwrap();
        assert_eq!(devon(&mut store, &["run", &less]).unwrap(), "false");
    }

    #[test]
    fn a_wrong_run_gives_a_clear_error() {
        let mut store = Memory::default();
        let (function, _) = max(&mut store);
        let wrong = "the arguments do not match the program type Fn(Int, Int) -> Int";
        assert_eq!(error(&mut store, &["run", &function, "2"]), wrong);
        let text = error(&mut store, &["run", &function, "2", "true"]);
        assert_eq!(text, r#"argument "true" is not a value of type Int"#);
        let text = error(&mut store, &["run", &function, "2", "x"]);
        assert_eq!(text, r#"argument "x" is not a value of type Int"#);

        let big = format!(r#"{{"kind": "Int", "value": {}}}"#, i64::MAX);
        let big = devon(&mut store, &["add-node", &big]).unwrap();
        let sum = format!(r#"{{"kind": "Add", "inputs": ["{big}", "{big}"]}}"#);
        let sum = devon(&mut store, &["add-node", &sum]).unwrap();
        let text = error(&mut store, &["run", &sum]);
        assert_eq!(
            text,
            format!("Add #{}: the result does not fit in its type", &sum[..8])
        );
    }

    #[test]
    fn update_moves_every_name_above_and_runs_their_examples() {
        let mut store = Memory::default();
        let [two, three, sum, product] = square(&mut store);
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let nine = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{three}", "{three}"]}}"#
        ));
        let five = add(r#"{"kind": "Int", "value": 5}"#);
        let four = add(r#"{"kind": "Int", "value": 4}"#);
        let flag = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{two}", "{three}"]}}"#
        ));
        let other = add(&format!(
            r#"{{"kind": "Sub", "inputs": ["{five}", "{three}"]}}"#
        ));
        for (name, hash) in [
            ("two", &two),
            ("sum", &sum),
            ("square", &product),
            ("nine", &nine),
        ] {
            devon(&mut store, &["name", name, hash]).unwrap();
        }
        devon(&mut store, &["example", "--gives", "25", "square"]).unwrap();
        let names = store.names().unwrap();

        // 4 gives a square of 49, so the example breaks: no name moves.
        let text = error(&mut store, &["update", "two", &four]);
        assert!(text.contains("square: fail [] -> 25, got 49"), "{text}");
        assert!(text.ends_with("no name moved"), "{text}");
        let text = error(&mut store, &["update", "two", &flag]);
        assert_eq!(text, "the types differ: Int and Bool");
        assert_eq!(store.names().unwrap(), names);

        // 5 - 3 is 2 too: every name above `two` moves, `nine` does not.
        let text = devon(&mut store, &["update", "two", &other]).unwrap();
        let hash = |store: &Memory, name: &str| {
            let names = store.names().unwrap();
            names
                .into_iter()
                .find(|n| n.name == name)
                .unwrap()
                .hash
                .to_string()
        };
        let want = ["square", "sum", "two"].map(|name| {
            let new = hash(&store, name);
            format!("{name} -> {}", &new[..8])
        });
        assert_eq!(text, format!("{}\n3 names moved", want.join("\n")));
        assert!(hash(&store, "two").starts_with(&other));
        assert!(hash(&store, "nine").starts_with(&nine));
        assert!(!hash(&store, "square").starts_with(&product));
        assert_eq!(devon(&mut store, &["run", "square"]).unwrap(), "25");
        assert_eq!(devon(&mut store, &["run", &product]).unwrap(), "25");
        let text = error(&mut store, &["update", "zero", &other]);
        assert_eq!(text, "no name \"zero\"");
    }

    #[test]
    fn diff_prints_only_the_nodes_that_differ() {
        let mut store = Memory::default();
        let [two, three, sum, product] = square(&mut store);
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let four = add(r#"{"kind": "Int", "value": 4}"#);
        let other = add(&format!(
            r#"{{"kind": "Add", "inputs": ["{two}", "{four}"]}}"#
        ));
        let changed = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{other}", "{other}"]}}"#
        ));
        let flag = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{two}", "{three}"]}}"#
        ));
        devon(&mut store, &["name", "square", &product]).unwrap();
        // The same change under both inputs is printed once.
        let text = devon(&mut store, &["diff", "square", &changed]).unwrap();
        let want = format!("at 0.1\n- {three} Int 3\n+ {four} Int 4\n1 changes");
        assert_eq!(text, want);
        let text = devon(&mut store, &["diff", &sum, &flag]).unwrap();
        let want = format!("at root\n- {sum} Add\n+ {flag} Less\n1 changes");
        assert_eq!(text, want);
        let text = devon(&mut store, &["diff", &sum, &sum]).unwrap();
        assert_eq!(text, "0 changes");
    }

    #[test]
    fn replace_shows_the_names_that_would_change() {
        let mut store = Memory::default();
        let [two, three, sum, product] = square(&mut store);
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let other = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{three}", "{three}"]}}"#
        ));
        let flag = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{two}", "{three}"]}}"#
        ));
        for (name, hash) in [
            ("sum", &sum),
            ("square", &product),
            ("total", &product),
            ("nine", &other),
        ] {
            devon(&mut store, &["name", name, hash]).unwrap();
        }
        let before = (store.hashes().unwrap(), store.names().unwrap());

        // `two` is under the sum, the product and the flag; not under `nine`.
        let text = devon(&mut store, &["replace", &two, &three]).unwrap();
        let mut want = [
            format!("{product} Mul = square = total"),
            format!("{sum} Add = sum"),
        ];
        want.sort();
        let want = format!("4 nodes and 3 names would change\n{}", want.join("\n"));
        assert_eq!(text, want);
        // Names work too. Only the node itself and what is above it change.
        let text = devon(&mut store, &["replace", "square", "nine"]).unwrap();
        assert_eq!(
            text,
            format!("1 nodes and 2 names would change\n{product} Mul = square = total")
        );
        let text = devon(&mut store, &["replace", &flag, &flag]).unwrap();
        assert_eq!(text, "1 nodes and 0 names would change");

        let text = error(&mut store, &["replace", &two, &flag]);
        assert_eq!(text, "the types differ: Int and Bool");
        assert_eq!(
            (store.hashes().unwrap(), store.names().unwrap()),
            before,
            "only a preview"
        );
    }

    #[test]
    fn hashes_are_short_in_output_and_any_unique_start_works_in_input() {
        let mut store = Memory::default();
        let mut shorts = vec![];
        for n in 0..40 {
            let json = format!(r#"{{"kind": "Int", "value": {n}}}"#);
            shorts.push(devon(&mut store, &["add-node", &json]).unwrap());
        }
        assert!(shorts.iter().all(|short| short.len() == 8), "{shorts:?}");
        let full = Node::new(Kind::Int(7), []).hash().to_string();
        for start in [
            &full[..],
            &full[..20],
            &full[..8],
            &full[..8].to_uppercase(),
        ] {
            let shown = devon(&mut store, &["show", start]).unwrap();
            assert_eq!(
                shown,
                format!(r#"{{"hash":"{}","kind":"Int","value":7}}"#, shorts[7])
            );
        }

        // 40 hashes and 16 first characters: some start is not unique.
        let first = |short: &String| short[..1].to_string();
        let start = shorts.iter().map(first).find(|start| {
            shorts
                .iter()
                .filter(|short| short.starts_with(start))
                .count()
                > 1
        });
        let start = start.unwrap();
        for command in ["show", "run", "check", "deps", "dependents"] {
            let text = error(&mut store, &[command, &start]);
            assert!(
                text.starts_with(&format!(r#""{start}" is the start of "#)),
                "{text}"
            );
            assert!(text.ends_with("give more characters"), "{text}");
        }
        let json = format!(r#"{{"kind": "Add", "inputs": ["{start}", "{start}"]}}"#);
        assert!(error(&mut store, &["add-node", &json]).ends_with("give more characters"));
        assert_eq!(store.hashes().unwrap().len(), 40);
    }

    #[test]
    fn reindex_builds_the_index_again() {
        let mut store = Memory::default();
        let [two, _, _, product] = square(&mut store);
        let ask = |store: &mut Memory| {
            let deps = devon(store, &["deps", &product, "--depth", "9"]).unwrap();
            (deps, devon(store, &["dependents", &two]).unwrap())
        };
        let before = ask(&mut store);
        store.clear().unwrap();
        assert_ne!(ask(&mut store), before);
        assert_eq!(devon(&mut store, &["reindex"]).unwrap(), "4 nodes");
        assert_eq!(ask(&mut store), before);
    }

    /// Save `with_tax(price, rate) = round(price * rate)` to cents and name it.
    fn with_tax(store: &mut Memory) {
        let mut add = |json: &str| devon(store, &["add-node", json]).unwrap();
        let price = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Money"}"#);
        let rate = add(r#"{"kind": "Param", "depth": 0, "index": 1, "type": "Decimal"}"#);
        let product = add(&format!(
            r#"{{"kind": "Mul", "inputs": ["{price}", "{rate}"]}}"#
        ));
        let round = r#""kind": "Round", "places": 2, "mode": "half_even""#;
        let body = add(&format!(r#"{{{round}, "inputs": ["{product}"]}}"#));
        let signature =
            r#"{"kind": "Signature", "params": ["Money", "Decimal"], "result": "Money"}"#;
        let function = format!(
            r#"{{"kind": "Fn", "inputs": ["{}", "{body}"]}}"#,
            add(signature)
        );
        let function = add(&function);
        devon(
            store,
            &["name", "with_tax", &function, "--params", "price,rate"],
        )
        .unwrap();
    }

    #[test]
    fn business_values_are_arguments_and_results() {
        let mut store = Memory::default();
        with_tax(&mut store);
        assert_eq!(
            devon(&mut store, &["check", "with_tax"]).unwrap(),
            "Fn(Money, Decimal) -> Money"
        );
        assert_eq!(
            devon(&mut store, &["run", "with_tax", "10.99 EUR", "1.2"]).unwrap(),
            "13.19 EUR"
        );
        assert_eq!(
            devon(&mut store, &["run", "with_tax", "-0.125 USD", "1"]).unwrap(),
            "-0.12 USD"
        );
        for (args, text) in [
            (
                ["10.99", "1.2"],
                r#"argument "10.99" is not a value of type Money"#,
            ),
            (
                ["10.99 eur", "1.2"],
                r#"argument "10.99 eur" is not a value of type Money"#,
            ),
            (
                ["10.99 EUR", "1,2"],
                r#"argument "1,2" is not a value of type Decimal"#,
            ),
        ] {
            assert_eq!(
                error(&mut store, &["run", "with_tax", args[0], args[1]]),
                text
            );
        }
        let lines = devon(&mut store, &["deps", "with_tax", "--depth", "3"]).unwrap();
        assert!(lines.contains(" Round 2 half_even\n"), "{lines}");
        assert!(lines.contains(" Param 0.0: Money\n"), "{lines}");
    }

    #[test]
    fn a_list_or_a_tuple_can_be_an_argument() {
        let mut store = Memory::default();
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let ty = r#"{"tuple": [{"list": "Text"}, "Int"]}"#;
        let pair = add(&format!(
            r#"{{"kind": "Param", "depth": 0, "index": 0, "type": {ty}}}"#
        ));
        let words = add(&format!(
            r#"{{"kind": "Field", "index": 0, "inputs": ["{pair}"]}}"#
        ));
        let size = add(&format!(r#"{{"kind": "Size", "inputs": ["{words}"]}}"#));
        let signature = add(&format!(
            r#"{{"kind": "Signature", "params": [{ty}], "result": "Int"}}"#
        ));
        let count = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{size}"]}}"#
        ));
        let run = |store: &mut Memory, arg| devon(store, &["run", &count, arg]);
        assert_eq!(run(&mut store, r#"(["a", "b, c"], 7)"#).unwrap(), "2");
        let error = run(&mut store, "([a], 7)").unwrap_err().to_string();
        assert!(
            error.contains("is not a value of type (List<Text>, Int)"),
            "{error}"
        );
    }

    #[test]
    fn every_business_kind_goes_to_json_and_back() {
        let mut store = Memory::default();
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let text = add(r#"{"kind": "Text", "value": "hi \"you\""}"#);
        let amount = add(r#"{"kind": "Decimal", "value": "12.50"}"#);
        let day = add(r#"{"kind": "Date", "value": "2026-12-18"}"#);
        let moment = add(
            r#"{"kind": "DateTime", "value": "2026-12-18T09:30:00.5+03:00"}"#
                .replace(".5", ".500")
                .as_str(),
        );
        let hour = add(r#"{"kind": "Duration", "value": "3600s"}"#);
        let money = add(&format!(
            r#"{{"kind": "Money", "currency": "USD", "inputs": ["{amount}"]}}"#
        ));
        let round = add(&format!(
            r#"{{"kind": "Round", "places": 0, "mode": "down", "inputs": ["{money}"]}}"#
        ));
        let later = add(&format!(
            r#"{{"kind": "Add", "inputs": ["{moment}", "{hour}"]}}"#
        ));
        let of_money = add(&format!(r#"{{"kind": "Amount", "inputs": ["{money}"]}}"#));
        let currency = add(&format!(r#"{{"kind": "Currency", "inputs": ["{money}"]}}"#));
        let equal = add(&format!(
            r#"{{"kind": "Equal", "inputs": ["{day}", "{day}"]}}"#
        ));
        let some = add(&format!(r#"{{"kind": "Some", "inputs": ["{text}"]}}"#));
        let none = add(r#"{"kind": "None", "type": {"option": "Date"}}"#);
        let ok = add(&format!(
            r#"{{"kind": "Ok", "error": "Text", "inputs": ["{round}"]}}"#
        ));
        let err = add(&format!(
            r#"{{"kind": "Err", "ok": {{"ok": "Money", "error": "Int"}}, "inputs": ["{text}"]}}"#
        ));
        let param = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Text"}"#);
        let signature = add(r#"{"kind": "Signature", "params": ["Text"], "result": "Text"}"#);
        let same = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{param}"]}}"#
        ));
        let open = add(&format!(
            r#"{{"kind": "Match", "inputs": ["{some}", "{same}", "{text}"]}}"#
        ));

        let all = [
            &text, &amount, &day, &moment, &hour, &money, &round, &later, &equal, &some, &none,
            &ok, &err, &open, &of_money, &currency,
        ];
        for hash in all {
            let shown = devon(&mut store, &["show", hash]).unwrap();
            assert_eq!(
                &devon(&mut store, &["add-node", &shown]).unwrap(),
                hash,
                "{shown}"
            );
        }
        let results = [
            (&text, "hi \"you\"", "Text"),
            (&amount, "12.5", "Decimal"),
            (&money, "12.5 USD", "Money"),
            (&round, "12 USD", "Money"),
            (&of_money, "12.5", "Decimal"),
            (&currency, "USD", "Text"),
            (&later, "2026-12-18T10:30:00.500+03:00", "DateTime"),
            (&equal, "true", "Bool"),
            (&some, r#"Some("hi \"you\"")"#, "Option<Text>"),
            (&none, "None", "Option<Option<Date>>"),
            (&ok, "Ok(12 USD)", "Result<Money, Text>"),
            (
                &err,
                r#"Err("hi \"you\"")"#,
                "Result<Result<Money, Int>, Text>",
            ),
            (&open, "hi \"you\"", "Text"),
        ];
        for (hash, result, ty) in results {
            assert_eq!(devon(&mut store, &["run", hash]).unwrap(), result);
            assert_eq!(devon(&mut store, &["check", hash]).unwrap(), ty);
        }
        let line = devon(&mut store, &["deps", &text, "--depth", "0"]).unwrap();
        assert_eq!(line, format!(r#"{text} Text "hi \"you\"""#));
    }

    #[test]
    fn bad_business_data_is_rejected_with_a_clear_error() {
        let mut store = Memory::default();
        let cases = [
            (
                r#"{"kind": "Decimal", "value": 12.5}"#,
                r#"Decimal needs a text "value""#,
            ),
            (
                r#"{"kind": "Decimal", "value": "12,5"}"#,
                "a decimal is digits with a point inside, like -12.50",
            ),
            (
                r#"{"kind": "Date", "value": "2026-02-30"}"#,
                "a date is a real day like 2026-12-18",
            ),
            (
                r#"{"kind": "DateTime", "value": "2026-12-18T09:30:00"}"#,
                "a moment is like 2026-12-18T09:30:00+03:00, always with an offset",
            ),
            (
                r#"{"kind": "Duration", "value": "1h"}"#,
                "a duration is seconds like 90s or 0.25s, to the millisecond",
            ),
            (
                r#"{"kind": "Money", "currency": "usd"}"#,
                "a currency is three capital letters, like USD",
            ),
            (
                r#"{"kind": "Round", "places": 2, "mode": "up"}"#,
                "rounding is half_even, half_up or down",
            ),
            (
                r#"{"kind": "Round", "places": 300, "mode": "down"}"#,
                r#"Round needs "places" from 0 to 255"#,
            ),
            (
                r#"{"kind": "None", "type": "Number"}"#,
                r#""Number" is not a type"#,
            ),
            (
                r#"{"kind": "None", "type": {"option": 5}}"#,
                "5 is not a type",
            ),
        ];
        for (json, want) in cases {
            assert_eq!(error(&mut store, &["add-node", json]), want, "{json}");
        }
        assert_eq!(store.hashes().unwrap(), []);
    }

    #[test]
    fn an_external_node_is_saved_shown_and_checked() {
        let mut store = Memory::default();
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let signature = add(
            r#"{"kind": "Signature", "params": ["Text"], "result": {"ok": "Text", "error": "Text"}}"#,
        );
        let lock = "ab".repeat(32);
        let external = |version: &str| {
            format!(
                r#"{{"kind": "External", "package": "requests", "version": "{version}", "symbol": "get", "lock": "{lock}", "inputs": ["{signature}"]}}"#
            )
        };
        let get = add(&external("2.32.3"));
        assert_ne!(add(&external("2.32.4")), get, "a new version is a new node");
        let url = add(r#"{"kind": "Text", "value": "https://example.com"}"#);
        let call = add(&format!(
            r#"{{"kind": "Call", "inputs": ["{get}", "{url}"]}}"#
        ));
        devon(&mut store, &["name", "http_get", &get, "--params", "url"]).unwrap();

        let shown = devon(&mut store, &["show", "http_get"]).unwrap();
        assert!(shown.contains(&format!(r#""lock":"{lock}""#)), "{shown}");
        assert_eq!(devon(&mut store, &["add-node", &shown]).unwrap(), get);
        assert_eq!(
            devon(&mut store, &["check", &call]).unwrap(),
            "Result<Text, Text>"
        );
        let line = devon(&mut store, &["deps", "http_get", "--depth", "0"]).unwrap();
        assert_eq!(
            line,
            format!("{get} External requests 2.32.3 get = http_get(url)")
        );
        let text = error(&mut store, &["run", &call]);
        assert!(
            text.ends_with(": an external node needs a binding to run"),
            "{text}"
        );

        let bad = external("1").replace(&lock, "abc");
        let text = error(&mut store, &["add-node", &bad]);
        assert_eq!(
            text,
            r#""lock" is the hash of the lock file: 64 hex characters"#
        );
        let text = error(
            &mut store,
            &["add-node", &external("1").replace(&signature, &url)],
        );
        assert!(
            text.ends_with(": input 0 must be a signature node"),
            "{text}"
        );
    }

    /// Save an external node `Fn(Text) -> result` and give its hash.
    fn external(store: &mut Memory, symbol: &str, result: &str) -> String {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["Text"], "result": {result}}}"#);
        let signature = devon(store, &["add-node", &signature]).unwrap();
        let lock = "00".repeat(32);
        let node = format!(
            r#"{{"kind": "External", "package": "rust-std", "version": "1.100", "symbol": "{symbol}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        devon(store, &["add-node", &node]).unwrap()
    }

    #[test]
    fn a_bound_external_node_runs() {
        let mut store = Memory::default();
        let length = external(&mut store, "chars().count", r#""Int""#);
        devon(&mut store, &["name", "length", &length, "--params", "text"]).unwrap();
        let text = error(&mut store, &["run", "length", "привет"]);
        assert!(
            text.ends_with(": an external node needs a binding to run"),
            "{text}"
        );

        let said = devon(&mut store, &["bind", "length", "text.length"]).unwrap();
        assert_eq!(said, format!("{length} -> interpreter text.length"));
        assert_eq!(
            devon(&mut store, &["run", "length", "привет"]).unwrap(),
            "6"
        );
        // The binding is a node that uses the external node.
        let users = devon(&mut store, &["dependents", "length"]).unwrap();
        assert!(
            users.contains(" Binding interpreter text.length = bind/interpreter/"),
            "{users}"
        );
        // The same binding again changes nothing.
        let before = store.hashes().unwrap();
        devon(&mut store, &["bind", "length", "text.length"]).unwrap();
        assert_eq!(store.hashes().unwrap(), before);

        // Our own code calls it like any function.
        let word = devon(
            &mut store,
            &["add-node", r#"{"kind": "Text", "value": "abc"}"#],
        )
        .unwrap();
        let call = format!(r#"{{"kind": "Call", "inputs": ["length", "{word}"]}}"#);
        let call = devon(&mut store, &["add-node", &call]).unwrap();
        assert_eq!(devon(&mut store, &["run", &call]).unwrap(), "3");
    }

    #[test]
    fn a_binding_is_checked_when_it_is_saved() {
        let mut store = Memory::default();
        let length = external(&mut store, "len", r#""Int""#);
        let upper = external(&mut store, "upper", r#""Text""#);
        let text = error(&mut store, &["bind", &upper, "text.length"]);
        assert_eq!(
            text,
            "the function text.length is Fn(Text) -> Int, but the node is Fn(Text) -> Text"
        );
        let text = error(&mut store, &["bind", &length, "text.size"]);
        let known = "text.length, text.upper, int.parse, decimal.from_int";
        assert_eq!(
            text,
            format!(r#"the interpreter has no function "text.size"; it has: {known}"#)
        );
        // `add-node` checks the same things.
        let node = format!(
            r#"{{"kind": "Binding", "target": "interpreter", "function": "text.upper", "inputs": ["{length}"]}}"#
        );
        assert!(error(&mut store, &["add-node", &node]).starts_with("the function text.upper is"));
        // Only an external node can have a binding.
        let own = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 1}"#]).unwrap();
        let text = error(&mut store, &["bind", &own, "text.length"]);
        assert!(
            text.ends_with(": input 0 must be an external node: only they have bindings"),
            "{text}"
        );
        assert_eq!(store.names().unwrap(), []);

        // Another target cannot be checked here. Its own runtime does that.
        let said = devon(
            &mut store,
            &["bind", &upper, "str.upper", "--target", "python"],
        )
        .unwrap();
        assert_eq!(said, format!("{upper} -> python str.upper"));
        let text = error(&mut store, &["run", &upper, "abc"]);
        assert!(
            text.ends_with(": an external node needs a binding to run"),
            "{text}"
        );
        // A binding can move: the name points to the new one.
        devon(&mut store, &["bind", &upper, "text.upper"]).unwrap();
        assert_eq!(devon(&mut store, &["run", &upper, "abc"]).unwrap(), "ABC");
        assert_eq!(
            store.names().unwrap().len(),
            2,
            "one active binding for each target"
        );
    }

    /// Ask the web adapter and give the status and the body.
    fn web(store: &Memory, method: &str, target: &str, body: &str) -> (u16, String) {
        let reply = web::respond(store, method, target, body);
        (reply.status, reply.body)
    }

    #[test]
    fn a_request_goes_through_a_route_to_a_handler() {
        let mut store = Memory::default();
        let (max, _) = max(&mut store);
        with_tax(&mut store);
        let said = devon(&mut store, &["route", "GET", "/max/{}/{}", &max]).unwrap();
        assert_eq!(said, format!("GET /max/{{}}/{{}} -> {max}"));
        devon(
            &mut store,
            &["route", "GET", "/tax/{}", "with_tax", "--query", "rate"],
        )
        .unwrap();

        assert_eq!(web(&store, "GET", "/max/2/31", ""), (200, "31".into()));
        assert_eq!(
            web(&store, "GET", "/max/-2/-31?x=1", ""),
            (200, "-2".into())
        );
        assert_eq!(
            web(&store, "GET", "/tax/10.99%20EUR?rate=1.2", ""),
            (200, "13.19 EUR".into())
        );
        // Bad input is the fault of the client.
        let (status, body) = web(&store, "GET", "/max/2/many", "");
        assert_eq!(
            (status, body.as_str()),
            (400, r#"argument "many" is not a value of type Int"#)
        );
        let (status, body) = web(&store, "GET", "/tax/10.99%20EUR", "");
        assert_eq!(
            (status, body.as_str()),
            (400, r#"the query value "rate" is missing"#)
        );
        for (method, target) in [
            ("POST", "/max/2/3"),
            ("GET", "/max/2"),
            ("GET", "/min/2/3"),
            ("GET", "/"),
        ] {
            let (status, body) = web(&store, method, target, "");
            let path = target.split('?').next().unwrap();
            assert_eq!(
                (status, body),
                (404, format!("no route for {method} {path}"))
            );
        }
        // An error inside the program is the fault of the server.
        let (status, body) = web(
            &store,
            "GET",
            "/tax/99999999999999999999999999999999999999%20EUR?rate=10",
            "",
        );
        assert_eq!(status, 500);
        assert!(
            body.ends_with(": the result does not fit in its type"),
            "{body}"
        );
    }

    #[test]
    fn the_body_and_the_result_have_types() {
        let mut store = Memory::default();
        // POST /length gives the body to a bound external node.
        let length = external(&mut store, "len", r#""Int""#);
        devon(&mut store, &["bind", &length, "text.length"]).unwrap();
        devon(&mut store, &["route", "POST", "/length", &length, "--body"]).unwrap();
        assert_eq!(web(&store, "POST", "/length", "привет"), (200, "6".into()));

        // A Result: an error value is a 400.
        let parse = external(&mut store, "parse", r#"{"ok": "Int", "error": "Text"}"#);
        devon(&mut store, &["bind", &parse, "int.parse"]).unwrap();
        devon(&mut store, &["route", "GET", "/parse/{}", &parse]).unwrap();
        assert_eq!(web(&store, "GET", "/parse/42", ""), (200, "42".into()));
        assert_eq!(
            web(&store, "GET", "/parse/4x", ""),
            (400, r#""4x" is not a whole number"#.into())
        );

        // An Option: nothing is a 404. positive(x) = if 0 < x then Some(x) else None
        let mut add = |json: &str| devon(&mut store, &["add-node", json]).unwrap();
        let x = add(r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#);
        let zero = add(r#"{"kind": "Int", "value": 0}"#);
        let less = add(&format!(
            r#"{{"kind": "Less", "inputs": ["{zero}", "{x}"]}}"#
        ));
        let some = add(&format!(r#"{{"kind": "Some", "inputs": ["{x}"]}}"#));
        let none = add(r#"{"kind": "None", "type": "Int"}"#);
        let pick = add(&format!(
            r#"{{"kind": "If", "inputs": ["{less}", "{some}", "{none}"]}}"#
        ));
        let signature =
            add(r#"{"kind": "Signature", "params": ["Int"], "result": {"option": "Int"}}"#);
        let positive = add(&format!(
            r#"{{"kind": "Fn", "inputs": ["{signature}", "{pick}"]}}"#
        ));
        devon(&mut store, &["route", "GET", "/positive/{}", &positive]).unwrap();
        assert_eq!(web(&store, "GET", "/positive/7", ""), (200, "7".into()));
        assert_eq!(
            web(&store, "GET", "/positive/-7", ""),
            (404, "not found".into())
        );
    }

    #[test]
    fn a_route_is_a_node_and_a_name() {
        let mut store = Memory::default();
        let (max, five) = max(&mut store);
        devon(&mut store, &["route", "GET", "/max/{}/{}", &max]).unwrap();
        let route = store
            .name("route/GET /max/{}/{}")
            .unwrap()
            .unwrap()
            .hash
            .to_string();
        let shown = devon(&mut store, &["show", &route]).unwrap();
        assert!(
            shown.contains(r#""method":"GET","names""#) && shown.contains(r#""path":"/max/{}/{}""#),
            "{shown}"
        );
        assert_eq!(
            devon(&mut store, &["add-node", &shown]).unwrap(),
            route[..8]
        );
        let users = devon(&mut store, &["dependents", &max]).unwrap();
        assert_eq!(
            users,
            format!(
                "{} Route GET /max/{{}}/{{}} = route/GET /max/{{}}/{{}}",
                &route[..8]
            )
        );

        // A route that does not fit its handler is rejected.
        let text = error(&mut store, &["route", "GET", "/max/{}", &max]);
        assert!(
            text.ends_with(": the route gives 1 values, but the handler takes 2"),
            "{text}"
        );
        let text = error(&mut store, &["route", "GET", "/five", &five]);
        assert!(
            text.ends_with(": input 0 must be a function, but it is Int"),
            "{text}"
        );
        // A route moves to another handler: the name points to a new node.
        with_tax(&mut store);
        devon(&mut store, &["route", "GET", "/max/{}/{}", "with_tax"]).unwrap();
        assert_eq!(
            web(&store, "GET", "/max/2%20USD/1.5", ""),
            (200, "3 USD".into())
        );
        assert_eq!(
            store
                .names()
                .unwrap()
                .iter()
                .filter(|name| name.name.starts_with("route/"))
                .count(),
            1
        );
    }

    #[test]
    fn test_runs_the_examples_of_every_name_and_keeps_the_results() {
        let mut store = Memory::default();
        let (max, five) = max(&mut store);
        devon(&mut store, &["name", "max", &max]).unwrap();
        devon(&mut store, &["name", "five", &five]).unwrap();
        devon(&mut store, &["example", "--gives", "7", "max", "7", "-4"]).unwrap();
        devon(&mut store, &["example", "--gives", "2", "max", "1", "2"]).unwrap();
        devon(&mut store, &["example", "--gives", "5", "five"]).unwrap();
        let lines = "five: pass [] -> 5\n\
                     max: pass [\"1\", \"2\"] -> 2\n\
                     max: pass [\"7\", \"-4\"] -> 7\n";
        let all = devon(&mut store, &["test"]).unwrap();
        assert_eq!(all, format!("{lines}3 pass, 0 fail (3 run, 0 kept)"));
        // Nothing changed, so nothing runs again.
        let all = devon(&mut store, &["test"]).unwrap();
        assert_eq!(all, format!("{lines}3 pass, 0 fail (0 run, 3 kept)"));
        // A result in the interpreter is not a result in a target.
        let text = error(&mut store, &["test", "--target", "cobol"]);
        assert!(text.contains("got an error: no target \"cobol\""), "{text}");
        assert!(text.ends_with("0 pass, 3 fail (3 run, 0 kept)"), "{text}");
        // A new example runs; the others are kept.
        devon(&mut store, &["example", "--gives", "0", "max", "0", "0"]).unwrap();
        let all = devon(&mut store, &["test"]).unwrap();
        assert!(all.ends_with("4 pass, 0 fail (1 run, 3 kept)"), "{all}");

        // max gets a body that gives 5: its examples run again on it and
        // fail, so test fails.
        let signature = r#"{"kind": "Signature", "params": ["Int", "Int"], "result": "Int"}"#;
        let signature = devon(&mut store, &["add-node", signature]).unwrap();
        let body = format!(r#"{{"kind": "Fn", "inputs": ["{signature}", "{five}"]}}"#);
        let changed = devon(&mut store, &["add-node", &body]).unwrap();
        devon(&mut store, &["name", "max", &changed]).unwrap();
        let text = error(&mut store, &["test"]);
        assert!(
            text.contains("max: fail [\"7\", \"-4\"] -> 7, got 5"),
            "{text}"
        );
        assert!(text.ends_with("1 pass, 3 fail (3 run, 1 kept)"), "{text}");
    }

    #[test]
    fn examples_say_what_a_function_gives() {
        let mut store = Memory::default();
        let (max, _) = max(&mut store);
        devon(&mut store, &["name", "max", &max]).unwrap();
        let example = |store: &mut Memory, args: &[&str]| {
            let (args, gives) = args.split_at(args.len() - 2);
            devon(
                store,
                &[&["example", gives[0], gives[1], "max"][..], args].concat(),
            )
            .unwrap()
        };
        assert_eq!(
            example(&mut store, &["7", "-4", "--gives", "7"]),
            r#"pass ["7", "-4"] -> 7"#
        );
        assert_eq!(
            example(&mut store, &["1", "2", "--gives", "1"]),
            r#"fail ["1", "2"] -> 1, got 2"#
        );
        let text = error(&mut store, &["example", "--gives", "1", "max", "1"]);
        assert_eq!(
            text,
            "the arguments do not match the program type Fn(Int, Int) -> Int"
        );
        let text = error(&mut store, &["example", "--gives", "1", "max", "1", "x"]);
        assert_eq!(text, r#"argument "x" is not a value of type Int"#);
        let all = devon(&mut store, &["examples", "max"]).unwrap();
        assert_eq!(
            all,
            "fail [\"1\", \"2\"] -> 1, got 2\npass [\"7\", \"-4\"] -> 7\n1 pass, 1 fail"
        );
        // The same arguments again replace the result.
        example(&mut store, &["1", "2", "--gives", "2"]);
        assert!(
            devon(&mut store, &["examples", "max"])
                .unwrap()
                .ends_with("\n2 pass, 0 fail")
        );

        // A new body for the name: the examples of the old hash still run.
        let (a, b) = (
            r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#,
            r#"{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}"#,
        );
        let (a, b) = (
            devon(&mut store, &["add-node", a]).unwrap(),
            devon(&mut store, &["add-node", b]).unwrap(),
        );
        let less = devon(
            &mut store,
            &[
                "add-node",
                &format!(r#"{{"kind": "Less", "inputs": ["{a}", "{b}"]}}"#),
            ],
        )
        .unwrap();
        let pick = devon(
            &mut store,
            &[
                "add-node",
                &format!(r#"{{"kind": "If", "inputs": ["{less}", "{a}", "{b}"]}}"#),
            ],
        )
        .unwrap();
        let signature = r#"{"kind": "Signature", "params": ["Int", "Int"], "result": "Int"}"#;
        let signature = devon(&mut store, &["add-node", signature]).unwrap();
        let min = devon(
            &mut store,
            &[
                "add-node",
                &format!(r#"{{"kind": "Fn", "inputs": ["{signature}", "{pick}"]}}"#),
            ],
        )
        .unwrap();
        devon(&mut store, &["name", "max", &min]).unwrap();
        let all = devon(&mut store, &["examples", "max"]).unwrap();
        assert_eq!(
            all,
            "fail [\"1\", \"2\"] -> 2, got 1\nfail [\"7\", \"-4\"] -> 7, got -4\n0 pass, 2 fail"
        );
        let old = "pass [\"1\", \"2\"] -> 2\npass [\"7\", \"-4\"] -> 7\n2 pass, 0 fail";
        assert_eq!(devon(&mut store, &["examples", &max]).unwrap(), old);

        // The name keeps its history.
        let history = devon(&mut store, &["history", "max"]).unwrap();
        let hashes: Vec<_> = history
            .lines()
            .map(|line| line.split(' ').nth(1).unwrap())
            .collect();
        assert_eq!(hashes, [&max, &min]);
        assert!(history.starts_with("20"), "{history}");
        assert_eq!(error(&mut store, &["history", "min"]), r#"no name "min""#);

        // A review: the hash, the signature, the examples, the status.
        let report = devon(&mut store, &["review", "max"]).unwrap();
        let want = format!(
            "node {min} Fn(Int, Int) -> Int\nbefore {max} same signature\nexamples: 0 pass, 2 fail\nstatus: open"
        );
        assert_eq!(report, want);
        let report = devon(
            &mut store,
            &["review", "max", "rejected", "--note", "this is min"],
        )
        .unwrap();
        assert!(
            report.ends_with("\nstatus: rejected this is min"),
            "{report}"
        );
        // A status belongs to one hash: the old body is still open.
        let report = devon(&mut store, &["review", &max, "approved"]).unwrap();
        assert_eq!(
            report,
            format!("node {max} Fn(Int, Int) -> Int\nexamples: 2 pass, 0 fail\nstatus: approved")
        );
        devon(&mut store, &["name", "max", &max]).unwrap();
        assert!(
            devon(&mut store, &["review", "max"])
                .unwrap()
                .ends_with("\nstatus: approved")
        );
    }

    #[test]
    fn a_binding_must_pass_the_examples_of_its_node() {
        let mut store = Memory::default();
        let upper = external(&mut store, "to_uppercase", r#""Text""#);
        let said = devon(&mut store, &["example", "--gives", "ab", &upper, "ab"]).unwrap();
        let (start, end) = (
            r#"fail ["ab"] -> ab, got an error: External "#,
            "needs a binding to run",
        );
        assert!(said.starts_with(start) && said.ends_with(end), "{said}");
        let text = error(&mut store, &["bind", &upper, "text.upper"]);
        assert_eq!(
            text,
            r#"the binding to text.upper breaks an example: fail ["ab"] -> ab, got AB"#
        );
        assert_eq!(store.names().unwrap(), [], "a broken binding is not saved");

        devon(&mut store, &["example", "--gives", "AB", &upper, "ab"]).unwrap();
        devon(
            &mut store,
            &["example", "--gives", "STRASSE", &upper, "straße"],
        )
        .unwrap();
        devon(&mut store, &["bind", &upper, "text.upper"]).unwrap();
        assert_eq!(
            devon(&mut store, &["examples", &upper])
                .unwrap()
                .lines()
                .last(),
            Some("2 pass, 0 fail")
        );
    }

    #[test]
    fn a_link_becomes_stale_when_its_name_moves() {
        let mut store = Memory::default();
        let (max, five) = max(&mut store);
        devon(&mut store, &["name", "max", &max]).unwrap();
        let said = devon(&mut store, &["link", "max", "implements", "REQ-12"]).unwrap();
        assert_eq!(said, format!("max IMPLEMENTS REQ-12 at {max}"));
        devon(
            &mut store,
            &["link", "max", "documented-by", "https://example.org/max"],
        )
        .unwrap();
        devon(
            &mut store,
            &["link", &five, "decided-in", "ADR 7: no floats"],
        )
        .unwrap();
        let text = error(&mut store, &["link", "min", "implements", "REQ-1"]);
        assert!(text.contains("min"), "{text}");

        let all = devon(&mut store, &["links"]).unwrap();
        let want = [
            format!("{five} DECIDED_IN ADR 7: no floats at {five}"),
            format!("max DOCUMENTED_BY https://example.org/max at {max}"),
            format!("max IMPLEMENTS REQ-12 at {max}"),
        ];
        // Links of a hash have the full hash as subject, so they sort first.
        assert_eq!(all, want.join("\n"));
        assert_eq!(devon(&mut store, &["links", &five]).unwrap(), want[0]);

        // The name moves: its links are stale until they are made again.
        devon(&mut store, &["name", "max", &five]).unwrap();
        let links = devon(&mut store, &["links", "max"]).unwrap();
        assert_eq!(
            links,
            format!(
                "{}, stale: now {five}\n{}, stale: now {five}",
                want[1], want[2]
            )
        );
        let report = devon(&mut store, &["review", "max"]).unwrap();
        assert!(
            report.ends_with("\nlinks: 2, 2 stale\nstatus: open"),
            "{report}"
        );
        devon(&mut store, &["link", "max", "implements", "REQ-12"]).unwrap();
        let links = devon(&mut store, &["links", "max"]).unwrap();
        assert!(
            links.ends_with(&format!("max IMPLEMENTS REQ-12 at {five}")),
            "{links}"
        );
        assert_eq!(links.matches("stale").count(), 1);
    }

    #[test]
    fn the_context_of_a_node_fits_its_budget() {
        let mut store = Memory::default();
        let (max, _) = max(&mut store);
        devon(&mut store, &["name", "max", &max, "--params", "a,b"]).unwrap();
        devon(&mut store, &["example", "--gives", "7", "max", "7", "4"]).unwrap();
        devon(&mut store, &["link", "max", "implements", "REQ-3"]).unwrap();
        let ten = devon(&mut store, &["add-node", r#"{"kind": "Int", "value": 10}"#]).unwrap();
        let call = format!(r#"{{"kind": "Call", "inputs": ["max", "{ten}", "{ten}"]}}"#);
        let call = devon(&mut store, &["add-node", &call]).unwrap();

        let text = devon(&mut store, &["context", "max"]).unwrap();
        let full = store.name("max").unwrap().unwrap().hash;
        let head = format!("max: Fn(Int, Int) -> Int\nhash {full}\nreview open\n");
        let middle = format!(
            "## links\nmax IMPLEMENTS REQ-3 at {max}\n## examples\npass [\"7\", \"4\"] -> 7\n1 pass, 0 fail\n## used by\n{call} Call\n## body\n{max} Fn = max(a, b)\n"
        );
        assert!(text.starts_with(&(head.clone() + &middle)), "{text}");
        assert_eq!(text.lines().count(), 19, "the body has 8 lines: {text}");

        // A small budget cuts from the end, and says so.
        let tokens = |text: &str| {
            text.lines()
                .map(|line| line.len().div_ceil(4) + 1)
                .sum::<usize>()
        };
        for budget in [20, 40, 60, 80] {
            let text = devon(
                &mut store,
                &["context", "max", "--budget", &budget.to_string()],
            )
            .unwrap();
            assert!(tokens(&text) <= budget, "{budget}: {text}");
            assert!(text.starts_with("max: Fn(Int, Int) -> Int\n"), "{text}");
            assert!(
                text.ends_with(&format!(" lines cut to fit {budget} tokens")),
                "{text}"
            );
        }
        let text = error(&mut store, &["context", "max", "--budget", "5"]);
        assert_eq!(text, "5 tokens are too few for this node");
    }

    #[test]
    fn show_needs_a_stored_node() {
        let mut store = Memory::default();
        let gone = "ab".repeat(32);
        let text = error(&mut store, &["show", &gone]);
        assert_eq!(
            text,
            format!(r#""{gone}" is not a name or the start of a stored hash"#)
        );
        assert_eq!(
            error(&mut store, &["show", "max"]),
            r#""max" is not a name or the start of a stored hash"#
        );
    }
}
