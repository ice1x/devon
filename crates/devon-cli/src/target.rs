//! Targets as data: a target language is a folder, not code in Devon.
//!
//! The folder has `target.txt` and a runtime file. `target.txt` is a
//! list of templates: a line `== key` starts one, and it goes to the
//! next such line. Devon fills in each `{word}` it knows. Every target
//! gets the same plan: one function for each node, results kept in the
//! same places (`devon_eval::compiled::plan`). See `targets/python`.
//!
//! A bound function is `path:symbol`. The runtime may hold `{imports}`:
//! the `import` template for each package of a bound function goes
//! there, each on a new line, and `code bound` gets its short name as
//! `{package}`. A function with no path gets the `global` template.
//! A typed target also gets `{takes}` and `{gives}`, from the `take`,
//! `from <Type>` and `to <Type>` templates (see `targets/unison`).

use devon_core::{Hash, Kind, Lookup, Node, Route, Type};
use devon_eval::compiled::{Keep, Step, plan};
use devon_eval::{EvalError, Fault};
use devon_store::Result;
use std::collections::HashMap;
use std::path::Path;

/// Targets that come with Devon: the name, `target.txt`, the runtime.
const BUILT_IN: [(&str, &str, &str); 11] = [
    (
        "c",
        include_str!("../../../targets/c/target.txt"),
        include_str!("../../../targets/c/runtime.c"),
    ),
    (
        "cpp",
        include_str!("../../../targets/cpp/target.txt"),
        include_str!("../../../targets/cpp/runtime.cpp"),
    ),
    (
        "csharp",
        include_str!("../../../targets/csharp/target.txt"),
        include_str!("../../../targets/csharp/runtime.cs"),
    ),
    (
        "go",
        include_str!("../../../targets/go/target.txt"),
        include_str!("../../../targets/go/runtime.go"),
    ),
    (
        "haskell",
        include_str!("../../../targets/haskell/target.txt"),
        include_str!("../../../targets/haskell/runtime.hs"),
    ),
    (
        "java",
        include_str!("../../../targets/java/target.txt"),
        include_str!("../../../targets/java/runtime.java"),
    ),
    (
        "python",
        include_str!("../../../targets/python/target.txt"),
        include_str!("../../../targets/python/runtime.py"),
    ),
    (
        "scala",
        include_str!("../../../targets/scala/target.txt"),
        include_str!("../../../targets/scala/runtime.scala"),
    ),
    (
        "typescript",
        include_str!("../../../targets/typescript/target.txt"),
        include_str!("../../../targets/typescript/runtime.ts"),
    ),
    (
        "unison",
        include_str!("../../../targets/unison/target.txt"),
        include_str!("../../../targets/unison/runtime.u"),
    ),
    (
        "zig",
        include_str!("../../../targets/zig/target.txt"),
        include_str!("../../../targets/zig/runtime.zig"),
    ),
];

/// Gives the function that an external node is bound to in this target.
pub type Bound<'a> = &'a dyn Fn(Hash) -> Option<String>;

pub struct Target {
    pub name: String,
    templates: HashMap<String, String>,
    runtime: String,
}

/// Fill in `{word}` from `values`, in one pass. Any other `{` stays.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let (mut out, mut rest) = (String::new(), template);
    while let Some(start) = rest.find('{') {
        out += &rest[..start];
        rest = &rest[start..];
        let word = rest[1..].find('}').map(|end| &rest[1..=end]);
        match values.iter().find(|(key, _)| Some(*key) == word) {
            Some((key, value)) => (out += value, rest = &rest[key.len() + 2..]),
            None => (out.push('{'), rest = &rest[1..]),
        };
    }
    out + rest
}

fn hex(text: &str) -> String {
    text.bytes().map(|byte| format!("{byte:02x}")).collect()
}

impl Target {
    /// Read the templates of a target. The text before the first key is
    /// a comment.
    pub fn new(
        name: &str,
        text: &str,
        runtime: impl FnOnce(&str) -> Result<String>,
    ) -> Result<Self> {
        let mut templates = HashMap::new();
        for part in text.split("\n== ").skip(1) {
            let (key, template) = part.split_once('\n').unwrap_or((part, ""));
            let template = template.strip_suffix('\n').unwrap_or(template);
            templates.insert(key.trim().to_owned(), template.to_owned());
        }
        let file = templates
            .get("runtime")
            .ok_or("a target needs a runtime file")?;
        let runtime = runtime(file)?;
        Ok(Self {
            name: name.into(),
            templates,
            runtime,
        })
    }

    /// The target in `folder/<name>`, or a built-in one. A folder wins,
    /// so a built-in target can be copied there and changed.
    pub fn load(folder: &Path, name: &str) -> Result<Self> {
        let folder = folder.join(name);
        if let Ok(text) = std::fs::read_to_string(folder.join("target.txt")) {
            return Self::new(name, &text, |file| {
                Ok(std::fs::read_to_string(folder.join(file.trim()))?)
            });
        }
        let Some((_, text, runtime)) = BUILT_IN.iter().find(|(built_in, ..)| *built_in == name)
        else {
            let known = names(folder.parent().unwrap_or(&folder)).join(", ");
            return Err(format!("no target \"{name}\"; there are: rust, {known}").into());
        };
        Self::new(name, text, |_| Ok(runtime.to_string()))
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.templates.get(key).map(String::as_str)
    }

    fn need(&self, key: &str) -> Result<&str> {
        let error = || format!("the {} target has no template \"{key}\"", self.name);
        Ok(self.get(key).ok_or_else(error)?)
    }

    fn text(&self, text: &str) -> Result<String> {
        Ok(fill(self.need("text")?, &[("hex", &hex(text))]))
    }

    fn list(&self, items: impl IntoIterator<Item = String>) -> Result<String> {
        let items = items.into_iter().collect::<Vec<_>>().join(", ");
        Ok(fill(self.need("list")?, &[("items", &items)]))
    }

    /// A type as a value of the target, if it has the type.
    fn ty(&self, ty: &Type) -> Option<String> {
        self.shape("type", ty)
    }

    /// The `<key> <type>` template of a type, with the types inside it.
    fn shape(&self, key: &str, ty: &Type) -> Option<String> {
        let (base, inner) = match ty {
            Type::Fn(_) => return None,
            Type::Option(inner) => ("Option".into(), vec![self.shape(key, inner)?]),
            Type::List(inner) => ("List".into(), vec![self.shape(key, inner)?]),
            Type::Tuple(items) => {
                let items = items.iter().map(|item| self.shape(key, item));
                ("Tuple".into(), items.collect::<Option<_>>()?)
            }
            Type::Result(ok, error) => (
                "Result".into(),
                vec![self.shape(key, ok)?, self.shape(key, error)?],
            ),
            Type::Map(k, v) => ("Map".into(), vec![self.shape(key, k)?, self.shape(key, v)?]),
            Type::Enum(cases) => {
                let cases = cases.iter().map(|case| self.shape(key, case));
                ("Enum".into(), cases.collect::<Option<_>>()?)
            }
            ty => (ty.to_string(), vec![]),
        };
        let template = self.get(&format!("{key} {base}"))?;
        let at = |at: usize| inner.get(at).map_or("", String::as_str);
        let items = inner.join(", ");
        Some(fill(
            template,
            &[("0", at(0)), ("1", at(1)), ("items", &items)],
        ))
    }

    /// A type that a binding of this target can give and take.
    fn plain(&self, ty: &Type) -> bool {
        let plain = self.get("plain").unwrap_or_default();
        match ty {
            Type::Fn(_) => false,
            Type::Option(inner) => plain.contains("Option") && self.plain(inner),
            Type::Result(ok, error) => {
                plain.contains("Result") && self.plain(ok) && self.plain(error)
            }
            ty => plain.split_whitespace().any(|name| name == ty.to_string()),
        }
    }

    fn params(&self, program: &Type) -> Option<Vec<String>> {
        match program {
            Type::Fn(signature) => signature.params.iter().map(|ty| self.ty(ty)).collect(),
            _ => Some(vec![]),
        }
    }

    /// The runtime, the table and the functions of some programs, with
    /// `main` at the end. `main` gets each program's name and the list
    /// of its parameter types.
    fn file(
        &self,
        get: Lookup,
        programs: &[Hash],
        bound: Bound,
        main: impl FnOnce(&[(String, String)]) -> Result<String>,
    ) -> Result<String> {
        let (steps, roots) = plan(get, programs)?;
        let missing = |hash, node: &Node| {
            let (kind, fault) = (node.kind.name(), Fault::Target(self.name.clone()));
            EvalError::Node { hash, kind, fault }
        };
        let name = |i: usize| fill(self.get("name").unwrap_or("n{i}"), &[("i", &i.to_string())]);
        let (mut sites, mut functions) = (String::new(), String::new());
        let (mut imports, mut packages) = (String::new(), Vec::<String>::new());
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
            let data = self.data(&node.kind)?.ok_or_else(|| missing(*hash, node))?;
            let (index, kind, short) = (i.to_string(), node.kind.name(), format!("{hash:?}"));
            let site = [
                ("i", &*index),
                ("kind", kind),
                ("hash", &short),
                ("data", &data),
            ];
            sites += &(fill(self.need("site")?, &site) + "\n");

            let call = self.need("call")?;
            let calls = |from: usize| {
                let inputs = inputs.get(from..).unwrap_or_default().iter();
                self.list(inputs.map(|at| fill(call, &[("name", &name(*at))])))
            };
            let input = |at: usize| inputs.get(at).map(|input| name(*input)).unwrap_or_default();
            let code = match &node.kind {
                Kind::Fn
                | Kind::Param { .. }
                | Kind::Recur { .. }
                | Kind::If
                | Kind::And
                | Kind::Or
                | Kind::Match
                | Kind::Call
                | Kind::Loop
                | Kind::Fold
                | Kind::Switch => {
                    format!("code {kind}")
                }
                Kind::External(_) => {
                    let signature = node.inputs.first().map(|input| get(*input));
                    let Some(Ok(Some(Kind::Signature(signature)))) =
                        signature.map(|node| node.map(|node| node.map(|node| node.kind)))
                    else {
                        return Err(EvalError::Node {
                            hash: *hash,
                            kind,
                            fault: Fault::Unchecked,
                        }
                        .into());
                    };
                    let types = signature.params.iter().chain([&signature.result]);
                    let result = self
                        .ty(&signature.result)
                        .filter(|_| types.clone().all(|ty| self.plain(ty)));
                    let result = result.ok_or_else(|| missing(*hash, node))?;
                    let function = bound(*hash);
                    let code = if function.is_some() {
                        "code bound"
                    } else {
                        "code unbound"
                    };
                    let template = self.get(code).ok_or_else(|| missing(*hash, node))?;
                    // `path:symbol`: the package gets a short name, imported once.
                    let function = function.unwrap_or_default();
                    let (path, symbol) = function.rsplit_once(':').unwrap_or(("", &function));
                    let at = packages.iter().position(|known| known == path);
                    let package = match path {
                        "" => self.get("global").unwrap_or_default().to_owned(),
                        _ => format!("b{}", at.unwrap_or(packages.len())),
                    };
                    if at.is_none() && !path.is_empty() {
                        let values = [("package", &*package), ("path", path)];
                        imports += "\n";
                        imports += &fill(self.get("import").unwrap_or_default(), &values);
                        packages.push(path.to_owned());
                    }
                    // A typed target needs code to take each argument and give the result.
                    let mut takes = String::new();
                    for (at, ty) in signature.params.iter().enumerate() {
                        let from = self.shape("from", ty).unwrap_or_default();
                        let take = self.get("take").unwrap_or_default();
                        takes += &fill(take, &[("at", &at.to_string()), ("from", &from)]);
                    }
                    let gives = self.shape("to", &signature.result).unwrap_or_default();
                    let values = [
                        ("i", &*index),
                        ("kind", kind),
                        ("hash", &short),
                        ("takes", &takes),
                        ("gives", &gives),
                        ("function", &self.text(&function)?),
                        ("result", &result),
                        ("package", &package),
                        ("symbol", symbol),
                    ];
                    functions +=
                        &self.function(i, &name(i), node, *hash, &fill(template, &values), keep)?;
                    continue;
                }
                Kind::Signature(_) | Kind::Binding { .. } | Kind::Route(_) => {
                    return Err(EvalError::Node {
                        hash: *hash,
                        kind,
                        fault: Fault::Unchecked,
                    }
                    .into());
                }
                _ if self.get(&format!("code {kind}")).is_some() => format!("code {kind}"),
                _ => "code strict".into(),
            };
            let template = self.get(&code).ok_or_else(|| missing(*hash, node))?;
            let (all, rest) = (calls(0)?, calls(1)?);
            let (first, second, third) = (input(0), input(1), input(2));
            // The code of the inputs after input 0, not run: Switch runs
            // one. Template `ref` turns a node name into its code.
            let reference = self.get("ref").unwrap_or("{name}");
            let names1 = inputs.iter().skip(1);
            let names1 = names1.map(|at| fill(reference, &[("name", &name(*at))]));
            let names1 = names1.collect::<Vec<_>>().join(", ");
            let values = [
                ("i", &*index),
                ("kind", kind),
                ("hash", &short),
                ("data", &data),
                ("0", &first),
                ("1", &second),
                ("2", &third),
                ("inputs", &all),
                ("inputs1", &rest),
                ("names1", &names1),
            ];
            functions +=
                &self.function(i, &name(i), node, *hash, &fill(template, &values), keep)?;
        }
        let mut roots_out = vec![];
        for (program, (number, ty)) in programs.iter().zip(&roots) {
            let node = &steps[*number].node;
            let params = self.params(ty).ok_or_else(|| missing(*program, node))?;
            roots_out.push((name(*number), self.list(params)?));
        }
        let main = main(&roots_out)?;
        let values = [
            ("runtime", &*fill(&self.runtime, &[("imports", &imports)])),
            ("sites", &sites),
            ("functions", &functions),
            ("main", &main),
        ];
        Ok(fill(self.need("file")?, &values) + "\n")
    }

    /// The data of a node as a value of the target. `None` if the target
    /// does not have it.
    fn data(&self, kind: &Kind) -> Result<Option<String>> {
        let fields: Vec<(&str, String)> = match kind {
            Kind::Int(number) => vec![("n", number.to_string())],
            Kind::Text(text) => vec![("text", self.text(text)?)],
            Kind::Decimal(number) => {
                vec![
                    ("units", number.units().to_string()),
                    ("scale", number.scale().to_string()),
                ]
            }
            Kind::Date(date) => vec![("days", date.days().to_string())],
            Kind::DateTime(moment) => {
                vec![
                    ("millis", moment.millis().to_string()),
                    ("offset", moment.offset().to_string()),
                ]
            }
            Kind::Duration(duration) => vec![("millis", duration.0.to_string())],
            Kind::Parse(ty) => match self.ty(ty) {
                Some(ty) => vec![("type", ty)],
                None => return Ok(None),
            },
            Kind::Field(index) | Kind::Case { index, .. } => vec![("index", index.to_string())],
            Kind::Money(currency) => vec![("currency", currency.to_string())],
            Kind::Round { places, mode } | Kind::Div { places, mode } => {
                vec![("places", places.to_string()), ("mode", mode.to_string())]
            }
            Kind::Param { depth, index, ty } => {
                let Some(ty) = self.ty(ty) else {
                    return Ok(None);
                };
                vec![
                    ("depth", depth.to_string()),
                    ("index", index.to_string()),
                    ("type", ty),
                ]
            }
            Kind::Recur { depth, .. } => vec![("depth", depth.to_string())],
            _ => vec![],
        };
        let key = format!("data {}", kind.name());
        let template = match self.get(&key) {
            Some(template) => template,
            None if fields.is_empty() => self.need("data")?,
            None => return Ok(None),
        };
        let values: Vec<_> = fields
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect();
        Ok(Some(fill(template, &values)))
    }

    fn function(
        &self,
        i: usize,
        name: &str,
        node: &Node,
        hash: Hash,
        body: &str,
        keep: &Keep,
    ) -> Result<String> {
        let index = i.to_string();
        let body = match keep {
            Keep::No => body.to_owned(),
            Keep::Run => fill(self.need("keep run")?, &[("i", &index), ("body", body)]),
            Keep::Frame(depth) => {
                let values = [
                    ("i", &*index),
                    ("depth", &depth.to_string()),
                    ("body", body),
                ];
                fill(self.need("keep frame")?, &values)
            }
        };
        let (kind, full) = (node.kind.name(), hash.to_string());
        let values = [
            ("i", &*index),
            ("name", name),
            ("kind", kind),
            ("full", &full),
            ("body", &body),
        ];
        Ok(fill(self.need("function")?, &values) + "\n")
    }

    /// The source of a program that reads its arguments and prints its
    /// result.
    pub fn program(&self, get: Lookup, program: Hash, bound: Bound) -> Result<String> {
        self.file(get, &[program], bound, |roots| {
            let (root, params) = &roots[0];
            Ok(fill(
                self.need("program")?,
                &[("root", root), ("params", params)],
            ))
        })
    }

    /// The source of a web app: the routes and their handlers.
    pub fn app(&self, get: Lookup, routes: &[(Route, Hash)], bound: Bound) -> Result<String> {
        let handlers: Vec<_> = routes.iter().map(|(_, handler)| *handler).collect();
        self.file(get, &handlers, bound, |roots| {
            let mut lines = String::new();
            for ((route, _), (root, params)) in routes.iter().zip(roots) {
                let keys = self.list(
                    route
                        .query
                        .iter()
                        .map(|key| self.text(key))
                        .collect::<Result<Vec<_>>>()?,
                )?;
                let body = self.need(if route.body { "true" } else { "false" })?;
                let (method, path) = (self.text(&route.method)?, self.text(&route.path)?);
                let values = [
                    ("method", &*method),
                    ("path", &path),
                    ("keys", &keys),
                    ("body", body),
                    ("root", root),
                    ("params", params),
                ];
                lines += &(fill(self.need("route")?, &values) + "\n");
            }
            Ok(fill(self.need("app")?, &[("routes", &lines)]))
        })
    }

    /// The source of the test kit: it runs each program with its
    /// arguments and prints one line for each, a result or an error.
    pub fn kit(&self, get: Lookup, cases: &[(Hash, Vec<String>)], bound: Bound) -> Result<String> {
        let programs: Vec<_> = cases.iter().map(|(program, _)| *program).collect();
        self.file(get, &programs, bound, |roots| {
            let mut lines = vec![];
            for ((_, args), (root, params)) in cases.iter().zip(roots) {
                let args = self.list(
                    args.iter()
                        .map(|arg| self.text(arg))
                        .collect::<Result<Vec<_>>>()?,
                )?;
                let values = [("root", &**root), ("params", params), ("args", &args)];
                lines.push(fill(self.need("case")?, &values) + "\n");
            }
            // A target with a `chunk` template gets the cases in parts of
            // 100, each part its own definition, as one huge one can be
            // too big to build (Unison).
            let Some(chunk) = self.get("chunk") else {
                return Ok(fill(self.need("kit")?, &[("cases", &lines.concat())]));
            };
            let mut chunks = String::new();
            for (at, part) in lines.chunks(100).enumerate() {
                let (i, before) = ((at + 1).to_string(), at.to_string());
                let values = [("i", &*i), ("before", &before), ("cases", &part.concat())];
                chunks += &(fill(chunk, &values) + "\n");
            }
            let last = lines.len().div_ceil(100).to_string();
            Ok(fill(
                self.need("kit")?,
                &[("cases", &chunks), ("last", &last)],
            ))
        })
    }

    /// The ending of a file name in this language, like `py`.
    pub fn extension(&self) -> Result<&str> {
        Ok(self.need("extension")?.trim())
    }

    /// The command that runs a file. A command of more than one line has
    /// one word on each line.
    pub fn command(&self, file: &Path) -> Result<Vec<String>> {
        let file = file.to_str().ok_or("the build folder is not UTF-8")?;
        let run = self.need("run")?;
        let words: Vec<_> = match run.contains('\n') {
            true => run.lines().collect(),
            false => run.split_whitespace().collect(),
        };
        Ok(words
            .into_iter()
            .map(|word| fill(word, &[("file", file)]))
            .collect())
    }
}

/// The names of the built-in targets and of the targets in `folder`.
pub fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = BUILT_IN.iter().map(|(name, ..)| name.to_string()).collect();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().join("target.txt").exists() && !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();
    names
}

/// Copy target `from` (from the folder, or a built-in one) to a new
/// folder, so a user can change it.
pub fn copy(folder: &Path, from: &str, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let source = folder.join(from);
    if source.join("target.txt").exists() {
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                std::fs::copy(entry.path(), to.join(entry.file_name()))?;
            }
        }
        return Ok(());
    }
    let Some((_, text, runtime)) = BUILT_IN.iter().find(|(name, ..)| *name == from) else {
        return Err(format!("no target \"{from}\"").into());
    };
    let target = Target::new(from, text, |_| Ok(String::new()))?;
    std::fs::write(to.join("target.txt"), text)?;
    std::fs::write(to.join(target.need("runtime")?.trim()), runtime)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::Kit;
    use devon_core::{External, Signature};
    use devon_store::{Memory, NodeStore};

    fn python() -> Target {
        Target::load(Path::new("/no/folder"), "python").unwrap()
    }

    /// The lines of generated code after the runtime, without comments.
    fn lines(source: &str) -> Vec<&str> {
        let code = source
            .strip_prefix(
                BUILT_IN
                    .iter()
                    .find(|(name, ..)| *name == "python")
                    .unwrap()
                    .2,
            )
            .expect("the source starts with the runtime");
        code.lines()
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect()
    }

    #[test]
    fn templates_fill_in_only_the_words_they_know() {
        let values = [("i", "7"), ("body", "{i}")];
        assert_eq!(fill("T[{i}] {x} {body} {", &values), "T[7] {x} {i} {");
    }

    #[test]
    fn a_program_is_a_table_and_one_function_for_each_node() {
        let mut g = Kit(Memory::default());
        let x = g.param(0, 0, Type::Int);
        let sum = g.add(Kind::Add, &[x, x]);
        let twice = g.function(vec![Type::Int], Type::Int, sum);
        let seven = g.add(Kind::Int(7), &[]);
        let call = g.add(Kind::Call, &[twice, seven]);
        let word = g.add(Kind::Text("é\"".into()), &[]);
        let less = g.add(Kind::Less, &[call, seven]);
        let pick = g.add(Kind::If, &[less, word, word]);

        let get = |hash| g.0.node(hash);
        let source = python().program(&get, pick, &|_| None).unwrap();
        let site = |kind: &str, hash: Hash, data: &str| {
            format!("    Site(\"{kind}\", \"{hash:?}\", {data}),")
        };
        let signature = g.0.node(twice).unwrap().unwrap().inputs[0];
        let want = [
            "T = [".to_string(),
            site("Param", x, "(0, 0)"),
            site("Add", sum, "None"),
            site("Signature", signature, "None"),
            site("Fn", twice, "None"),
        ];
        let got = lines(&source);
        assert_eq!(got[..2], want[..2]);
        assert!(source.contains(&site("Text", word, "bytes.fromhex(\"c3a922\").decode()")));
        assert!(source.contains("def n1(e):\n    return T[1].strict([n0(e), n0(e)])\n"));
        assert!(
            source.contains(".once(lambda: n"),
            "a result read twice is kept"
        );
        assert_eq!(
            got[got.len() - 2..],
            ["if __name__ == \"__main__\":", "    start([], n7)"]
        );

        // A function as a program: `start` gets the types of its parameters.
        let source = python().program(&get, twice, &|_| None).unwrap();
        assert_eq!(lines(&source).last(), Some(&"    start([\"Int\"], n2)"));
    }

    fn external(g: &mut Kit, params: Vec<Type>, result: Type) -> Hash {
        let signature = g.add(Kind::Signature(Signature { params, result }), &[]);
        let (package, version, symbol) = ("pypi".into(), "1".into(), "find".into());
        let external = External {
            package,
            version,
            symbol,
            lock: [0; 32],
        };
        g.add(Kind::External(Box::new(external)), &[signature])
    }

    #[test]
    fn an_external_node_has_its_function_and_result_type() {
        let mut g = Kit(Memory::default());
        let result = Type::result(Type::option(Type::Int), Type::Text);
        let find = external(&mut g, vec![Type::Text, Type::Bool], result);
        let get = |hash| g.0.node(hash);
        let source = |bound: Bound| python().program(&get, find, bound).unwrap();
        let unbound = source(&|_| None);
        assert!(unbound.contains("    return T[0].unbound()\n"), "{unbound}");
        assert!(unbound.ends_with("    start([\"Text\", \"Bool\"], n0)\n"));
        let bound = source(&|_| Some("re:match".into()));
        let name = "bytes.fromhex(\"72653a6d61746368\").decode()";
        let ty = "(\"Result\", (\"Option\", \"Int\"), \"Text\")";
        assert!(bound.contains(&format!("    return T[0].bound({name}, {ty})\n")));

        // Python has no exact Devon decimal to give to a binding.
        let decimal = external(&mut g, vec![Type::Decimal], Type::Int);
        let get = |hash| g.0.node(hash);
        let error = python().program(&get, decimal, &|_| None).unwrap_err();
        let end = ": the python target does not have this node yet";
        assert_eq!(error.to_string(), format!("External {decimal:?}{end}"));
    }

    #[test]
    fn a_package_of_bound_functions_is_imported_once() {
        let mut g = Kit(Memory::default());
        let upper = external(&mut g, vec![Type::Text], Type::Text);
        let mut lower = g.0.node(upper).unwrap().unwrap();
        let Kind::External(ref mut function) = lower.kind else {
            unreachable!()
        };
        function.symbol = "lower".into();
        let lower = g.add(lower.kind, &lower.inputs);
        let text = g.add(Kind::Text("a".into()), &[]);
        let (a, b) = (
            g.add(Kind::Call, &[upper, text]),
            g.add(Kind::Call, &[lower, text]),
        );
        let both = g.add(Kind::Add, &[a, b]);

        let go = Target::load(Path::new("/no/folder"), "go").unwrap();
        let bound = |hash| {
            Some(
                if hash == upper {
                    "strings:ToUpper"
                } else {
                    "strings:ToLower"
                }
                .into(),
            )
        };
        let source = go.program(&|hash| g.0.node(hash), both, &bound).unwrap();
        assert_eq!(
            source.matches("\nimport b0 \"strings\"").count(),
            1,
            "{source}"
        );
        assert!(source.contains(".bound(b0.ToUpper, \"Text\")"));
        assert!(source.contains(".bound(b0.ToLower, \"Text\")"));
        assert!(!source.contains("import b1"));
    }

    #[test]
    fn a_typed_target_gets_code_to_take_and_give_each_type() {
        let mut g = Kit(Memory::default());
        let result = Type::result(Type::Int, Type::Text);
        let find = external(&mut g, vec![Type::Text, Type::option(Type::Bool)], result);
        let unison = Target::load(Path::new("/no/folder"), "unison").unwrap();
        let bound = |_| Some("/a/find.u:find".into());
        let source = unison
            .program(&|hash| g.0.node(hash), find, &bound)
            .unwrap();
        assert_eq!(source.matches("\n-- load /a/find.u\n").count(), 1);
        let call = "(toResult I T) (find (asText (arg 0 a)) ((asOption asBool) (arg 1 a)))";
        assert!(source.contains(call), "{source}");
    }

    #[test]
    fn a_web_app_has_the_route_table() {
        let mut g = Kit(Memory::default());
        let x = g.param(0, 0, Type::Int);
        let same = g.function(vec![Type::Int], Type::Int, x);
        let seven = g.add(Kind::Int(7), &[]);
        let seven = g.function(vec![], Type::Int, seven);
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
        let source = python()
            .app(&|hash| g.0.node(hash), &routes, &|_| None)
            .unwrap();
        let hex = |text: &str| python().text(text).unwrap();
        let (get, p, root) = (hex("GET"), hex("P"), hex("/"));
        let want = [
            "ROUTES = [".to_string(),
            format!("    ({get}, {}, [], False, n1, [\"Int\"]),", hex("/{}")),
            format!("    ({p}, {root}, [{}], True, n3, []),", hex("a")),
            format!("    ({get}, {}, [], False, n1, [\"Int\"]),", hex("/b/{}")),
            "]".into(),
            "if __name__ == \"__main__\":".into(),
            "    serve(int(sys.argv[1]))".into(),
        ];
        let all = lines(&source);
        assert_eq!(all[all.len() - want.len()..], want);
        assert_eq!(
            source.matches("\ndef n").count(),
            4,
            "a shared handler has its code once"
        );
    }

    #[test]
    fn a_target_in_the_folder_wins_and_new_ones_are_listed() {
        let folder = std::env::temp_dir().join(format!("devon-targets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(
            names(&folder),
            [
                "c",
                "cpp",
                "csharp",
                "go",
                "haskell",
                "java",
                "python",
                "scala",
                "typescript",
                "unison",
                "zig"
            ]
        );
        let error = Target::load(&folder, "cobol").err().unwrap().to_string();
        assert_eq!(
            error,
            "no target \"cobol\"; there are: rust, c, cpp, csharp, go, haskell, java, python, scala, typescript, unison, zig"
        );

        copy(&folder, "python", &folder.join("python")).unwrap();
        copy(&folder, "python", &folder.join("mine")).unwrap();
        assert_eq!(
            names(&folder),
            [
                "c",
                "cpp",
                "csharp",
                "go",
                "haskell",
                "java",
                "mine",
                "python",
                "scala",
                "typescript",
                "unison",
                "zig"
            ]
        );
        let file = folder.join("python/target.txt");
        let text = std::fs::read_to_string(&file)
            .unwrap()
            .replace("== extension\npy", "== extension\npy3");
        std::fs::write(&file, text).unwrap();
        assert_eq!(
            Target::load(&folder, "python")
                .unwrap()
                .extension()
                .unwrap(),
            "py3"
        );
        assert_eq!(
            Target::load(&folder, "mine").unwrap().extension().unwrap(),
            "py"
        );
        let error = copy(&folder, "cobol", &folder.join("x"))
            .unwrap_err()
            .to_string();
        assert_eq!(error, "no target \"cobol\"");
    }
}
