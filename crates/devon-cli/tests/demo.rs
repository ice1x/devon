//! Runs `demo.sh` with the real `devon` tool and a drevo store on disk.

use std::process::Command;

const DEVON: &str = env!("CARGO_BIN_EXE_devon");

/// A new empty folder for one test.
fn store(test: &str) -> String {
    let folder = std::env::temp_dir().join(format!("devon-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder.join("db").to_str().unwrap().to_owned()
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

#[test]
fn the_demo_programs_give_correct_results() {
    let store = store("demo");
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
    let store = store("demo-change");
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
