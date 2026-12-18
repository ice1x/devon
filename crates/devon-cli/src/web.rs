//! The web adapter: a thin shell around pure handler nodes.
//!
//! request -> route -> typed values -> handler -> response. The route
//! table is the `Route` nodes that have a name starting with `route/`.

use crate::{execute, params};
use devon_core::{Hash, Kind, Route};
use devon_eval::Value;
use devon_store::{NameStore, NodeStore, Result};
use std::io::Write;

/// The start of the name of an active route.
pub const PREFIX: &str = "route/";

#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

fn reply(status: u16, body: impl ToString) -> Reply {
    let body = body.to_string();
    Reply { status, body }
}

/// Answer one request. An error of the program is a 500.
pub fn respond<S: NodeStore + NameStore>(
    store: &S,
    method: &str,
    target: &str,
    body: &str,
) -> Reply {
    handle(store, method, target, body).unwrap_or_else(|error| reply(500, error))
}

/// The route table: each route with a `route/` name, and its handler.
pub fn routes<S: NodeStore + NameStore>(store: &S) -> Result<Vec<(Route, Hash)>> {
    let mut routes = vec![];
    for name in store
        .names()?
        .iter()
        .filter(|name| name.name.starts_with(PREFIX))
    {
        if let Some(node) = store.node(name.hash)?
            && let (Kind::Route(route), [handler]) = (node.kind, &node.inputs[..])
        {
            routes.push((*route, *handler));
        }
    }
    Ok(routes)
}

fn handle<S: NodeStore + NameStore>(
    store: &S,
    method: &str,
    target: &str,
    body: &str,
) -> Result<Reply> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    for (route, handler) in routes(store)? {
        let values = matched(&route.path, path).filter(|_| route.method == method);
        let Some(mut values) = values else {
            continue;
        };
        for key in &route.query {
            match query_value(query, key) {
                Some(value) => values.push(value),
                None => return Ok(reply(400, format!("the query value \"{key}\" is missing"))),
            }
        }
        values.extend(route.body.then(|| body.to_owned()));
        // The signature of the handler says how to read each value.
        let (_, types) = params(store, handler)?;
        let args = types
            .iter()
            .zip(&values)
            .map(|(ty, text)| Value::parse(ty, text));
        return Ok(match args.collect::<std::result::Result<_, _>>() {
            Ok(args) => answer(execute(store, handler, args)?),
            Err(error) => reply(400, error),
        });
    }
    Ok(reply(404, format!("no route for {method} {path}")))
}

/// The result of a handler as a response. Nothing is a 404; an error
/// value is a 400.
fn answer(value: Value) -> Reply {
    match value {
        Value::Option(None) => reply(404, "not found"),
        Value::Option(Some(value)) | Value::Result(Ok(value)) => reply(200, value),
        Value::Result(Err(error)) => reply(400, error),
        value => reply(200, value),
    }
}

/// The values of the `{}` parts, if the path fits the pattern.
fn matched(pattern: &str, path: &str) -> Option<Vec<String>> {
    let (want, got) = (pattern.split('/'), path.split('/'));
    let mut values = vec![];
    for (want, got) in want.clone().zip(got.clone()) {
        match want {
            "{}" if !got.is_empty() => values.push(decode(got)),
            _ if want == got => {}
            _ => return None,
        }
    }
    (want.count() == got.count()).then_some(values)
}

fn query_value(query: &str, key: &str) -> Option<String> {
    let pairs = query
        .split('&')
        .map(|pair| pair.split_once('=').unwrap_or((pair, "")));
    let found = pairs.into_iter().find(|(name, _)| decode(name) == key);
    found.map(|(_, value)| decode(&value.replace('+', " ")))
}

/// Turn `%41` back into `A`.
fn decode(text: &str) -> String {
    let (bytes, mut out, mut at) = (text.as_bytes(), vec![], 0);
    while at < bytes.len() {
        let hex = text.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => (out.push(byte), at += 3),
            None => (out.push(bytes[at]), at += 1),
        };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Serve requests until the process is stopped.
pub fn serve<S: NodeStore + NameStore>(store: &S, port: u16) -> Result<()> {
    let server = tiny_http::Server::http(("127.0.0.1", port))?;
    println!("listening on http://{}", server.server_addr());
    std::io::stdout().flush()?;
    for mut request in server.incoming_requests() {
        let mut body = String::new();
        request.as_reader().read_to_string(&mut body)?;
        let answer = respond(store, request.method().as_str(), request.url(), &body);
        let response = tiny_http::Response::from_string(answer.body);
        request.respond(response.with_status_code(answer.status))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_fits_a_pattern_by_its_parts() {
        let values = |pattern, path| matched(pattern, path);
        assert_eq!(values("/", "/"), Some(vec![]));
        assert_eq!(
            values("/add/{}/{}", "/add/2/3"),
            Some(vec!["2".into(), "3".into()])
        );
        assert_eq!(
            values("/hi/{}", "/hi/%D0%BC%D0%B8%D1%80%20a+b"),
            Some(vec!["мир a+b".into()])
        );
        for (pattern, path) in [
            ("/add/{}", "/add"),
            ("/add/{}", "/add/"),
            ("/add/{}", "/add/1/2"),
            ("/add/{}", "/sub/1"),
            ("/a", "/a/"),
        ] {
            assert_eq!(values(pattern, path), None, "{pattern} {path}");
        }
    }

    #[test]
    fn query_values_are_found_by_key() {
        let query = "rate=1.2&note=a+b%21&flag&%6Bey=v";
        let cases = [
            ("rate", Some("1.2")),
            ("note", Some("a b!")),
            ("flag", Some("")),
            ("key", Some("v")),
            ("none", None),
        ];
        for (key, want) in cases {
            assert_eq!(query_value(query, key).as_deref(), want, "{key}");
        }
        assert_eq!(decode("100%"), "100%");
        assert_eq!(decode("%zz%4"), "%zz%4");
    }
}
