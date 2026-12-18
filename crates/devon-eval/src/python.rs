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
        Type::Fn(_) => return None,
        Type::Option(inner) => format!("(\"Option\", {})", self::ty(inner)?),
        Type::Result(ok, error) => format!("(\"Result\", {}, {})", self::ty(ok)?, self::ty(error)?),
        _ => format!("\"{ty}\""),
    })
}

/// A type that Python code gives and takes as it is, without a Devon
/// class around it. Only such types cross a Python binding.
fn plain(ty: &Type) -> bool {
    match ty {
        Type::Int | Type::Bool | Type::Text => true,
        Type::Option(inner) => plain(inner),
        Type::Result(ok, error) => plain(ok) && plain(error),
        _ => false,
    }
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
            Kind::Decimal(number) => format!("Dec({}, {})", number.units(), number.scale()),
            Kind::Date(date) => format!("Date({})", date.days()),
            Kind::DateTime(moment) => format!("DateTime({}, {})", moment.millis(), moment.offset()),
            Kind::Duration(duration) => format!("Duration({})", duration.0),
            Kind::Money(currency) => format!("\"{currency}\""),
            Kind::Round { places, mode } => format!("({places}, \"{mode}\")"),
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
            | Kind::Decimal(_)
            | Kind::Date(_)
            | Kind::DateTime(_)
            | Kind::Duration(_)
            | Kind::Money(_)
            | Kind::Round { .. }
            | Kind::Add
            | Kind::Mul
            | Kind::Less
            | Kind::Equal
            | Kind::Some
            | Kind::None(_)
            | Kind::Ok(_)
            | Kind::Err(_) => format!("T[{i}].strict({})", run(0)),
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
                let types = signature.params.iter().chain([&signature.result]);
                if !types.clone().all(plain) {
                    return Err(missing());
                }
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
    fn a_python_binding_takes_only_plain_types() {
        let mut g = Graph::default();
        let signature = Signature {
            params: vec![Type::Decimal],
            result: Type::Int,
        };
        let signature = g.add(Kind::Signature(signature), &[]);
        let (package, version, symbol) = ("pypi".into(), "1".into(), "f".into());
        let external = External {
            package,
            version,
            symbol,
            lock: [0; 32],
        };
        let external = g.add(Kind::External(Box::new(external)), &[signature]);
        let error = python_program(&|hash| g.0.node(hash), external, &|_| None).unwrap_err();
        let end = ": the python target does not have this node yet";
        assert_eq!(error.to_string(), format!("External {external:?}{end}"));
    }

    /// Run the Python runtime on cases and give one line for each.
    fn python(cases: &[Vec<String>]) -> Vec<String> {
        use std::io::Write;
        let harness = r#"
import json
for op, *args in json.loads(sys.stdin.read()):
    if op == "add":
        a, b = Dec.parse(args[0]), Dec.parse(args[1])
        out = a.add(b)
    elif op == "mul":
        a, b = Dec.parse(args[0]), Dec.parse(args[1])
        out = a.mul(b)
    elif op == "less":
        out = "true" if less(Dec.parse(args[0]), Dec.parse(args[1])) else "false"
    elif op == "round":
        out = Dec.parse(args[0]).round(int(args[1]), args[2])
    elif op == "plus":
        out = DateTime.parse(args[0]).plus(Duration.parse(args[1]))
    else:
        kind = {"decimal": Dec, "date": Date, "datetime": DateTime, "duration": Duration}[op]
        out = kind.parse(args[0]) if args[0].isascii() else None
    print("none" if out is None else out)
"#;
        let mut child = std::process::Command::new("python3")
            .args(["-c", &format!("{RUNTIME}\n{harness}")])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("python3 is needed for this test");
        let input = format!("{:?}", cases).replace("], [", "],[");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn python_gives_the_same_business_values_as_rust() {
        use devon_core::{DateTime, Duration, Rounding};
        use std::str::FromStr;
        let show = |value: Option<String>| value.unwrap_or("none".into());
        let case = |parts: &[&str]| {
            parts
                .iter()
                .map(|part| part.to_string())
                .collect::<Vec<_>>()
        };
        let (mut cases, mut want) = (vec![], vec![]);

        let numbers = [
            "0",
            "1",
            "-1",
            "0.5",
            "-0.5",
            "2.5",
            "-2.5",
            "1.005",
            "-1.005",
            "12.3400",
            "0.0001",
            "99999999999999999999999999999999999999",
            "170141183460469231731687303715884105727",
            "-170141183460469231731687303715884105728",
            "0.00000000000000000000000000000000000001",
            "1e3",
            ".5",
            "5.",
            "-",
            "",
            "+1",
            "1٣",
        ];
        let good: Vec<_> = numbers
            .iter()
            .filter(|text| Decimal::from_str(text).is_ok())
            .collect();
        for text in numbers {
            cases.push(case(&["decimal", text]));
            want.push(show(Decimal::from_str(text).ok().map(|n| n.to_string())));
        }
        for (a, b) in good.iter().flat_map(|a| good.iter().map(move |b| (a, b))) {
            let (x, y) = (Decimal::from_str(a).unwrap(), Decimal::from_str(b).unwrap());
            cases.push(case(&["add", a, b]));
            want.push(show(x.checked_add(y).map(|n| n.to_string())));
            cases.push(case(&["mul", a, b]));
            want.push(show(x.checked_mul(y).map(|n| n.to_string())));
            cases.push(case(&["less", a, b]));
            want.push((x < y).to_string());
        }
        for text in &good {
            for (mode, name) in Rounding::ALL {
                for places in 0..4u8 {
                    cases.push(case(&["round", text, &places.to_string(), name]));
                    want.push(
                        Decimal::from_str(text)
                            .unwrap()
                            .round(places, mode)
                            .to_string(),
                    );
                }
            }
        }

        let dates = [
            "2026-12-18",
            "0001-01-01",
            "9999-12-31",
            "2024-02-29",
            "2023-02-29",
            "10000-01-01",
            "2026-1-18",
            "2026-12-18x",
            "0000-12-31",
        ];
        for text in dates {
            cases.push(case(&["date", text]));
            want.push(show(
                devon_core::Date::from_str(text).ok().map(|d| d.to_string()),
            ));
        }
        let moments = [
            "2026-12-18T09:30:00+03:00",
            "2026-12-18T09:30:00Z",
            "2026-12-18T09:30:00.250-05:30",
            "2026-12-18T09:30:00+24:00",
            "2026-12-18T09:30:00+23:59",
            "0001-01-01T00:00:00+00:01",
            "0001-01-01T00:00:00-00:01",
            "9999-12-31T23:59:59.999-23:59",
            "2026-12-18T24:00:00Z",
            "2026-12-18T09:30:00",
            "2026-12-18T09:30:00+0300",
            "2026-12-18T09:30:00.5Z",
        ];
        let durations = [
            "90s",
            "0.25s",
            "-3600s",
            "0.0005s",
            "1s5",
            "9223372036854775.807s",
            "9223372036854775.808s",
            "-86400000000s",
        ];
        for text in moments {
            cases.push(case(&["datetime", text]));
            want.push(show(DateTime::from_str(text).ok().map(|d| d.to_string())));
        }
        for text in durations {
            cases.push(case(&["duration", text]));
            want.push(show(Duration::from_str(text).ok().map(|d| d.to_string())));
        }
        for moment in moments
            .iter()
            .filter_map(|text| DateTime::from_str(text).ok())
        {
            for duration in durations
                .iter()
                .filter_map(|text| Duration::from_str(text).ok())
            {
                cases.push(case(&["plus", &moment.to_string(), &duration.to_string()]));
                want.push(show(moment.plus(duration).map(|d| d.to_string())));
            }
        }

        let got = python(&cases);
        assert_eq!(got.len(), cases.len());
        for ((case, want), got) in cases.iter().zip(&want).zip(&got) {
            assert_eq!(got, want, "{case:?}");
        }
        assert!(cases.len() > 800, "{}", cases.len());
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
