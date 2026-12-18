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
