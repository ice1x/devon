//! Every point of "PoC is done when" in README.md, checked with the
//! real `devon` tool and a drevo store on disk.

use std::process::Command;

const DEVON: &str = env!("CARGO_BIN_EXE_devon");

/// A new empty folder for one test.
/// A new store in a new folder. The folder is removed when the
/// `TempDir` is dropped, at the end of the test.
fn store(test: &str) -> (tempfile::TempDir, String) {
    let folder = tempfile::Builder::new()
        .prefix(&format!("devon-{test}-"))
        .tempdir()
        .unwrap();
    let store = folder.path().join("db").to_str().unwrap().to_owned();
    (folder, store)
}

/// Run a program and give what it printed.
fn output(command: &mut Command) -> String {
    let output = command.output().unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{error}");
    String::from_utf8(output.stdout).unwrap()
}

/// Run a script from the top folder.
fn script(name: &str, store: &str) -> String {
    let script = format!("{}/../../{name}", env!("CARGO_MANIFEST_DIR"));
    let mut shell = Command::new("sh");
    output(
        shell
            .arg(script)
            .env("DEVON", DEVON)
            .env("DEVON_STORE", store),
    )
}

fn demo(store: &str) -> String {
    script("demo.sh", store)
}

fn devon(store: &str, args: &[&str]) -> String {
    output(Command::new(DEVON).args(["--store", store]).args(args))
}

/// Run `devon`, which must fail, and give the error text.
fn fail(store: &str, args: &[&str]) -> String {
    let output = Command::new(DEVON)
        .args(["--store", store])
        .args(args)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{args:?} must fail");
    assert!(output.stdout.is_empty(), "{args:?} must print nothing");
    String::from_utf8(output.stderr).unwrap().trim().to_owned()
}

/// Save a node and give its short hash.
fn node(store: &str, json: &str) -> String {
    devon(store, &["add-node", json]).trim().to_owned()
}

fn int(store: &str, value: i64) -> String {
    node(store, &format!(r#"{{"kind": "Int", "value": {value}}}"#))
}

fn with_inputs(kind: &str, inputs: &[&str]) -> String {
    format!(
        r#"{{"kind": "{kind}", "inputs": ["{}"]}}"#,
        inputs.join(r#"", ""#)
    )
}

/// The first word of every line: the hashes, without the names.
fn hashes(lines: &str) -> Vec<&str> {
    lines
        .lines()
        .map(|line| line.split_whitespace().next().unwrap())
        .collect()
}

#[test]
fn the_same_node_saved_twice_has_one_hash_and_is_stored_once() {
    let (_folder, store) = store("twice");
    let first = int(&store, 5);
    assert_eq!(devon(&store, &["reindex"]), "1 nodes\n");
    assert_eq!(node(&store, r#"{"value": 5, "kind": "Int"}"#), first);
    assert_eq!(devon(&store, &["reindex"]), "1 nodes\n");
}

#[test]
fn a_node_that_breaks_its_typing_rule_is_rejected() {
    let (_folder, store) = store("typing");
    let five = int(&store, 5);
    let flag = node(&store, &with_inputs("Less", &[&five, &five]));
    let cases = [
        (
            with_inputs("Add", &[&five, &flag]),
            "error: Add #",
            ": input 1 must be Int, but it is Bool",
        ),
        (
            with_inputs("Mul", &[&five]),
            "error: Mul #",
            ": needs 2 inputs, but has 1",
        ),
        (
            with_inputs("If", &[&five, &five, &five]),
            "error: If #",
            ": input 0 must be Bool, but it is Int",
        ),
        (
            with_inputs("If", &[&flag, &five, &flag]),
            "error: If #",
            ": input 2 must be Int, but it is Bool",
        ),
    ];
    for (json, start, end) in cases {
        let text = fail(&store, &["add-node", &json]);
        assert!(text.starts_with(start) && text.ends_with(end), "{text}");
    }
    assert_eq!(
        devon(&store, &["reindex"]),
        "2 nodes\n",
        "nothing bad is stored"
    );
}

#[test]
fn a_wrong_function_or_call_is_rejected() {
    let (_folder, store) = store("function");
    demo(&store);
    let five = int(&store, 5);
    let flag = node(&store, &with_inputs("Less", &[&five, &five]));
    let signature = node(
        &store,
        r#"{"kind": "Signature", "params": ["Int"], "result": "Int"}"#,
    );
    let bool_param = node(
        &store,
        r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Bool"}"#,
    );
    let second = node(
        &store,
        r#"{"kind": "Param", "depth": 0, "index": 1, "type": "Int"}"#,
    );
    // A body of type Int that reads parameter 0 as Bool.
    let pick = node(&store, &with_inputs("If", &[&bool_param, &five, &five]));
    let cases = [
        // The body does not match the signature.
        (
            with_inputs("Fn", &[&signature, &flag]),
            "error: Fn #",
            ": input 1 must be Int, but it is Bool",
        ),
        (
            with_inputs("Fn", &[&signature, &pick]),
            "error: Fn #",
            ": parameter 0 is used as Bool, but the signature says Int",
        ),
        (
            with_inputs("Fn", &[&signature, &second]),
            "error: Fn #",
            ": the signature has no parameter 1",
        ),
        (
            with_inputs("Fn", &[&five, &five]),
            "error: Fn #",
            ": input 0 must be a signature node",
        ),
        // The arguments do not match the function.
        (
            with_inputs("Call", &["max", &five, &flag]),
            "error: Call #",
            ": input 2 must be Int, but it is Bool",
        ),
        (
            with_inputs("Call", &["max", &five]),
            "error: Call #",
            ": needs 3 inputs, but has 2",
        ),
        (
            with_inputs("Call", &[&five, &five]),
            "error: Call #",
            ": input 0 must be a function, but it is Int",
        ),
    ];
    for (json, start, end) in cases {
        let text = fail(&store, &["add-node", &json]);
        assert!(text.starts_with(start) && text.ends_with(end), "{text}");
    }
}

#[test]
fn a_parameter_outside_every_function_is_rejected() {
    let (_folder, store) = store("unbound");
    // A piece of a body can be stored, but it is not a program.
    let param = node(
        &store,
        r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#,
    );
    let far = node(
        &store,
        r#"{"kind": "Param", "depth": 1, "index": 0, "type": "Int"}"#,
    );
    let signature = node(
        &store,
        r#"{"kind": "Signature", "params": [], "result": "Int"}"#,
    );
    let function = node(&store, &with_inputs("Fn", &[&signature, &far]));
    for (hash, place) in [(&param, "(0, 0)"), (&function, "(0, 0)")] {
        for command in ["check", "run"] {
            let text = fail(&store, &[command, hash]);
            let end = format!(": parameter {place} is outside every Fn");
            assert!(
                text.starts_with("error: ") && text.ends_with(&end),
                "{text}"
            );
        }
    }
}

#[test]
fn a_rename_changes_no_hash() {
    let (_folder, store) = store("rename");
    demo(&store);
    let before = devon(&store, &["deps", "max", "--depth", "9"]);
    let max = hashes(&before)[0].to_owned();
    devon(
        &store,
        &["name", "biggest", "max", "--params", "left,right"],
    );
    devon(&store, &["name", "max", &max, "--params", "x,y"]);
    let after = devon(&store, &["deps", "biggest", "--depth", "9"]);
    assert_eq!(hashes(&after), hashes(&before));
    assert_eq!(
        after.lines().next().unwrap(),
        format!("{max} Fn = biggest(left, right) = max(x, y)")
    );
    assert_eq!(devon(&store, &["run", "biggest", "2", "9"]), "9\n");
}

/// Save `(2 + 3) * (2 + 3)` and `2 + 2`. Gives 2, 3, the sum, the product, the double.
fn square(store: &str) -> [String; 5] {
    let (two, three) = (int(store, 2), int(store, 3));
    let sum = node(store, &with_inputs("Add", &[&two, &three]));
    let product = node(store, &with_inputs("Mul", &[&sum, &sum]));
    let double = node(store, &with_inputs("Add", &[&two, &two]));
    [two, three, sum, product, double]
}

#[test]
fn deps_with_depth_1_prints_only_the_node_and_its_direct_inputs() {
    let (_folder, store) = store("deps");
    let [_, _, sum, product, _] = square(&store);
    let want = format!("{product} Mul\n  {sum} Add\n  {sum} Add\n");
    assert_eq!(devon(&store, &["deps", &product, "--depth", "1"]), want);
}

#[test]
fn dependents_lists_every_node_that_uses_a_hash() {
    let (_folder, store) = store("dependents");
    let [two, three, sum, product, double] = square(&store);
    let mut users = [format!("{sum} Add"), format!("{double} Add")];
    users.sort();
    assert_eq!(
        devon(&store, &["dependents", &two]),
        users.join("\n") + "\n"
    );
    assert_eq!(
        devon(&store, &["dependents", &three]),
        format!("{sum} Add\n")
    );
    assert_eq!(
        devon(&store, &["dependents", &sum]),
        format!("{product} Mul\n")
    );
    assert_eq!(devon(&store, &["dependents", &product]), "\n");
}

#[test]
fn reindex_gives_the_same_answers() {
    let (_folder, store) = store("reindex");
    demo(&store);
    let all = square(&store);
    let ask = || {
        let mut answers = vec![devon(&store, &["deps", "factorial", "--depth", "9"])];
        for hash in &all {
            answers.push(devon(&store, &["deps", hash, "--depth", "9"]));
            answers.push(devon(&store, &["dependents", hash]));
        }
        answers
    };
    let before = ask();
    assert!(devon(&store, &["reindex"]).ends_with(" nodes\n"));
    assert_eq!(ask(), before);
}

#[test]
fn a_hash_prefix_that_is_not_unique_is_a_clear_error() {
    let (_folder, store) = store("prefix");
    // 17 hashes and 16 first characters: two hashes start the same.
    let all: Vec<_> = (0..17).map(|n| int(&store, n)).collect();
    let shared = |hash: &&String| all.iter().filter(|other| other[..1] == hash[..1]).count() > 1;
    let start = &all.iter().find(shared).unwrap()[..1];
    let text = fail(&store, &["show", start]);
    assert!(
        text.starts_with(&format!(r#"error: "{start}" is the start of "#)),
        "{text}"
    );
    assert!(text.ends_with("give more characters"), "{text}");
    // A longer start works.
    assert!(devon(&store, &["show", &all[0]]).contains(r#""value":0"#));
}

#[test]
fn data_survives_a_restart() {
    let (_folder, store) = store("restart");
    // Every call of the tool is a new process that opens the store again.
    let [_, _, _, product, _] = square(&store);
    devon(&store, &["name", "square", &product]);
    assert_eq!(devon(&store, &["run", "square"]), "25\n");
    assert_eq!(
        hashes(&devon(&store, &["deps", "square", "--depth", "2"])).len(),
        5
    );
}

/// with_tax(price) = price * 1.075, rounded to 2 places
fn with_tax(store: &str) {
    let price = node(
        store,
        r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Money"}"#,
    );
    let rate = node(store, r#"{"kind": "Decimal", "value": "1.075"}"#);
    let product = node(store, &with_inputs("Mul", &[&price, &rate]));
    let round = format!(
        r#"{{"kind": "Round", "places": 2, "mode": "half_even", "inputs": ["{product}"]}}"#
    );
    let body = node(store, &round);
    let signature = node(
        store,
        r#"{"kind": "Signature", "params": ["Money"], "result": "Money"}"#,
    );
    let function = node(store, &with_inputs("Fn", &[&signature, &body]));
    devon(store, &["name", "with_tax", &function, "--params", "price"]);
}

#[test]
fn business_values_are_stored_and_run() {
    let (_folder, store) = store("business");
    with_tax(&store);

    assert_eq!(
        devon(&store, &["check", "with_tax"]),
        "Fn(Money) -> Money\n"
    );
    assert_eq!(
        devon(&store, &["run", "with_tax", "59.97 USD"]),
        "64.47 USD\n"
    );
    assert_eq!(
        devon(&store, &["run", "with_tax", "-59.97 JPY"]),
        "-64.47 JPY\n"
    );
    let lines = devon(&store, &["deps", "with_tax", "--depth", "3"]);
    assert!(
        lines.contains(" Decimal 1.075\n") && lines.contains(" Round 2 half_even\n"),
        "{lines}"
    );
    let text = fail(&store, &["run", "with_tax", "59.97"]);
    assert_eq!(
        text,
        r#"error: argument "59.97" is not a value of type Money"#
    );
}

/// Start a web server, send three requests, check the answers.
fn answers(server: &mut Command) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::process::CommandExt;
    // A launcher such as `ucm` runs the server as its child: stop them all.
    let server = server.process_group(0).stdout(std::process::Stdio::piped());
    let mut server = server.spawn().unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let address = line
        .trim()
        .strip_prefix("listening on http://")
        .map(str::to_owned);

    let ask = |target: &str| {
        let mut stream = std::net::TcpStream::connect(address.as_ref().unwrap()).unwrap();
        let request = format!("GET {target} HTTP/1.1\r\nHost: devon\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let status = answer.split(' ').nth(1).unwrap().to_owned();
        (status, answer.rsplit("\r\n\r\n").next().unwrap().to_owned())
    };
    let answers = address
        .as_ref()
        .map(|_| [ask("/max/7/40"), ask("/max/7/x"), ask("/none")]);
    let group = format!("-{}", server.id());
    output(Command::new("kill").args(["-9", "--", &group]));
    server.wait().unwrap();
    let want = [
        ("200", "40"),
        ("400", r#"argument "x" is not a value of type Int"#),
        ("404", "no route for GET /none"),
    ];
    let want = want.map(|(status, text)| (status.to_owned(), text.to_owned()));
    assert_eq!(answers, Some(want), "{line}");
}

#[test]
fn the_web_server_answers_through_a_route() {
    let (_folder, store) = store("web");
    demo(&store);
    devon(&store, &["route", "GET", "/max/{}/{}", "max"]);
    answers(Command::new(DEVON).args(["--store", &store, "serve", "--port", "0"]));

    // The same routes as a Python web app, without Devon.
    let app = std::path::Path::new(&store).with_file_name("app.py");
    let said = devon(&store, &["export", app.to_str().unwrap()]);
    assert_eq!(said, format!("1 routes -> {}\n", app.display()));
    answers(Command::new("python3").arg(app).arg("0"));

    // And as a Go web app.
    let app = std::path::Path::new(&store).with_file_name("app.go");
    devon(&store, &["export", app.to_str().unwrap(), "--target", "go"]);
    let built = app.with_extension("bin");
    output(
        Command::new("go")
            .args(["build", "-o"])
            .args([&built, &app]),
    );
    answers(Command::new(built).arg("0"));

    // And as a TypeScript web app on Node.
    let app = std::path::Path::new(&store).with_file_name("app.ts");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "typescript"],
    );
    let node = ["--experimental-strip-types", "--no-warnings"];
    answers(Command::new("node").args(node).arg(app).arg("0"));

    // And as a Unison web app, built and run as Devon runs Unison code.
    let app = std::path::Path::new(&store).with_file_name("app.u");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "unison"],
    );
    let target = include_str!("../../../targets/unison/target.txt");
    let run = target.split("\n== run\n").nth(1).unwrap();
    let script = run.lines().nth(2).unwrap();
    answers(Command::new("sh").args(["-c", script]).arg(app).arg("0"));

    // And as a C++ web app.
    let app = std::path::Path::new(&store).with_file_name("app.cpp");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "cpp"],
    );
    let built = app.with_extension("bin");
    let compile = ["-std=c++20", "-w", "-o"];
    output(Command::new("c++").args(compile).args([&built, &app]));
    answers(Command::new(built).arg("0"));

    // And as a C web app.
    let app = std::path::Path::new(&store).with_file_name("app.c");
    devon(&store, &["export", app.to_str().unwrap(), "--target", "c"]);
    let built = app.with_extension("bin");
    output(
        Command::new("cc")
            .args(["-std=gnu17", "-o"])
            .args([&built, &app]),
    );
    answers(Command::new(built).arg("0"));

    // And as a Zig web app.
    let app = std::path::Path::new(&store).with_file_name("app.zig");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "zig"],
    );
    let built = app.with_extension("bin");
    let emit = format!("-femit-bin={}", built.display());
    output(
        Command::new("zig")
            .args(["build-exe", "-lc", &emit])
            .arg(&app),
    );
    answers(Command::new(built).arg("0"));

    // And as a Java web app, run from source.
    let app = std::path::Path::new(&store).with_file_name("app.java");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "java"],
    );
    answers(Command::new("java").arg(app).arg("0"));

    // And as a C# web app, built as Devon builds C# code.
    let app = std::path::Path::new(&store).with_file_name("app.cs");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "csharp"],
    );
    let target = include_str!("../../../targets/csharp/target.txt");
    let run = target.split("\n== run\n").nth(1).unwrap();
    let script = run.lines().nth(2).unwrap();
    answers(Command::new("sh").args(["-c", script]).arg(app).arg("0"));
    // And as a Scala web app.
    let app = std::path::Path::new(&store).with_file_name("app.scala");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "scala"],
    );
    let run = ["run", "--server=false", "--quiet"];
    answers(Command::new("scala").args(run).arg(app).args(["--", "0"]));
    // And as a Haskell web app, built as Devon builds Haskell code.
    let app = std::path::Path::new(&store).with_file_name("app.hs");
    devon(
        &store,
        &["export", app.to_str().unwrap(), "--target", "haskell"],
    );
    let target = include_str!("../../../targets/haskell/target.txt");
    let run = target.split("\n== run\n").nth(1).unwrap();
    let script = run.lines().nth(2).unwrap();
    answers(Command::new("sh").args(["-c", script]).arg(app).arg("0"));
}

/// Run a program in the interpreter and as code in each of these
/// languages. They all must say the same thing.
fn same(store: &str, targets: &[&str], args: &[&str]) -> String {
    let run = |mode: &[&str]| {
        let mut devon = Command::new(DEVON);
        let output = devon.args(["--store", store, "run"]).args(mode).args(args);
        let output = output.output().unwrap();
        let text = |bytes| String::from_utf8_lossy(bytes).trim().to_owned();
        (
            output.status.success(),
            text(&output.stdout),
            text(&output.stderr),
        )
    };
    let interpreted = run(&[]);
    for target in targets {
        assert_eq!(run(&["--target", target]), interpreted, "{target} {args:?}");
    }
    interpreted.1 + &interpreted.2
}

/// The same, in the targets that have bindings.
fn with_bindings(store: &str, args: &[&str]) -> String {
    same(
        store,
        &[
            "rust",
            "python",
            "go",
            "typescript",
            "unison",
            "cpp",
            "java",
            "c",
            "zig",
        ],
        args,
    )
}

fn every(store: &str, args: &[&str]) -> String {
    same(
        store,
        &[
            "rust",
            "python",
            "go",
            "typescript",
            "unison",
            "cpp",
            "java",
            "c",
            "zig",
        ],
        args,
    )
}

#[test]
fn generated_code_gives_the_same_results_as_the_interpreter() {
    let (_folder, store) = store("compiled");
    demo(&store);
    assert_eq!(every(&store, &["five"]), "5");
    assert_eq!(every(&store, &["add", "2", "-3"]), "-1");
    assert_eq!(every(&store, &["max", "-1", "-9"]), "-1");
    assert_eq!(every(&store, &["factorial", "20"]), "2432902008176640000");
    assert_eq!(every(&store, &["sum_to", "1000"]), "500500");
    // The loop of `sum_to` is a Rust loop of `i64`: it was 0.28 s.
    let start = std::time::Instant::now();
    let sum = devon(&store, &["run", "--target", "rust", "sum_to", "3000000"]);
    assert_eq!(sum, "4500001500000\n");
    assert!(
        start.elapsed().as_secs_f64() < 0.28,
        "{:?}",
        start.elapsed()
    );
    let text = every(&store, &["factorial", "30"]);
    assert!(
        text.ends_with(": the result does not fit in its type"),
        "{text}"
    );
    assert!(every(&store, &["max", "1"]).starts_with("error: the arguments do not match"));
    assert!(every(&store, &["max", "1", "x"]).starts_with("error: argument \"x\" is not"));

    // Money, a decimal and rounding.
    with_tax(&store);
    assert_eq!(every(&store, &["with_tax", "59.97 USD"]), "64.47 USD");
    assert_eq!(every(&store, &["with_tax", "-0.005 JPY"]), "-0.01 JPY");
    assert_eq!(every(&store, &["with_tax", "0.465 EUR"]), "0.5 EUR");
    let text = every(&store, &["with_tax", "x USD"]);
    assert!(text.starts_with("error: argument \"x USD\""), "{text}");

    // An external node, Match and Result: twice(text) is the number
    // in the text two times, or 0 if the text is not a number.
    let text = node(
        &store,
        r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Text"}"#,
    );
    let number = node(
        &store,
        r#"{"kind": "Param", "depth": 0, "index": 0, "type": "Int"}"#,
    );
    let signature = |params: &str, result: &str| {
        let json =
            format!(r#"{{"kind": "Signature", "params": ["{params}"], "result": {result}}}"#);
        node(&store, &json)
    };
    let external = |symbol: &str, signature: &str| {
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "rust-std", "version": "1.100", "symbol": "{symbol}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        node(&store, &json)
    };
    let parse = external(
        "parse",
        &signature("Text", r#"{"ok": "Int", "error": "Text"}"#),
    );
    devon(&store, &["bind", &parse, "int.parse"]);
    devon(
        &store,
        &["bind", &parse, "builtins:int", "--target", "python"],
    );
    devon(&store, &["bind", &parse, "strconv:Atoi", "--target", "go"]);
    devon(&store, &["bind", &parse, "string:stoll", "--target", "cpp"]);
    let header = std::path::Path::new(&store).with_file_name("parse.h");
    std::fs::write(&header, PARSE_H).unwrap();
    let function = format!("{}:parse_int", header.display());
    devon(&store, &["bind", &parse, &function, "--target", "c"]);
    let file = std::path::Path::new(&store).with_file_name("parse.zig");
    std::fs::write(&file, PARSE_ZIG).unwrap();
    let function = format!("{}:parse", file.display());
    devon(&store, &["bind", &parse, &function, "--target", "zig"]);
    devon(
        &store,
        &["bind", &parse, "Long:parseLong", "--target", "java"],
    );
    devon(
        &store,
        &["bind", &parse, "BigInt", "--target", "typescript"],
    );
    let file = std::path::Path::new(&store).with_file_name("parse.u");
    let unison = "parseInt : Text -> Either Text Int\nparseInt t = match Int.fromText t with\n  Some n -> Right n\n  None -> Left t\n";
    std::fs::write(&file, unison).unwrap();
    let function = format!("{}:parseInt", file.display());
    devon(&store, &["bind", &parse, &function, "--target", "unison"]);
    let parsed = node(&store, &with_inputs("Call", &[&parse, &text]));
    let sum = node(&store, &with_inputs("Add", &[&number, &number]));
    let double = node(
        &store,
        &with_inputs("Fn", &[&signature("Int", r#""Int""#), &sum]),
    );
    let text_to_int = signature("Text", r#""Int""#);
    let zero = node(&store, &with_inputs("Fn", &[&text_to_int, &int(&store, 0)]));
    let open = node(&store, &with_inputs("Match", &[&parsed, &double, &zero]));
    let twice = node(&store, &with_inputs("Fn", &[&text_to_int, &open]));
    assert_eq!(with_bindings(&store, &[&twice, "21"]), "42");
    assert_eq!(with_bindings(&store, &[&twice, "many"]), "0");

    // An external node without a binding fails in both modes.
    let length = external("len", &text_to_int);
    let text = every(&store, &[&length, "привет"]);
    assert!(
        text.ends_with(": an external node needs a binding to run"),
        "{text}"
    );

    // The same source is not built again; new source is.
    let build = std::path::Path::new(&store).with_file_name("build");
    let files = || {
        let built = |name: &str| name.starts_with('p') && !name.contains('.');
        let files = std::fs::read_dir(build.join("target/release")).unwrap();
        let files = files.map(|file| file.unwrap());
        let files = files.filter(|file| built(file.file_name().to_str().unwrap()));
        let mut files: Vec<_> = files
            .map(|file| (file.path(), file.metadata().unwrap().modified().unwrap()))
            .collect();
        files.sort();
        files
    };
    let before = files();
    assert_eq!(before.len(), 8, "one built program for each program hash");
    assert_eq!(every(&store, &["max", "3", "4"]), "4");
    assert_eq!(files(), before);
    devon(&store, &["bind", &length, "text.length"]);
    assert_eq!(same(&store, &["rust"], &[&length, "привет"]), "6");
    let after = files();
    let changed = before
        .iter()
        .zip(&after)
        .filter(|(old, new)| old != new)
        .count();
    assert_eq!(
        (after.len(), changed),
        (8, 1),
        "only the program with the new binding is built"
    );

    // Python has its own bindings: `module:name`. Types are checked
    // when the bound function gives its result.
    let python = |function: &str| {
        devon(&store, &["bind", &length, function, "--target", "python"]);
        let mut devon = Command::new(DEVON);
        let devon = devon.args([
            "--store",
            &store,
            "run",
            "--target",
            "python",
            &length,
            "привет",
        ]);
        let output = devon.output().unwrap();
        String::from_utf8(if output.status.success() {
            output.stdout
        } else {
            output.stderr
        })
        .unwrap()
    };
    assert_eq!(python("builtins:len"), "6\n");
    let text = python("builtins:str.upper");
    assert!(
        text.ends_with(": the bound function gave 'ПРИВЕТ', which is not a value of type Int\n"),
        "{text}"
    );
    let text = python("builtins:size");
    assert!(
        text.ends_with(": python has no function builtins:size\n"),
        "{text}"
    );
}

#[test]
fn a_change_is_reviewed_by_its_history_and_examples() {
    let (_folder, store) = store("records");
    demo(&store);
    for (n, gives) in [("0", "1"), ("5", "120"), ("20", "2432902008176640000")] {
        let said = devon(&store, &["example", "--gives", gives, "factorial", n]);
        assert_eq!(said, format!("pass [\"{n}\"] -> {gives}\n"));
    }
    let old = devon(&store, &["review", "factorial", "approved"]);
    devon(&store, &["link", "factorial", "implements", "REQ-1"]);
    script("demo-change.sh", &store);

    // Every call is a new process: the records are on disk.
    let history = devon(&store, &["history", "factorial"]);
    assert_eq!(history.lines().count(), 2, "{history}");
    let new = devon(&store, &["review", "factorial"]);
    let line = |text: &str, at: usize| text.lines().nth(at).unwrap().to_owned();
    let hash = |line: String| line.split(' ').nth(1).unwrap().to_owned();
    assert_eq!(
        hash(line(&new, 1)),
        hash(line(&old, 0)),
        "before is the approved hash"
    );
    let end = " same signature\nexamples: 3 pass, 0 fail\nlinks: 1, 1 stale\nstatus: open\n";
    assert!(new.ends_with(end), "{new}");

    // The link was made for the old body: it is stale until made again.
    let link = devon(&store, &["links", "factorial"]);
    assert!(
        link.starts_with("factorial IMPLEMENTS REQ-1 at ") && link.contains(", stale: now "),
        "{link}"
    );
    devon(&store, &["link", "factorial", "implements", "REQ-1"]);
    devon(
        &store,
        &["review", "factorial", "approved", "--note", "same results"],
    );
    let report = devon(&store, &["review", "factorial"]);
    let end = "\nlinks: 1, 0 stale\nstatus: approved same results\n";
    assert!(report.ends_with(end), "{report}");
}

/// The lines of one part of a Cargo.toml file.
fn part(manifest: &str, title: &str) -> String {
    let lines = manifest.lines().skip_while(|line| *line != title).skip(1);
    lines.take_while(|line| !line.starts_with('[')).collect()
}

#[test]
fn the_core_and_the_interpreter_do_not_need_drevo() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/..");
    let read = |name: &str| std::fs::read_to_string(format!("{folder}/{name}/Cargo.toml")).unwrap();
    // The core needs no store at all. The interpreter uses a store only
    // in its tests, and those tests use the in-memory one.
    for name in ["devon-core", "devon-eval"] {
        let needs = part(&read(name), "[dependencies]");
        assert!(
            !needs.contains("drevo") && !needs.contains("devon-store"),
            "{name}: {needs}"
        );
    }
    assert!(part(&read("devon-store"), "[dependencies]").contains("drevo"));
    for file in [
        "devon-core/src/check.rs",
        "devon-eval/src/lib.rs",
        "devon-store/src/memory.rs",
    ] {
        let code = std::fs::read_to_string(format!("{folder}/{file}")).unwrap();
        assert!(
            !code.contains("Drevo"),
            "{file} must not use the drevo store"
        );
    }
}

#[test]
fn the_demo_programs_give_correct_results() {
    let (_folder, store) = store("demo");
    let text = demo(&store);
    let results: Vec<_> = text.lines().filter(|line| line.contains(" = ")).collect();
    let want = [
        "five = 5",
        "add(2, 3) = 5",
        "max(7, 4) = 7",
        "factorial(5) = 120",
        "sum_to(100) = 5050",
    ];
    assert_eq!(results, want, "{text}");

    // Every call was a new process, so the data is on disk.
    assert_eq!(devon(&store, &["run", "max", "-1", "-9"]), "-1\n");
    assert_eq!(devon(&store, &["run", "factorial", "0"]), "1\n");
    assert_eq!(
        devon(&store, &["run", "factorial", "20"]),
        "2432902008176640000\n"
    );
    assert_eq!(devon(&store, &["run", "sum_to", "0"]), "0\n");
    assert_eq!(devon(&store, &["check", "factorial"]), "Fn(Int) -> Int\n");

    // The demo again makes nothing new: same output, same nodes.
    let nodes = devon(&store, &["deps", "factorial", "--depth", "9"]);
    assert_eq!(demo(&store), text);
    assert_eq!(devon(&store, &["deps", "factorial", "--depth", "9"]), nodes);
}

#[test]
fn a_changed_function_gets_a_new_hash_and_the_old_one_still_runs() {
    let (_folder, store) = store("demo-change");
    demo(&store);
    let old = devon(&store, &["deps", "factorial", "--depth", "1"]);
    let text = script("demo-change.sh", &store);
    let new = devon(&store, &["deps", "factorial", "--depth", "1"]);

    let (old, new): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    let hash = |line: &str| line.trim().split(' ').next().unwrap().to_owned();
    let (old_fn, new_fn) = (hash(old[0]), hash(new[0]));
    assert_ne!(old_fn, new_fn, "a new body gives a new Fn hash");
    assert_eq!(old[1], new[1], "the signature is the same node");
    assert_ne!(old[2], new[2]);
    assert_eq!(
        new[0],
        format!("{new_fn} Fn = factorial(n)"),
        "the name moved"
    );

    let call = hash(&devon(&store, &["deps", "six", "--depth", "0"]));
    let mut named = [
        format!("{old_fn} Fn = factorial(n)"),
        format!("{call} Call = six"),
    ];
    named.sort();
    let want = [
        "Preview of the change:",
        "2 nodes and 2 names would change",
        &named[0],
        &named[1],
        &format!("factorial -> {new_fn}"),
        &format!("old = {old_fn}"),
        &format!("new = {new_fn}"),
        "new factorial(5) = 120",
        "old factorial(5) = 120",
        "six = 6",
        "Still using the old function:",
        &format!("{call} Call = six"),
    ];
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[lines.len() - want.len()..], want, "{text}");

    // The old function is still in the store, without a name.
    assert_eq!(devon(&store, &["run", &old_fn, "6"]), "720\n");
    let line = devon(&store, &["deps", &old_fn, "--depth", "0"]);
    assert_eq!(line, format!("{old_fn} Fn\n"));
}

#[test]
fn a_user_adds_a_target_by_copying_one_and_changing_its_templates() {
    let (_folder, store) = store("targets");
    demo(&store);
    let folder = std::path::Path::new(&store).with_file_name("targets");
    assert!(devon(&store, &["targets"]).starts_with(
        "rust, c, cpp, csharp, go, haskell, java, python, scala, typescript, unison, zig\n"
    ));
    let said = devon(&store, &["new-target", "loud"]);
    assert_eq!(
        said.trim(),
        format!("python -> {}", folder.join("loud").display())
    );
    assert!(devon(&store, &["targets"]).starts_with(
        "rust, c, cpp, csharp, go, haskell, java, loud, python, scala, typescript, unison, zig\n"
    ));
    let text = fail(&store, &["new-target", "loud"]);
    assert!(text.ends_with("loud is there already"), "{text}");

    // The new target prints "result: " before each result.
    let file = folder.join("loud/target.txt");
    let templates = std::fs::read_to_string(&file).unwrap();
    let templates = templates.replace(
        "start({params}, {root})",
        "print(\"result:\", end=\" \")\n    start({params}, {root})",
    );
    std::fs::write(&file, templates).unwrap();
    assert_eq!(
        devon(&store, &["run", "--target", "loud", "max", "3", "5"]),
        "result: 5\n"
    );
    assert_eq!(
        devon(&store, &["run", "--target", "python", "max", "3", "5"]),
        "5\n"
    );
    let said = devon(&store, &["kit", "loud"]);
    assert!(said.starts_with("loud: 2453 cases, all the same"), "{said}");
    let text = fail(&store, &["run", "--target", "cobol", "max", "3", "5"]);
    assert_eq!(
        text,
        "error: no target \"cobol\"; there are: rust, c, cpp, csharp, go, haskell, java, loud, python, scala, typescript, unison, zig"
    );
}

#[test]
fn go_calls_a_bound_function_and_checks_what_it_gives() {
    let (_folder, store) = store("go-bindings");
    // An external node with one Text parameter, bound to a Go function.
    let bound = |name: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["Text"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "go", "version": "1", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "go"]);
        external
    };
    let go = |args: &[&str]| devon(&store, &[&["run", "--target", "go"], args].concat());

    let upper = bound("upper", r#""Text""#, "strings:ToUpper");
    assert_eq!(go(&[&upper, "abc"]), "ABC\n");
    // `(string, bool)` is an Option.
    let env = bound("env", r#"{"option": "Text"}"#, "os:LookupEnv");
    assert_eq!(go(&[&env, "DEVON_NO_SUCH_NAME"]), "None\n");
    assert!(go(&[&env, "PATH"]).starts_with("Some("));
    // Go does not know Devon types: a wrong result is a clear error.
    let wrong = bound("wrong", r#""Int""#, "strings:ToLower");
    let text = fail(&store, &["run", "--target", "go", &wrong, "X"]);
    let end = r#": the bound function gave "x", which is not a value of type Int"#;
    assert!(text.ends_with(end), "{text}");
}

#[test]
fn unison_calls_a_bound_function_and_checks_its_type_when_it_builds() {
    let (_folder, store) = store("unison-bindings");
    let bound = |name: &str, function: &str| {
        let signature = r#"{"kind": "Signature", "params": ["Int"], "result": "Int"}"#;
        let signature = node(&store, signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "unison", "version": "2", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "unison"]);
        external
    };
    let negate = bound("negate", "Int.negate");
    let run = ["run", "--target", "unison"];
    assert_eq!(devon(&store, &[&run[..], &[&negate, "5"]].concat()), "-5\n");
    // Int.toText gives a Text, not an Int.
    let text = bound("text", "Int.toText");
    let text = fail(&store, &[&run[..], &[&text, "5"]].concat());
    assert!(text.contains("but I expected:  Int"), "{text}");
}

#[test]
fn typescript_calls_a_bound_function_and_checks_what_it_gives() {
    let (_folder, store) = store("ts-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "node", "version": "24", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(
            &store,
            &["bind", &external, function, "--target", "typescript"],
        );
        external
    };
    let ts = |args: &[&str]| devon(&store, &[&["run", "--target", "typescript"], args].concat());

    let base = bound("base", "Text", r#""Text""#, "node:path:basename");
    assert_eq!(ts(&[&base, "/a/b.txt"]), "b.txt\n");
    let abs = bound("abs", "Int", r#""Int""#, "Math.abs");
    assert_eq!(ts(&[&abs, "-5"]), "5\n");
    let text = fail(
        &store,
        &["run", "--target", "typescript", &abs, "9007199254740993"],
    );
    assert!(
        text.ends_with(": 9007199254740993 is too big for a JavaScript number"),
        "{text}"
    );
    // `undefined` is None.
    let nothing = bound("nothing", "Text", r#"{"option": "Text"}"#, "clearTimeout");
    assert_eq!(ts(&[&nothing, "x"]), "None\n");
    let wrong = bound("wrong", "Text", r#""Int""#, "node:path:basename");
    let text = fail(&store, &["run", "--target", "typescript", &wrong, "x"]);
    let end = r#": the bound function gave "x", which is not a value of type Int"#;
    assert!(text.ends_with(end), "{text}");
}

#[test]
fn cpp_calls_a_bound_function_and_checks_its_type_when_it_builds() {
    let (_folder, store) = store("cpp-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "cpp", "version": "20", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "cpp"]);
        external
    };
    let cpp = |args: &[&str]| devon(&store, &[&["run", "--target", "cpp"], args].concat());

    let abs = bound("abs", "Int", r#""Int""#, "cstdlib:llabs");
    assert_eq!(cpp(&[&abs, "-5"]), "5\n");
    let show = bound("show", "Int", r#""Text""#, "string:to_string");
    assert_eq!(cpp(&[&show, "42"]), "42\n");
    // An exception is an Err for Result<T, Text>, else an error.
    let parse = bound(
        "parse",
        "Text",
        r#"{"ok": "Int", "error": "Text"}"#,
        "string:stoll",
    );
    assert_eq!(cpp(&[&parse, "7"]), "Ok(7)\n");
    // The text of the exception comes from the C++ library.
    assert!(cpp(&[&parse, "x"]).starts_with("Err(\"stoll"));
    let number = bound("number", "Text", r#""Int""#, "string:stoll");
    let text = fail(&store, &["run", "--target", "cpp", &number, "x"]);
    assert!(
        text.contains(": the bound function failed: stoll"),
        "{text}"
    );
    // to_string gives a text, not an Int: the compiler says so.
    let wrong = bound("wrong", "Int", r#""Int""#, "string:to_string");
    let text = fail(&store, &["run", "--target", "cpp", &wrong, "5"]);
    assert!(text.contains("error"), "{text}");
}

/// A C function for bindings: errno is EINVAL if the text is not a number.
const PARSE_H: &str = r#"#include <errno.h>
#include <stdlib.h>
static long long parse_int(const char *text) {
  char *end;
  errno = 0;
  long long n = strtoll(text, &end, 10);
  if (*text == 0 || *end != 0) errno = EINVAL;
  return n;
}
"#;

#[test]
fn c_calls_a_bound_function_and_checks_its_type_when_it_builds() {
    let (_folder, store) = store("c-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "c", "version": "17", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "c"]);
        external
    };
    let c = |args: &[&str]| devon(&store, &[&["run", "--target", "c"], args].concat());

    let abs = bound("abs", "Int", r#""Int""#, "stdlib.h:llabs");
    assert_eq!(c(&[&abs, "-5"]), "5\n");
    // strlen gives a size_t: it counts bytes.
    let size = bound("size", "Text", r#""Int""#, "string.h:strlen");
    assert_eq!(c(&[&size, "привет"]), "12\n");
    // errno is an Err for Result<T, Text>, else an error.
    let header = std::path::Path::new(&store).with_file_name("parse.h");
    std::fs::write(&header, PARSE_H).unwrap();
    let function = format!("{}:parse_int", header.display());
    let result = r#"{"ok": "Int", "error": "Text"}"#;
    let parse = bound("parse", "Text", result, &function);
    assert_eq!(c(&[&parse, "7"]), "Ok(7)\n");
    assert_eq!(c(&[&parse, "x"]), "Err(\"Invalid argument\")\n");
    let number = bound("number", "Text", r#""Int""#, &function);
    let text = fail(&store, &["run", "--target", "c", &number, "x"]);
    assert!(
        text.ends_with(": the bound function failed: Invalid argument"),
        "{text}"
    );
    // strlen takes a text, not an Int: the compiler says so.
    let wrong = bound("wrong", "Int", r#""Int""#, "string.h:strlen");
    let text = fail(&store, &["run", "--target", "c", &wrong, "5"]);
    assert!(text.contains("error"), "{text}");
}

/// A Zig function for bindings: an error if the text is not a number.
const PARSE_ZIG: &str = r#"const std = @import("std");
pub fn parse(text: []const u8) !i64 {
    return std.fmt.parseInt(i64, text, 10);
}
"#;

#[test]
fn zig_calls_a_bound_function_and_checks_its_type_when_it_builds() {
    let (_folder, store) = store("zig-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "zig", "version": "0.17", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "zig"]);
        external
    };
    let zig = |args: &[&str]| devon(&store, &[&["run", "--target", "zig"], args].concat());
    let result = r#"{"ok": "Int", "error": "Text"}"#;

    let sign = bound("sign", "Int", r#""Bool""#, "math.signbit");
    assert_eq!(zig(&[&sign, "-5"]), "true\n");
    // Its usize result is an Int.
    let count = bound("count", "Text", result, "unicode.utf8CountCodepoints");
    assert_eq!(zig(&[&count, "привет"]), "Ok(6)\n");
    // An error is an Err for Result<T, Text>, else an error.
    let file = std::path::Path::new(&store).with_file_name("parse.zig");
    std::fs::write(&file, PARSE_ZIG).unwrap();
    let function = format!("{}:parse", file.display());
    let parse = bound("parse", "Text", result, &function);
    assert_eq!(zig(&[&parse, "7"]), "Ok(7)\n");
    assert_eq!(zig(&[&parse, "x"]), "Err(\"InvalidCharacter\")\n");
    let number = bound("number", "Text", r#""Int""#, &function);
    let text = fail(&store, &["run", "--target", "zig", &number, "x"]);
    assert!(
        text.ends_with(": the bound function failed: InvalidCharacter"),
        "{text}"
    );
    // isDigit takes a u8, not an i64: the compiler says so.
    let wrong = bound("wrong", "Int", r#""Bool""#, "ascii.isDigit");
    let text = fail(&store, &["run", "--target", "zig", &wrong, "5"]);
    assert!(text.contains("error"), "{text}");
}

#[test]
fn java_calls_a_bound_function_and_checks_what_it_gives() {
    let (_folder, store) = store("java-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "java", "version": "16", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "java"]);
        external
    };
    let java = |args: &[&str]| devon(&store, &[&["run", "--target", "java"], args].concat());

    let abs = bound("abs", "Int", r#""Int""#, "java.lang.Math:abs");
    assert_eq!(java(&[&abs, "-5"]), "5\n");
    // An exception is an Err for Result<T, Text>, else an error.
    let parse = bound(
        "parse",
        "Text",
        r#"{"ok": "Int", "error": "Text"}"#,
        "Integer:parseInt",
    );
    assert_eq!(java(&[&parse, "7"]), "Ok(7)\n");
    assert_eq!(
        java(&[&parse, "x"]),
        r#"Err("For input string: \"x\"")"#.to_owned() + "\n"
    );
    // null is None.
    let env = bound("env", "Text", r#"{"option": "Text"}"#, "System:getenv");
    assert_eq!(java(&[&env, "DEVON_NO_SUCH_NAME"]), "None\n");
    // Java does not know Devon types: a wrong result is a clear error.
    let wrong = bound("wrong", "Int", r#""Int""#, "String:valueOf");
    let text = fail(&store, &["run", "--target", "java", &wrong, "5"]);
    let end = r#": the bound function gave "5", which is not a value of type Int"#;
    assert!(text.ends_with(end), "{text}");
    let missing = bound("missing", "Int", r#""Int""#, "Math:nothing");
    let text = fail(&store, &["run", "--target", "java", &missing, "5"]);
    assert!(
        text.ends_with(": java has no function Math:nothing"),
        "{text}"
    );
}

#[test]
fn csharp_calls_a_bound_function_and_checks_what_it_gives() {
    let (_folder, store) = store("csharp-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "dotnet", "version": "10", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "csharp"]);
        external
    };
    let cs = |args: &[&str]| devon(&store, &[&["run", "--target", "csharp"], args].concat());

    let abs = bound("abs", "Int", r#""Int""#, "System.Math:Abs");
    assert_eq!(cs(&[&abs, "-5"]), "5\n");
    // An exception is an Err for Result<T, Text>, else an error.
    let parse = bound(
        "parse",
        "Text",
        r#"{"ok": "Int", "error": "Text"}"#,
        "Int64:Parse",
    );
    assert_eq!(cs(&[&parse, "7"]), "Ok(7)\n");
    assert!(cs(&[&parse, "x"]).starts_with("Err(\"The input string 'x'"));
    // null is None.
    let env = bound(
        "env",
        "Text",
        r#"{"option": "Text"}"#,
        "Environment:GetEnvironmentVariable",
    );
    assert_eq!(cs(&[&env, "DEVON_NO_SUCH_NAME"]), "None\n");
    // .NET does not know Devon types: a wrong result is a clear error.
    let wrong = bound("wrong", "Int", r#""Int""#, "Convert:ToString");
    let text = fail(&store, &["run", "--target", "csharp", &wrong, "5"]);
    let end = r#": the bound function gave "5", which is not a value of type Int"#;
    assert!(text.ends_with(end), "{text}");
    let missing = bound("missing", "Int", r#""Int""#, "Math:Nothing");
    let text = fail(&store, &["run", "--target", "csharp", &missing, "5"]);
    assert!(
        text.ends_with(": C# has no function Math:Nothing"),
        "{text}"
    );
}

#[test]
fn scala_calls_a_bound_function_and_checks_what_it_gives() {
    let (_folder, store) = store("scala-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "jvm", "version": "17", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(&store, &["bind", &external, function, "--target", "scala"]);
        external
    };
    let scala = |args: &[&str]| devon(&store, &[&["run", "--target", "scala"], args].concat());

    let abs = bound("abs", "Int", r#""Int""#, "java.lang.Math:abs");
    assert_eq!(scala(&[&abs, "-5"]), "5\n");
    // An exception is an Err for Result<T, Text>, else an error.
    let parse = bound(
        "parse",
        "Text",
        r#"{"ok": "Int", "error": "Text"}"#,
        "Integer:parseInt",
    );
    assert_eq!(
        scala(&[&parse, "x"]),
        r#"Err("For input string: \"x\"")"#.to_owned() + "\n"
    );
    // null is None.
    let env = bound("env", "Text", r#"{"option": "Text"}"#, "System:getenv");
    assert_eq!(scala(&[&env, "DEVON_NO_SUCH_NAME"]), "None\n");
    // The JVM does not know Devon types: a wrong result is a clear error.
    let wrong = bound("wrong", "Int", r#""Int""#, "String:valueOf");
    let text = fail(&store, &["run", "--target", "scala", &wrong, "5"]);
    let end = r#": the bound function gave "5", which is not a value of type Int"#;
    assert!(text.ends_with(end), "{text}");
}

#[test]
fn haskell_calls_a_bound_function_and_checks_its_type_when_it_builds() {
    let (_folder, store) = store("haskell-bindings");
    let bound = |name: &str, param: &str, result: &str, function: &str| {
        let signature =
            format!(r#"{{"kind": "Signature", "params": ["{param}"], "result": {result}}}"#);
        let signature = node(&store, &signature);
        let lock = "00".repeat(32);
        let json = format!(
            r#"{{"kind": "External", "package": "base", "version": "4", "symbol": "{name}", "lock": "{lock}", "inputs": ["{signature}"]}}"#
        );
        let external = node(&store, &json);
        devon(
            &store,
            &["bind", &external, function, "--target", "haskell"],
        );
        external
    };
    let hs = |args: &[&str]| devon(&store, &[&["run", "--target", "haskell"], args].concat());

    // A Prelude function needs no module.
    let abs = bound("abs", "Int", r#""Int""#, "abs");
    assert_eq!(hs(&[&abs, "-5"]), "5\n");
    let reverse = bound("reverse", "Text", r#""Text""#, "Data.List:reverse");
    assert_eq!(hs(&[&reverse, "abc"]), "cba\n");
    // `Either String a` is a Result.
    let parse = bound(
        "parse",
        "Text",
        r#"{"ok": "Int", "error": "Text"}"#,
        "Text.Read:readEither",
    );
    assert_eq!(hs(&[&parse, "7"]), "Ok(7)\n");
    assert!(hs(&[&parse, "x"]).starts_with("Err("));
    // reverse gives a text, not an Int: ghc says so.
    let wrong = bound("wrong", "Text", r#""Int""#, "Data.List:reverse");
    let text = fail(&store, &["run", "--target", "haskell", &wrong, "x"]);
    assert!(text.contains("error"), "{text}");
}

#[test]
fn functions_written_as_text_are_saved_run_and_printed_back() {
    let (_folder, store) = store("syntax");
    let text = "fn max(a: Int, b: Int) -> Int = if a < b then b else a\n\
                fn sum_to(n: Int) -> Int = Loop(n, 0, fn(total: Int, i: Int) -> Int = total + i)\n\
                fn biggest(x: Int, y: Int, z: Int) -> Int = max(max(x, y), z)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    let added = devon(&store, &["add", &file]);
    assert_eq!(added.lines().count(), 3, "{added}");
    assert_eq!(devon(&store, &["run", "biggest", "3", "9", "4"]), "9\n");
    assert_eq!(devon(&store, &["run", "sum_to", "4"]), "6\n");
    let printed: Vec<_> = ["max", "sum_to", "biggest"]
        .iter()
        .map(|name| devon(&store, &["print", name]))
        .collect();
    assert_eq!(printed.concat(), format!("{text}\n"));
    // Only the parameters of the function itself are shown next to it.
    assert!(devon(&store, &["deps", "sum_to"]).contains("= sum_to(n)\n"));
    assert!(fail(&store, &["print", "nope"]).contains("no name \"nope\""));
}

#[test]
fn test_runs_only_the_examples_of_changed_code() {
    // An ERP system: a price with tax, and a discount on top of it.
    let (_folder, store) = store("test");
    let source = "fn taxed(amount: Decimal) -> Decimal = Round[2, half_even](amount * Decimal[1.2])\n\
                  fn discount(amount: Decimal) -> Decimal = Round[2, half_even](taxed(amount) * Decimal[0.9])";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    devon(&store, &["example", "--gives", "12", "taxed", "10"]);
    devon(&store, &["example", "--gives", "10.8", "discount", "10"]);
    let all = devon(&store, &["test"]);
    assert!(all.ends_with("2 pass, 0 fail (2 run, 0 kept)\n"), "{all}");
    // The results are kept in the store, so a new run runs nothing.
    let all = devon(&store, &["test"]);
    assert!(all.ends_with("2 pass, 0 fail (0 run, 2 kept)\n"), "{all}");
    // A new tax changes both hashes: both run again, and both fail.
    std::fs::write(&file, source.replace("1.2", "1.25")).unwrap();
    devon(&store, &["add", &file]);
    let text = fail(&store, &["test"]);
    assert!(
        text.contains("taxed: fail [\"10\"] -> 12, got 12.5"),
        "{text}"
    );
    assert!(text.ends_with("0 pass, 2 fail (2 run, 0 kept)"), "{text}");
}

#[test]
fn examples_run_as_code_of_a_target() {
    // A CBT journal: the mood after a note is the mood before plus the
    // change, kept between 0 and 10.
    let (_folder, store) = store("target-examples");
    let source = "fn mood(before: Int, change: Int) -> Int = if before + change < 0 then 0 else if 10 < before + change then 10 else before + change";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    devon(&store, &["example", "--gives", "7", "mood", "5", "2"]);
    devon(&store, &["example", "--gives", "0", "mood", "1", "-3"]);
    devon(&store, &["example", "--gives", "10", "mood", "9", "4"]);
    for target in [
        "rust",
        "python",
        "go",
        "typescript",
        "unison",
        "cpp",
        "java",
        "c",
        "zig",
    ] {
        let all = devon(&store, &["test", "--target", target]);
        assert!(
            all.ends_with("3 pass, 0 fail (3 run, 0 kept)\n"),
            "{target} {all}"
        );
    }
    // A result is kept for each target on its own.
    let all = devon(&store, &["test", "--target", "python"]);
    assert!(all.ends_with("3 pass, 0 fail (0 run, 3 kept)\n"), "{all}");
    let all = devon(&store, &["test"]);
    assert!(all.ends_with("3 pass, 0 fail (3 run, 0 kept)\n"), "{all}");

    // A target that prints more than the result fails the examples.
    devon(&store, &["new-target", "loud"]);
    let folder = std::path::Path::new(&store).with_file_name("targets");
    let file = folder.join("loud/target.txt");
    let templates = std::fs::read_to_string(&file).unwrap();
    let templates = templates.replace(
        "start({params}, {root})",
        "print(\"result:\", end=\" \")\n    start({params}, {root})",
    );
    std::fs::write(&file, templates).unwrap();
    let text = devon(&store, &["examples", "mood", "--target", "loud"]);
    assert!(
        text.contains("fail [\"5\", \"2\"] -> 7, got result: 7"),
        "{text}"
    );
    assert!(text.ends_with("0 pass, 3 fail\n"), "{text}");
    let text = fail(&store, &["test", "--target", "loud"]);
    assert!(text.ends_with("0 pass, 3 fail (0 run, 3 kept)"), "{text}");
}

#[test]
fn update_moves_every_user_of_a_function_when_the_examples_pass() {
    // An IT task manager: the cost of a task comes from its hours.
    let (_folder, store) = store("update");
    let source = "fn base(hours: Int) -> Int = hours * 2\n\
                  fn cost(hours: Int, rate: Int) -> Int = base(hours) * rate\n\
                  fn same(hours: Int) -> Int = hours + hours\n\
                  fn more(hours: Int) -> Int = hours * 3";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    devon(&store, &["example", "--gives", "60", "cost", "3", "10"]);
    let old = devon(&store, &["show", "cost"]);

    // A body that gives more breaks the example of `cost`.
    let text = fail(&store, &["update", "base", "more"]);
    assert!(
        text.contains("cost: fail [\"3\", \"10\"] -> 60, got 90"),
        "{text}"
    );
    assert_eq!(devon(&store, &["show", "cost"]), old);

    // The same result with a new body: `base` and `cost` move.
    let text = devon(&store, &["update", "base", "same"]);
    assert!(text.ends_with("2 names moved\n"), "{text}");
    assert_ne!(devon(&store, &["show", "cost"]), old);
    assert_eq!(devon(&store, &["run", "cost", "3", "10"]), "60\n");
    let all = devon(&store, &["test"]);
    assert!(all.contains("cost: pass"), "{all}");
}

#[test]
fn diff_shows_only_what_changed_in_a_function() {
    // A book editor counts the words of a chapter; then words are split
    // by commas too.
    let (_folder, store) = store("diff");
    let source = "fn words(text: Text) -> Int = Size(Split(text, \" \"))";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    std::fs::write(&file, source.replace("\" \"", "\",\"")).unwrap();
    devon(&store, &["add", &file]);
    let history = devon(&store, &["history", "words"]);
    let old = history
        .lines()
        .next()
        .unwrap()
        .split(' ')
        .next_back()
        .unwrap();
    let text = devon(&store, &["diff", old, "words"]);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert_eq!(lines[0], "at 1.0.1");
    assert!(
        lines[1].starts_with("- ") && lines[1].ends_with(" Text \" \""),
        "{text}"
    );
    assert!(
        lines[2].starts_with("+ ") && lines[2].ends_with(" Text \",\""),
        "{text}"
    );
    assert_eq!(lines[3], "1 changes");
}

#[test]
fn find_lists_the_functions_of_a_type() {
    // An ERP system: an agent looks for a price rule it can reuse.
    let (_folder, store) = store("find");
    let source = "fn taxed(amount: Decimal) -> Decimal = amount * Decimal[1.2]\n\
                  fn discount(amount: Decimal) -> Decimal = amount * Decimal[0.9]\n\
                  fn items(count: Int) -> Int = count + 1\n\
                  type Line = (price: Decimal, count: Int)\n\
                  fn net(line: Line) -> Decimal = line.price * ToDecimal(line.count)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    let text = devon(&store, &["find", "Fn(Decimal) -> Decimal"]);
    assert!(text.contains(" Fn = discount(amount)\n"), "{text}");
    assert!(text.contains(" Fn = taxed(amount)\n"), "{text}");
    assert!(text.ends_with("\n2 found\n"), "{text}");
    assert_eq!(
        devon(&store, &["find", "Fn(Int) -> Int"]).lines().count(),
        2
    );
    let text = devon(&store, &["find", "Fn(Line) -> Decimal"]);
    assert!(text.contains(" Fn = net(line)\n1 found"), "{text}");
}

#[test]
fn clones_lists_code_that_two_functions_repeat() {
    // A bug tracker: `urgent` repeats the rule of `score` instead of
    // calling it. Equal code has one hash, so the repeat is one node.
    let (_folder, store) = store("clones");
    let source = "fn score(severity: Int, votes: Int) -> Int = severity * 10 + votes\n\
                  fn urgent(severity: Int, votes: Int) -> Bool = 50 < severity * 10 + votes";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    let text = devon(&store, &["clones"]);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].ends_with(" Add, read by 2"), "{text}");
    assert_eq!(lines[1], "1 found");
    // Once it has a name, it is not a clone any more.
    let add = lines[0].split_whitespace().next().unwrap();
    devon(&store, &["name", "weight", add]);
    assert_eq!(devon(&store, &["clones"]), "0 found\n");
}

#[test]
fn patterns_finds_a_pipeline_and_a_fold() {
    // An IT task manager: an estimate is a chain of small rules, and a
    // total is a fold over the tasks.
    let (_folder, store) = store("patterns");
    let source = "fn days(weeks: Int) -> Int = weeks * 5\n\
                  fn hours(days: Int) -> Int = days * 8\n\
                  fn padded(hours: Int) -> Int = hours + 4\n\
                  fn estimate(weeks: Int) -> Int = padded(hours(days(weeks)))\n\
                  fn total(tasks: List<Int>) -> Int = Fold(tasks, 0, fn(sum: Int, task: Int) -> Int = sum + task)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    let text = devon(&store, &["patterns"]);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(
        lines[0].starts_with("fold: ") && lines[0].ends_with(" Fold"),
        "{text}"
    );
    assert!(
        lines[1].starts_with("pipeline: ") && lines[1].ends_with(" Call"),
        "{text}"
    );
    assert_eq!(lines[2], "2 found");
}

#[test]
fn match_finds_every_place_with_the_tax_rule() {
    // An ERP system: the tax rate changes, so an agent looks for every
    // place that adds tax, whatever the price is made of.
    let (_folder, store) = store("match");
    let source = "fn with_tax(price: Decimal) -> Decimal = price * Decimal[1.2]\n\
                  fn shirt(count: Int) -> Decimal = ToDecimal(count) * Decimal[1.2]\n\
                  fn shoes(price: Decimal) -> Decimal = (price + Decimal[5]) * Decimal[1.2]\n\
                  fn gift(price: Decimal) -> Decimal = price * Decimal[1.1]";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    let text = devon(&store, &["match", "with_tax"]);
    let lines: Vec<_> = text.lines().collect();
    // The rule itself, `shirt` and `shoes`; not `gift`.
    assert_eq!(lines.len(), 4, "{text}");
    assert!(
        lines[..3].iter().all(|line| line.ends_with(" Mul")),
        "{text}"
    );
    assert_eq!(lines[3], "3 found");
}

#[test]
fn draw_writes_a_draw_io_file_that_keeps_its_ids() {
    // A book editor: a chapter is long when it has many words. The
    // author draws the rule, adds more code, and draws it again.
    let (_folder, store) = store("draw");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "fn words(text: Text) -> Int = Size(Split(text, \" \"))\n\
         fn long(text: Text) -> Bool = 300 < words(text)",
    )
    .unwrap();
    devon(&store, &["add", &file]);
    let first = devon(&store, &["draw", "long"]);
    assert!(
        first.starts_with("<mxfile>") && first.ends_with("</mxfile>\n"),
        "{first}"
    );
    assert!(
        first.contains(r#"value="Fn = words(text)" style="shape=process;"#),
        "{first}"
    );
    assert!(!first.contains("Split"), "{first}");
    std::fs::write(&file, "fn title(text: Text) -> Text = text").unwrap();
    devon(&store, &["add", &file]);
    assert_eq!(devon(&store, &["draw", "long"]), first);
    assert!(devon(&store, &["draw", "long", "--depth", "1"]).contains(r#"value="Split""#));
}

#[test]
fn draw_systems_shows_groups_of_functions() {
    // A CBT journal: mood rules read one level; sleep is apart.
    let (_folder, store) = store("systems");
    let source = "fn level(mood: Int) -> Int = mood * 10\n\
                  fn good(mood: Int) -> Bool = 50 < level(mood)\n\
                  fn bad(mood: Int) -> Bool = level(mood) < 20\n\
                  fn rested(hours: Int) -> Bool = 7 < hours";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    let all = devon(&store, &["draw", "--systems"]);
    assert_eq!(all.matches(r#"vertex="1""#).count(), 2, "{all}");
    assert!(all.contains(r#"value="bad, good, level""#), "{all}");
    assert!(all.contains(r#"value="rested""#), "{all}");
    let one = devon(&store, &["draw", "--system", "good"]);
    assert_eq!(one.matches(r#"vertex="1""#).count(), 3, "{one}");
    assert_eq!(one.matches(r#"edge="1""#).count(), 2, "{one}");
    assert_eq!(
        fail(&store, &["draw"]),
        "error: give one of: a name, --systems, --system <name>"
    );
}

#[test]
fn draw_colors_what_changed() {
    // An IT task manager: the team adds more spare hours to an
    // estimate, and the reviewer sees the change on the drawing.
    let (_folder, store) = store("draw-diff");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, "fn estimate(days: Int) -> Int = days * 8 + 4").unwrap();
    let added = devon(&store, &["add", &file]);
    let old = added.trim().split(" -> ").nth(1).unwrap().to_owned();
    std::fs::write(&file, "fn estimate(days: Int) -> Int = days * 8 + 6").unwrap();
    devon(&store, &["add", &file]);
    let xml = devon(&store, &["draw", &old, "estimate"]);
    // The new constant, `Add` and the function.
    assert_eq!(xml.matches("fillColor").count(), 3, "{xml}");
    assert!(xml.contains(r#"value="Int 6" style="fillColor"#), "{xml}");
    assert!(xml.contains(r#"value="Mul" style="rounded"#), "{xml}");
}

#[test]
fn optimize_computes_the_tax_rate_once() {
    // An ERP system: the tax rate is written as base plus tax. The
    // optimizer computes it once; the price and its example stay.
    let (_folder, store) = store("optimize");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "fn price(amount: Decimal) -> Decimal = amount * (Decimal[1] + Decimal[0.2])",
    )
    .unwrap();
    devon(&store, &["add", &file]);
    devon(&store, &["example", "--gives", "12", "price", "10"]);
    let moved = devon(&store, &["optimize", "price"]);
    assert!(moved.ends_with("1 names moved\n"), "{moved}");
    assert_eq!(
        devon(&store, &["print", "price"]),
        "fn price(amount: Decimal) -> Decimal = amount * Decimal[1.2]\n"
    );
    assert_eq!(devon(&store, &["run", "price", "10"]), "12\n");
    assert_eq!(
        devon(&store, &["optimize", "price"]),
        "price is optimized\n"
    );
}

#[test]
fn a_fold_of_ints_is_an_iterator_fold_in_rust() {
    // An IT task manager: the hours of all tasks, in the interpreter
    // and as Rust, where the fold is `iter().try_fold()`.
    let (_folder, store) = store("fold");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "fn hours(tasks: List<Int>) -> Int = Fold(tasks, 0, fn(sum: Int, days: Int) -> Int = sum + days * 8)",
    )
    .unwrap();
    devon(&store, &["add", &file]);
    assert_eq!(same(&store, &["rust"], &["hours", "[1, 2, 3]"]), "48");
    assert_eq!(same(&store, &["rust"], &["hours", "[]"]), "0");
    let text = same(&store, &["rust"], &["hours", "[9223372036854775807]"]);
    assert!(
        text.ends_with("the result does not fit in its type"),
        "{text}"
    );
    let source = std::fs::read_dir(
        std::path::Path::new(&store)
            .parent()
            .unwrap()
            .join("build/src/bin"),
    )
    .unwrap()
    .map(|file| std::fs::read_to_string(file.unwrap().path()).unwrap())
    .collect::<String>();
    assert!(source.contains("items.iter().try_fold("), "{source}");
}

#[test]
fn the_quick_start_of_the_readme_works() {
    // Each command of the block, after the clone and the build, must
    // print what its comment says.
    let readme = include_str!("../../../README.md");
    let block = readme.split("## Quick start").nth(1).unwrap();
    let block = block
        .split("```sh\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let (folder, store) = store("quick-start");
    let mut checked = 0;
    for line in block.lines().filter(|line| !line.starts_with("git clone")) {
        let (command, want) = line.split_once("  # ").unwrap_or((line, ""));
        let command = command.replace("target/debug/devon", r#""$DEVON" --store "$STORE""#);
        let printed = output(
            Command::new("sh")
                .args(["-c", &command])
                .current_dir(folder.path())
                .env("DEVON", DEVON)
                .env("STORE", &store),
        );
        if !want.is_empty() {
            assert_eq!(printed.trim(), want.trim(), "{line}");
            checked += 1;
        }
    }
    assert_eq!(checked, 3);
}

#[test]
fn the_money_demo_gives_the_same_cents_in_four_languages() {
    // An ERP system: one price rule, written once.
    let (_folder, store) = store("money-demo");
    let printed = script("demo-money.sh", &store);
    let want = [
        ("total 19.99 3 0.19", "71.36 EUR"),
        // A half cent goes to the even cent.
        ("total 0.125 1 0", "0.12 EUR"),
        ("total 0.135 1 0", "0.14 EUR"),
    ];
    let lines: Vec<_> = printed.lines().collect();
    assert_eq!(lines.len(), want.len(), "{printed}");
    for (line, (case, cents)) in lines.iter().zip(want) {
        let runs =
            ["interpreter", "python", "go", "typescript"].map(|run| format!("{run} {cents}"));
        assert_eq!(*line, format!("{case}: {}", runs.join(", ")));
    }
}

#[test]
fn a_generic_function_works_for_any_type_in_the_interpreter_and_in_every_target() {
    // A CBT journal: the last mood is the last item of a list of any
    // type, and a tag is found in a list of any type.
    let (_folder, store) = store("generic");
    let source = "fn latest(items: List<A>) -> Option<A> = Get(items, Size(items) - 1)\n\
                  fn has(items: List<A>, x: A) -> Bool = Fold(items, 1 < 0, fn(found: Bool, item: A) -> Bool = found || item == x)\n\
                  fn last_mood(moods: List<Int>) -> Option<Int> = latest(moods)\n\
                  fn tagged(tags: List<Text>, tag: Text) -> Bool = has(tags, tag)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    let added = devon(&store, &["add", &file]);
    assert_eq!(every(&store, &["last_mood", "[3, 7]"]), "Some(7)");
    assert_eq!(every(&store, &["last_mood", "[]"]), "None");
    assert_eq!(
        every(&store, &["tagged", r#"["sleep", "work"]"#, "work"]),
        "true"
    );
    assert_eq!(every(&store, &["tagged", "[]", "work"]), "false");
    let printed: Vec<_> = ["latest", "has", "last_mood", "tagged"]
        .iter()
        .map(|name| devon(&store, &["print", name]))
        .collect();
    assert_eq!(printed.concat(), format!("{source}\n"));
    // Other parameter names give the same hash.
    let renamed = source.replace("items", "list").replace("found", "seen");
    std::fs::write(&file, &renamed).unwrap();
    assert_eq!(devon(&store, &["add", &file]), added);
    // A type parameter is only equal to itself, and a program needs
    // real types.
    std::fs::write(&file, "fn bad(x: A) -> A = x + 1").unwrap();
    let text = fail(&store, &["add", &file]);
    assert!(
        text.contains("does not work when input 0 is A, at \"x + 1\" in bad"),
        "{text}"
    );
    let text = fail(&store, &["run", "latest", "[1]"]);
    assert_eq!(text, "error: a value of type List<A> cannot be an argument");
}

#[test]
fn a_variant_runs_only_its_branch_in_the_interpreter_and_in_every_target() {
    // A bug tracker: a bug is open, with who works on it, or fixed in a
    // version.
    let (_folder, store) = store("variants");
    let source = "fn fixed(version: Int) -> Enum<Text, Int> = Case[1, Enum<Text, Int>](version)\n\
                  fn label(state: Enum<Text, Int>) -> Text = Switch(state, fn(who: Text) -> Text = who, fn(version: Int) -> Text = Show(version))";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    assert_eq!(every(&store, &["fixed", "4"]), "1(4)");
    assert_eq!(every(&store, &["label", r#"0("ann")"#]), "ann");
    assert_eq!(every(&store, &["label", "1(4)"]), "4");
    let text = every(&store, &["label", "2(4)"]);
    assert!(
        text.ends_with("is not a value of type Enum<Text, Int>"),
        "{text}"
    );
    let printed: Vec<_> = ["fixed", "label"]
        .iter()
        .map(|name| devon(&store, &["print", name]))
        .collect();
    assert_eq!(printed.concat(), format!("{source}\n"));
}

#[test]
fn a_function_calls_itself_in_the_interpreter_and_in_every_target() {
    // Tasks of an IT task manager: a task of level n has two tasks of
    // level n - 1 under it, so a level-n task has 2^(n + 1) - 1 tasks.
    let (_folder, store) = store("recursion");
    let source = "fn tasks(level: Int) -> Int = if level < 1 then 1 else 1 + tasks(level - 1) + tasks(level - 1)\n\
                fn depth(n: Int) -> Int = if n < 1 then 0 else 1 + depth(n - 1)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    assert_eq!(every(&store, &["tasks", "10"]), "2047");
    assert_eq!(every(&store, &["depth", "999"]), "999");
    // 1000 calls inside each other at most: the same error everywhere.
    let text = every(&store, &["depth", "1000"]);
    assert!(text.ends_with(": the calls go too deep"), "{text}");
    let printed: Vec<_> = ["tasks", "depth"]
        .iter()
        .map(|name| devon(&store, &["print", name]))
        .collect();
    assert_eq!(printed.concat(), format!("{source}\n"));
}

/// Bug tracker: a typo in the data of a node says where it is.
#[test]
fn a_typo_in_node_data_gives_its_line() {
    let (_folder, store) = store("bad-data");
    let text = "fn severity(bug: (Text, Int)) -> Int = Field[1](bug)\n\
                fn title(bug: (Text, Int)) -> Text = Field[O](bug)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    let error = fail(&store, &["add", &file]);
    assert!(
        error.starts_with("error: line 2: want data of Field ("),
        "{error}"
    );
    assert!(error.ends_with("at \"[O](bug)\" in title"), "{error}");
}

/// ERP: an order names its fields; the names change no hash and no code.
#[test]
fn tuple_fields_have_names_outside_the_hash() {
    let (_folder, store) = store("fields");
    let named = "fn net(order: (price: Decimal, count: Int, tax: Decimal)) -> Decimal = order.price * ToDecimal(order.count)";
    let plain =
        "fn plain(o: (Decimal, Int, Decimal)) -> Decimal = Field[0](o) * ToDecimal(Field[1](o))";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, format!("{named}\n{plain}")).unwrap();
    let added = devon(&store, &["add", &file]);
    let hashes: Vec<_> = added
        .lines()
        .map(|line| line.split(" -> ").nth(1))
        .collect();
    assert_eq!(hashes[0], hashes[1], "{added}");
    assert_eq!(devon(&store, &["print", "net"]).trim_end(), named);
    assert_eq!(devon(&store, &["print", "plain"]).trim_end(), plain);
    let shown = devon(&store, &["show", "net"]);
    assert!(
        shown.contains(r#"{"name":"net","params":["order"]}"#),
        "{shown}"
    );
    let order = "(2.50, 3, 0.19)";
    assert_eq!(devon(&store, &["run", "net", order]), "7.5\n");
    for target in ["python", "go", "typescript"] {
        assert_eq!(
            devon(&store, &["run", "--target", target, "net", order]),
            "7.5\n"
        );
    }
}

/// ERP: an order type is named once and used by many functions.
#[test]
fn a_type_name_is_a_record_next_to_the_code() {
    let (_folder, store) = store("types");
    let typed = "type Order = (price: Decimal, count: Int)
fn net(order: Order) -> Decimal = order.price * ToDecimal(order.count)
fn orders(items: List<Order>) -> Int = Size(items)";
    let plain = "fn plain(o: (Decimal, Int)) -> Decimal = Field[0](o) * ToDecimal(Field[1](o))";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, format!("{typed}\n{plain}")).unwrap();
    let added = devon(&store, &["add", &file]);
    let hashes: Vec<_> = added
        .lines()
        .map(|line| line.split(" -> ").nth(1))
        .collect();
    assert_eq!(hashes.len(), 3, "{added}");
    assert_eq!(hashes[0], hashes[2], "{added}");
    let printed = ["Order", "net", "orders"].map(|name| devon(&store, &["print", name]));
    assert_eq!(printed.concat().trim_end(), typed);
    assert_eq!(devon(&store, &["run", "net", "(2.50, 3)"]), "7.5\n");
    assert_eq!(
        devon(&store, &["run", "--target", "python", "net", "(2.50, 3)"]),
        "7.5\n"
    );
}

/// CBT journal: the whole codebase as one text, read into a new store.
#[test]
fn print_all_moves_a_codebase_as_text() {
    let (_other, copy) = store("print-all-copy");
    let (_folder, store) = store("print-all");
    let text = r#"type Entry = (mood: Int, thought: Text)
fn worse(e: Entry) -> Bool = e.mood < 4
fn alarm(e: Entry) -> Text = if worse(e) then "call" else "ok"
example alarm((2, "bad day")) = call"#;
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    let all = devon(&store, &["print", "--all"]);
    assert_eq!(all.trim_end(), text);
    let file = format!("{copy}.dv");
    std::fs::create_dir_all(std::path::Path::new(&copy).parent().unwrap()).unwrap();
    std::fs::write(&file, &all).unwrap();
    assert_eq!(
        devon(&copy, &["add", &file]),
        devon(&store, &["add", &file])
    );
    assert_eq!(devon(&copy, &["print", "--all"]), all);
    assert!(fail(&copy, &["print"]).contains("give a name or --all"));
}

/// ERP: who uses the rate 100? Only the nearest named rules, not
/// every small node between them.
#[test]
fn named_dependents_stop_at_names() {
    let (_folder, store) = store("named-dependents");
    let text = "fn cents(x: Int) -> Int = x * 100
fn bill(x: Int) -> Int = cents(x) + 5
fn percent(x: Int) -> Int = x * 100 + 0";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    let hundred = devon(&store, &["add-node", r#"{"kind": "Int", "value": 100}"#]);
    let text = devon(&store, &["dependents", hundred.trim(), "--names"]);
    assert!(text.contains(" Fn = cents(x)\n"), "{text}");
    assert!(text.contains(" Fn = percent(x)\n"), "{text}");
    assert!(!text.contains("bill"), "{text}");
    assert!(text.ends_with("2 found\n"), "{text}");
}

/// Story editor: a book of n chapters counts words and pages by
/// reading the fields of the book of n - 1 chapters.
#[test]
fn fields_of_a_self_call_have_names() {
    let (_folder, store) = store("self-fields");
    let text = "fn book(n: Int) -> (words: Int, pages: Int) = if n < 1 then Tuple(0, 0) else Tuple(book(n - 1).words + 100, book(n - 1).pages + 1)";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    assert_eq!(devon(&store, &["print", "book"]).trim_end(), text);
    assert_eq!(devon(&store, &["run", "book", "3"]), "(300, 3)\n");
    for target in ["python", "go"] {
        let got = devon(&store, &["run", "--target", target, "book", "3"]);
        assert_eq!(got, "(300, 3)\n", "{target}");
    }
}

/// IT task manager: examples live in the file next to the code.
#[test]
fn examples_in_a_file_are_saved_and_run() {
    let (_folder, store) = store("text-examples");
    let text = "fn late(days: Int, limit: Int) -> Bool = limit < days
example late(3, 5) = false
example late(9, 5) = true";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    assert_eq!(devon(&store, &["print", "late"]).trim_end(), text);
    let tested = devon(&store, &["test"]);
    assert!(tested.contains("2 pass, 0 fail"), "{tested}");
    std::fs::write(&file, "example late(1, 5) = true").unwrap();
    let error = fail(&store, &["add", &file]);
    assert!(error.contains("line 1: example fail"), "{error}");
    // A file with an error changes nothing, so the good line is not kept.
    std::fs::write(&file, "fn late(a: Int, b: Int) -> Bool = a < b / 2").unwrap();
    fail(&store, &["add", &file]);
    assert_eq!(devon(&store, &["print", "late"]).trim_end(), text);
}

/// ERP: the error of a price file says where to look.
#[test]
fn an_error_in_a_file_tells_the_place() {
    let (_folder, store) = store("text-errors");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    let good = "fn net(price: Decimal, count: Int) -> Decimal = price * ToDecimal(count)";
    let bad = "fn gross(price: Decimal, count: Int) -> Decimal =\n  net(price, count) * count";
    std::fs::write(&file, format!("{good}\n{bad}")).unwrap();
    let error = fail(&store, &["add", &file]);
    let want = r#"line 3: Mul: input 1 must be Decimal, but it is Int, at "net(price, count) * count" in gross"#;
    assert!(error.contains(want), "{error}");
}

/// ERP: a discount from some count on, for an open order.
#[test]
fn every_comparison_works_in_text_and_in_targets() {
    let (_folder, store) = store("comparisons");
    let text = "fn discount(count: Int, limit: Int, state: Text) -> Bool = count >= limit && count <= 100 && state != \"closed\"
fn late(days: Int) -> Bool = days > 30";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    let printed = ["discount", "late"].map(|name| devon(&store, &["print", name]));
    assert_eq!(printed.concat().trim_end(), text);
    for target in ["interpreter", "python", "go"] {
        let mut args = vec!["run"];
        if target != "interpreter" {
            args.extend(["--target", target]);
        }
        let run = |rest: &[&str]| devon(&store, &[&args[..], rest].concat());
        for (count, state, want) in [
            ("10", "open", "true\n"),
            ("9", "open", "false\n"),
            ("100", "open", "true\n"),
            ("101", "open", "false\n"),
            ("10", "closed", "false\n"),
        ] {
            assert_eq!(run(&["discount", count, "10", state]), want, "{target}");
        }
        assert_eq!(run(&["late", "30"]), "false\n", "{target}");
        assert_eq!(run(&["late", "31"]), "true\n", "{target}");
    }
}

/// Bug tracker: a bug is open for some days or closed with a reason.
#[test]
fn case_names_are_labels_next_to_the_code() {
    let (_folder, store) = store("cases");
    let text = r#"type State = Enum<open: Int, closed: Text>
fn close(why: Text) -> State = closed(why)
fn age(s: State) -> Int = Switch(s, fn(days: Int) -> Int = days, fn(why: Text) -> Int = 0)"#;
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    let printed = ["State", "close", "age"].map(|name| devon(&store, &["print", name]));
    assert_eq!(printed.concat().trim_end(), text);
    for target in ["interpreter", "python", "go"] {
        let mut args = vec!["run"];
        if target != "interpreter" {
            args.extend(["--target", target]);
        }
        let run = |name, arg| devon(&store, &[&args[..], &[name, arg]].concat());
        assert_eq!(run("close", "late"), "1(\"late\")\n", "{target}");
        assert_eq!(run("age", "0(4)"), "4\n", "{target}");
    }
}

/// Bug tracker: fields of a call, not only of a parameter.
#[test]
fn fields_of_a_call_have_names() {
    let (_folder, store) = store("call-fields");
    let text = r#"type Bug = (title: Text, owner: (name: Text, team: Text))
fn bug(title: Text) -> Bug = Tuple(title, Tuple("ann", "core"))
fn team(title: Text) -> Text = bug(title).owner.team"#;
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, text).unwrap();
    devon(&store, &["add", &file]);
    let printed = ["Bug", "bug", "team"].map(|name| devon(&store, &["print", name]));
    assert_eq!(printed.concat().trim_end(), text);
    assert_eq!(devon(&store, &["run", "team", "crash"]), "core\n");
    for target in ["python", "go"] {
        assert_eq!(
            devon(&store, &["run", "--target", target, "team", "crash"]),
            "core\n"
        );
    }
}

#[test]
fn patterns_finds_decorator_command_and_template_method() {
    // An IT task manager: a rule that adds a day to any estimate, a list
    // of estimate rules, and a report with fixed steps around a rule.
    let (_folder, store) = store("more-patterns");
    let source = "fn padded(rule: Fn(Int) -> Int) -> Fn(Int) -> Int = fn(days: Int) -> Int = rule(days) + 1\n\
                  fn double(days: Int) -> Int = days * 2\n\
                  fn rules(days: Int) -> List<Fn(Int) -> Int> = List[Fn(Int) -> Int](double)\n\
                  fn report(rule: Fn(Int) -> Int, weeks: Int) -> Int = rule(weeks * 5) + 2";
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, source).unwrap();
    devon(&store, &["add", &file]);
    let text = devon(&store, &["patterns"]);
    let found: Vec<_> = text.lines().map(|line| line.split(':').next()).collect();
    assert_eq!(
        found,
        [
            Some("command"),
            Some("decorator"),
            Some("strategy"),
            Some("strategy"),
            Some("template method"),
            Some("5 found")
        ],
        "{text}"
    );
}

#[test]
fn import_check_compares_old_code_and_the_graph() {
    // An ERP system: a line total moves from an old shell script into
    // the graph. It is accepted only if both give every example.
    let (_folder, store) = store("import");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(
        &file,
        "fn line_total(price: Int, count: Int) -> Int = price * count",
    )
    .unwrap();
    devon(&store, &["add", &file]);
    devon(
        &store,
        &["example", "--gives", "30", "line_total", "10", "3"],
    );
    devon(&store, &["example", "--gives", "0", "line_total", "7", "0"]);
    let old = |rule: &str| format!("echo $(( $0 {rule} $1 ))");
    let good = devon(
        &store,
        &["import-check", "line_total", "--", "sh", "-c", &old("*")],
    );
    assert!(good.ends_with("2 pass, 0 fail\n"), "{good}");
    let bad = fail(
        &store,
        &["import-check", "line_total", "--", "sh", "-c", &old("+")],
    );
    assert!(bad.contains("old code gave 13"), "{bad}");
}

#[test]
fn a_late_target_flag_gives_a_clear_error() {
    // Bug tracker: a person puts --target at the end, as with most tools.
    let (_folder, store) = store("late-flag");
    let file = format!("{store}.dv");
    std::fs::create_dir_all(std::path::Path::new(&store).parent().unwrap()).unwrap();
    std::fs::write(&file, "fn priority(votes: Int) -> Int = votes * 2").unwrap();
    devon(&store, &["add", &file]);
    let text = fail(&store, &["run", "priority", "3", "--target", "python"]);
    assert!(text.contains("put --target before the name"), "{text}");
    assert_eq!(
        devon(&store, &["run", "--target", "python", "priority", "3"]),
        "6\n"
    );
}
