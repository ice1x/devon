//! The Python target: Python code made from the graph.
//!
//! The source is one file: the runtime (`runtime.py`), a table of the
//! nodes and one function for each node. It needs only Python.

use crate::compiled::{Keep, Step, plan};
use crate::{EvalError, Fault};
use devon_core::{Hash, Kind, Lookup, Node, Route, Type};
use std::fmt::Write;

/// The name of this target in a binding.
pub const PYTHON: &str = "python";

const RUNTIME: &str = include_str!("runtime.py");

/// Gives the Python function, `module:name`, that an external node is
/// bound to.
pub type Bound<'a> = &'a dyn Fn(Hash) -> Option<String>;

/// Any text as a Python expression.
fn text(text: &str) -> String {
    let hex: String = text.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("bytes.fromhex(\"{hex}\").decode()")
}

/// A type as a Python value, if this target has it.
fn ty(ty: &Type) -> Option<String> {
    Some(match ty {
        Type::Int | Type::Bool | Type::Text => format!("\"{ty}\""),
        Type::Option(inner) => format!("(\"Option\", {})", self::ty(inner)?),
        Type::Result(ok, error) => format!("(\"Result\", {}, {})", self::ty(ok)?, self::ty(error)?),
        _ => return None,
    })
}

fn list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

/// The types of the parameters of a program, as a Python list.
fn params(program: &Type) -> Option<String> {
    let params = match program {
        Type::Fn(signature) => &signature.params[..],
        _ => &[],
    };
    Some(list(
        params
            .iter()
            .map(ty)
            .collect::<Option<Vec<_>>>()?
            .into_iter(),
    ))
}

/// The runtime, the table and the functions of some programs. Also
/// gives the function name and the parameter types of each program.
fn code(
    get: Lookup,
    programs: &[Hash],
    bound: Bound,
) -> Result<(String, Vec<(String, String)>), EvalError> {
    let fail = |hash, node: &Node, fault| {
        let kind = node.kind.name();
        EvalError::Node { hash, kind, fault }
    };
    let (steps, roots) = plan(get, programs)?;
    let (mut table, mut functions) = (String::new(), String::new());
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
        let missing = || fail(*hash, node, Fault::Target(PYTHON));
        let data = match &node.kind {
            Kind::Int(number) => number.to_string(),
            Kind::Text(value) => text(value),
            Kind::Param { depth, index, ty } => {
                self::ty(ty).ok_or_else(missing)?;
                format!("({depth}, {index})")
            }
            _ => "None".into(),
        };
        writeln!(
            table,
            "    Site(\"{}\", \"{hash:?}\", {data}),",
            node.kind.name()
        )
        .unwrap();
        let run = |from: usize| list(inputs[from..].iter().map(|input| format!("n{input}(e)")));
        let body = match &node.kind {
            Kind::Int(_)
            | Kind::Text(_)
            | Kind::Add
            | Kind::Mul
            | Kind::Less
            | Kind::Equal
            | Kind::Some
            | Kind::None(_)
            | Kind::Ok(_)
            | Kind::Err(_) => format!("T[{i}].strict({})", run(0)),
            Kind::Decimal(_)
            | Kind::Date(_)
            | Kind::DateTime(_)
            | Kind::Duration(_)
            | Kind::Money(_)
            | Kind::Round { .. } => return Err(missing()),
            Kind::If => {
                let (truth, yes, no) = (inputs[0], inputs[1], inputs[2]);
                format!("n{yes}(e) if T[{i}].truth(n{truth}(e)) else n{no}(e)")
            }
            Kind::Match => {
                let (value, first, second) = (inputs[0], inputs[1], inputs[2]);
                format!("T[{i}].pick(n{value}(e), lambda: n{first}(e), lambda: n{second}(e))")
            }
            Kind::Fn => format!("T[{i}].function(n{}, e)", inputs[0]),
            Kind::Param { .. } => format!("T[{i}].param(e)"),
            Kind::Call => format!("T[{i}].call(n{}(e), {})", inputs[0], run(1)),
            Kind::Loop => format!(
                "T[{i}].repeat(n{}(e), n{}(e), n{}(e))",
                inputs[0], inputs[1], inputs[2]
            ),
            Kind::External(_) => {
                let signature = node.inputs.first().map(|input| get(*input));
                let Some(Ok(Some(Kind::Signature(signature)))) =
                    signature.map(|node| node.map(|node| node.map(|node| node.kind)))
                else {
                    return Err(fail(*hash, node, Fault::Unchecked));
                };
                params(&Type::Fn(signature.clone().into())).ok_or_else(missing)?;
                let result = ty(&signature.result).ok_or_else(missing)?;
                match bound(*hash) {
                    Some(function) => format!("T[{i}].bound({}, {result})", text(&function)),
                    None => format!("T[{i}].unbound()"),
                }
            }
            Kind::Signature(_) | Kind::Binding { .. } | Kind::Route(_) => {
                return Err(fail(*hash, node, Fault::Unchecked));
            }
        };
        let body = match keep {
            Keep::No => body,
            Keep::Run => format!("T[{i}].once(lambda: {body})"),
            Keep::Frame(depth) => format!("T[{i}].framed(e, {depth}, lambda: {body})"),
        };
        writeln!(
            functions,
            "\n# {} {hash}\ndef n{i}(e):\n    return {body}\n",
            node.kind.name()
        )
        .unwrap();
    }
    let root = |(program, (number, ty)): (&Hash, &(usize, Type))| {
        let missing = || fail(*program, &steps[*number].node, Fault::Target(PYTHON));
        Ok((format!("n{number}"), params(ty).ok_or_else(missing)?))
    };
    let roots = programs
        .iter()
        .zip(&roots)
        .map(root)
        .collect::<Result<_, _>>()?;
    Ok((format!("{RUNTIME}\n\nT = [\n{table}]\n{functions}"), roots))
}

/// The Python source of a program. Run it with `python3 file args`.
pub fn python_program(get: Lookup, program: Hash, bound: Bound) -> Result<String, EvalError> {
    let (code, roots) = code(get, &[program], bound)?;
    let (name, params) = &roots[0];
    Ok(format!(
        "{code}\n\nif __name__ == \"__main__\":\n    start({params}, {name})\n"
    ))
}

/// The Python source of a web app: the routes and their handlers.
/// `app` in it is a WSGI app; `python3 file port` serves it.
pub fn python_app(
    get: Lookup,
    routes: &[(Route, Hash)],
    bound: Bound,
) -> Result<String, EvalError> {
    let handlers: Vec<_> = routes.iter().map(|(_, handler)| *handler).collect();
    let (mut code, roots) = code(get, &handlers, bound)?;
    code += "\n\nROUTES = [\n";
    for ((route, _), (name, params)) in routes.iter().zip(&roots) {
        let (method, path) = (text(&route.method), text(&route.path));
        let keys = list(route.query.iter().map(|key| text(key)));
        let body = if route.body { "True" } else { "False" };
        writeln!(
            code,
            "    ({method}, {path}, {keys}, {body}, {name}, {params}),"
        )
        .unwrap();
    }
    Ok(code + "]\n\nif __name__ == \"__main__\":\n    serve(int(sys.argv[1]))\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Graph;
    use devon_core::{Decimal, External, Signature};
    use devon_store::NodeStore;

    /// The lines of generated code after the runtime.
    fn lines(source: &str) -> Vec<&str> {
        let code = source
            .strip_prefix(RUNTIME)
            .expect("the source starts with the runtime");
        code.lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect()
    }

    #[test]
    fn a_program_is_a_table_and_one_function_for_each_node() {
        let mut g = Graph::default();
        let x = g.param(0, 0);
        let sum = g.add(Kind::Add, &[x, x]);
        let twice = g.function(1, Type::Int, sum);
        let seven = g.int(7);
        let call = g.add(Kind::Call, &[twice, seven]);
        let word = g.add(Kind::Text("é\"".into()), &[]);
        let less = g.add(Kind::Less, &[call, seven]);
        let pick = g.add(Kind::If, &[less, word, word]);

        let source = python_program(&|hash| g.0.node(hash), pick, &|_| None).unwrap();
        let short = |hash: Hash| format!("{hash:?}");
        let want = [
            "T = [".to_string(),
            format!("    Site(\"Param\", \"{}\", (0, 0)),", short(x)),
            format!("    Site(\"Add\", \"{}\", None),", short(sum)),
            format!("    Site(\"Fn\", \"{}\", None),", short(twice)),
            format!("    Site(\"Int\", \"{}\", 7),", short(seven)),
            format!("    Site(\"Call\", \"{}\", None),", short(call)),
            format!("    Site(\"Less\", \"{}\", None),", short(less)),
            format!(
                "    Site(\"Text\", \"{}\", bytes.fromhex(\"c3a922\").decode()),",
                short(word)
            ),
            format!("    Site(\"If\", \"{}\", None),", short(pick)),
            "]".into(),
            "def n0(e):".into(),
            "    return T[0].param(e)".into(),
            "def n1(e):".into(),
            "    return T[1].strict([n0(e), n0(e)])".into(),
            "def n2(e):".into(),
            "    return T[2].function(n1, e)".into(),
            "def n3(e):".into(),
            "    return T[3].strict([])".into(),
            "def n4(e):".into(),
            "    return T[4].once(lambda: T[4].call(n2(e), [n3(e)]))".into(),
            "def n5(e):".into(),
            "    return T[5].once(lambda: T[5].strict([n4(e), n3(e)]))".into(),
            "def n6(e):".into(),
            "    return T[6].strict([])".into(),
            "def n7(e):".into(),
            "    return T[7].once(lambda: n6(e) if T[7].truth(n5(e)) else n6(e))".into(),
            "if __name__ == \"__main__\":".into(),
            "    start([], n7)".into(),
        ];
        assert_eq!(lines(&source), want);

        // A function as a program: `start` gets the types of its parameters.
        let source = python_program(&|hash| g.0.node(hash), twice, &|_| None).unwrap();
        assert_eq!(lines(&source).last(), Some(&"    start([\"Int\"], n2)"));
    }

    #[test]
    fn an_external_node_has_its_python_function_and_result_type() {
        let mut g = Graph::default();
        let result = Type::result(Type::option(Type::Int), Type::Text);
        let signature = Signature {
            params: vec![Type::Text, Type::Bool],
            result,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let (package, version, symbol) = ("pypi".into(), "1".into(), "find".into());
        let external = External {
            package,
            version,
            symbol,
            lock: [0; 32],
        };
        let external = g.add(Kind::External(Box::new(external)), &[signature]);

        let source =
            |bound: Bound| python_program(&|hash| g.0.node(hash), external, bound).unwrap();
        let unbound = source(&|_| None);
        let unbound = lines(&unbound);
        let want = [
            "    return T[0].unbound()",
            "if __name__ == \"__main__\":",
            "    start([\"Text\", \"Bool\"], n0)",
        ];
        assert_eq!(unbound[unbound.len() - 3..], want);
        let bound = source(&|_| Some("re:match".into()));
        let name = "bytes.fromhex(\"72653a6d61746368\").decode()";
        let ty = "(\"Result\", (\"Option\", \"Int\"), \"Text\")";
        assert!(
            bound.contains(&format!("    return T[0].bound({name}, {ty})\n")),
            "{bound}"
        );
    }

    #[test]
    fn what_python_does_not_have_yet_is_a_clear_error() {
        let mut g = Graph::default();
        let error = |g: &Graph, hash| {
            python_program(&|hash| g.0.node(hash), hash, &|_| None)
                .unwrap_err()
                .to_string()
        };
        let end = ": the python target does not have this node yet";
        let rate = g.add(Kind::Decimal(Decimal::new(15, 1).unwrap()), &[]);
        assert_eq!(error(&g, rate), format!("Decimal {rate:?}{end}"));
        let (depth, index, ty) = (0, 0, Type::Money);
        let price = g.add(Kind::Param { depth, index, ty }, &[]);
        let signature = Signature {
            params: vec![Type::Money],
            result: Type::Money,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let same = g.add(Kind::Fn, &[signature, price]);
        assert_eq!(error(&g, same), format!("Param {price:?}{end}"));
        // The parameter is not read, but the program still takes it.
        let one = g.int(1);
        let signature = Signature {
            params: vec![Type::Date],
            result: Type::Int,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let unused = g.add(Kind::Fn, &[signature, one]);
        assert_eq!(error(&g, unused), format!("Fn {unused:?}{end}"));
        assert!(
            error(&g, price).contains("parameter"),
            "only a checked program gets code"
        );
    }

    #[test]
    fn a_web_app_has_the_route_table() {
        let mut g = Graph::default();
        let x = g.param(0, 0);
        let same = g.function(1, Type::Int, x);
        let seven = g.int(7);
        let seven = g.function(0, Type::Int, seven);
        let route = |method: &str, path: &str, query: &[&str], body| {
            let query = query.iter().map(|key| key.to_string()).collect();
            Route {
                method: method.into(),
                path: path.into(),
                query,
                body,
            }
        };
        let routes = [
            (route("GET", "/{}", &[], false), same),
            (route("P", "/", &["a"], true), seven),
            (route("GET", "/b/{}", &[], false), same),
        ];
        let source = python_app(&|hash| g.0.node(hash), &routes, &|_| None).unwrap();
        let all = lines(&source);
        let hex = |text: &str| super::text(text);
        let want = [
            "ROUTES = [".to_string(),
            format!(
                "    ({}, {}, [], False, n1, [\"Int\"]),",
                hex("GET"),
                hex("/{}")
            ),
            format!(
                "    ({}, {}, [{}], True, n3, []),",
                hex("P"),
                hex("/"),
                hex("a")
            ),
            format!(
                "    ({}, {}, [], False, n1, [\"Int\"]),",
                hex("GET"),
                hex("/b/{}")
            ),
            "]".into(),
            "if __name__ == \"__main__\":".into(),
            "    serve(int(sys.argv[1]))".into(),
        ];
        assert_eq!(all[all.len() - want.len()..], want);
        assert_eq!(
            source.matches("\ndef n").count(),
            4,
            "a shared handler has its code once"
        );
    }
}
