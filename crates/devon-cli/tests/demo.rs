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

fn demo(store: &str) -> String {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../demo.sh");
    output(
        Command::new("sh")
            .arg(script)
            .env("DEVON", DEVON)
            .env("DEVON_STORE", store),
    )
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
