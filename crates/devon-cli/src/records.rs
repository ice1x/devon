//! Examples and reviews: records about a node hash.
//!
//! An example is arguments -> result, in the text forms of their types.
//! A review is the status of one hash. A new hash has no review, so a
//! change always needs a new one.

use crate::params;
use devon_core::Hash;
use devon_eval::Value;
use devon_store::{NodeStore, RecordStore, Result};

const EXAMPLE: &str = "example";
const REVIEW: &str = "review";
const RESULT: &str = "result";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Example {
    pub function: Hash,
    pub args: Vec<String>,
    pub gives: String,
}

/// Save an example. The same arguments again replace the result.
pub fn save_example(store: &mut impl RecordStore, example: &Example) -> Result<()> {
    let key = format!(
        "{} {}",
        example.function,
        serde_json::to_string(&example.args)?
    );
    store.write(EXAMPLE, &key, vec![example.gives.clone()])
}

/// The examples of a hash, sorted by arguments.
pub fn examples(store: &impl RecordStore, function: Hash) -> Result<Vec<Example>> {
    let prefix = format!("{function} ");
    let mut found = vec![];
    for record in store.current(EXAMPLE)? {
        if let Some(args) = record.key.strip_prefix(&prefix) {
            let gives = record.fields.into_iter().next().unwrap_or_default();
            found.push(Example {
                function,
                args: serde_json::from_str(args)?,
                gives,
            });
        }
    }
    Ok(found)
}

/// Read the arguments of an example by the types of `function`.
pub fn arguments(store: &impl NodeStore, function: Hash, args: &[String]) -> Result<Vec<Value>> {
    let (program, types) = params(store, function)?;
    if types.len() != args.len() {
        return Err(format!("the arguments do not match the program type {program}").into());
    }
    let args = types
        .iter()
        .zip(args)
        .map(|(ty, text)| Value::parse(ty, text));
    Ok(args.collect::<std::result::Result<_, _>>()?)
}

/// One line about an example: `pass ["7", "4"] -> 7`, or `fail` and
/// what `run` gave instead.
pub fn line(example: &Example, got: Result<String>) -> (bool, String) {
    let Example { args, gives, .. } = example;
    match got {
        Ok(got) if got == *gives => (true, format!("pass {args:?} -> {gives}")),
        Ok(got) => (false, format!("fail {args:?} -> {gives}, got {got}")),
        Err(error) => (
            false,
            format!("fail {args:?} -> {gives}, got an error: {error}"),
        ),
    }
}

/// The key of the result of an example run on `function`, in the
/// interpreter or as code of a target.
fn result_key(target: Option<&str>, function: Hash, example: &Example) -> Result<String> {
    let Example { args, gives, .. } = example;
    let example = serde_json::to_string(&(example.function.to_string(), args, gives))?;
    let target = target.map_or(String::new(), |name| format!("{name} "));
    Ok(format!("{target}{function} {example}"))
}

/// The line kept for an example run on `function`, if it ran before.
pub fn kept(
    store: &impl RecordStore,
    target: Option<&str>,
    function: Hash,
    example: &Example,
) -> Result<Option<String>> {
    let last = store
        .versions(RESULT, &result_key(target, function, example)?)?
        .pop();
    Ok(last.and_then(|record| record.fields.into_iter().next()))
}

/// Keep the line of an example run on `function`. Code is pure, so the
/// same hashes always give the same line.
pub fn keep(
    store: &mut impl RecordStore,
    target: Option<&str>,
    function: Hash,
    example: &Example,
    line: &str,
) -> Result<()> {
    let key = result_key(target, function, example)?;
    store.write(RESULT, &key, vec![line.into()])
}

/// Set the review status of a hash.
pub fn set_review(
    store: &mut impl RecordStore,
    hash: Hash,
    status: &str,
    note: &str,
) -> Result<()> {
    store.write(REVIEW, &hash.to_string(), vec![status.into(), note.into()])
}

/// The review status of a hash and its note. No review is `open`.
pub fn review(store: &impl RecordStore, hash: Hash) -> Result<(String, String)> {
    let last = store.versions(REVIEW, &hash.to_string())?.pop();
    let mut fields = last
        .map(|record| record.fields)
        .unwrap_or_default()
        .into_iter();
    Ok((
        fields.next().unwrap_or("open".into()),
        fields.next().unwrap_or_default(),
    ))
}

const LINK: &str = "link";

/// A knowledge link: a name or a hash `IMPLEMENTS` a requirement, is
/// `DOCUMENTED_BY` a text or was `DECIDED_IN` a decision. It keeps the
/// hash it was made at, so it becomes stale when the name moves.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Link {
    pub subject: String,
    pub relation: String,
    pub target: String,
    pub at: Hash,
}

/// Save a link. The same link again moves it to the new hash.
pub fn save_link(store: &mut impl RecordStore, link: &Link) -> Result<()> {
    let key = serde_json::to_string(&[&link.subject, &link.relation, &link.target])?;
    store.write(LINK, &key, vec![link.at.to_string()])
}

/// Every link, sorted by subject, relation and target.
pub fn links(store: &impl RecordStore) -> Result<Vec<Link>> {
    let link = |record: devon_store::Record| {
        let [subject, relation, target]: [String; 3] = serde_json::from_str(&record.key)?;
        let at = record.fields.first().ok_or("a link has no hash")?.parse()?;
        Ok(Link {
            subject,
            relation,
            target,
            at,
        })
    };
    let mut links = store
        .current(LINK)?
        .into_iter()
        .map(link)
        .collect::<Result<Vec<_>>>()?;
    links.sort_by(|a, b| {
        (&a.subject, &a.relation, &a.target).cmp(&(&b.subject, &b.relation, &b.target))
    });
    Ok(links)
}
