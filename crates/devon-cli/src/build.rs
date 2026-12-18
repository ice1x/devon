//! Run generated code: Rust through cargo, a data target by its own
//! run command.
//!
//! All Rust programs live in one cargo project, one file each, named by the
//! hash of the program. They share one target folder, so the runtime
//! is built once.

use crate::target::Target;
use devon_core::Hash;
use devon_store::Result;
use std::{env::consts::EXE_SUFFIX, fs, path::Path, process::Command};

/// Where this tool was built from: generated code uses `devon-eval`.
const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Build the program if its source is new, then run it.
pub fn run(folder: &Path, program: Hash, source: &str, args: &[String]) -> Result<String> {
    let name = format!("p{program}");
    let file = folder.join(format!("src/bin/{name}.rs"));
    let built = folder.join(format!("target/release/{name}{EXE_SUFFIX}"));
    // The same source is built once.
    if fs::read_to_string(&file).ok().as_deref() != Some(source) || !built.exists() {
        let (manifest, lock) = (folder.join("Cargo.toml"), folder.join("Cargo.lock"));
        fs::create_dir_all(folder.join("src/bin"))?;
        fs::write(
            &manifest,
            format!(
                "[package]\nname = \"devon-build\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n\
             [dependencies]\ndevon-eval = {{ path = {:?} }}\n\n[workspace]\n",
                format!("{SOURCE}/crates/devon-eval")
            ),
        )?;
        // Use the same versions of other crates as this tool.
        if !lock.exists() {
            fs::copy(format!("{SOURCE}/Cargo.lock"), lock).ok();
        }
        fs::write(&file, source)?;
        let mut cargo = Command::new("cargo");
        cargo.args(["build", "--release", "--quiet", "--bin", &name]);
        cargo.arg("--manifest-path").arg(manifest);
        let cargo = cargo
            .arg("--target-dir")
            .arg(folder.join("target"))
            .output();
        let cargo = cargo.map_err(|error| format!("compiled mode needs cargo: {error}"))?;
        if !cargo.status.success() {
            let error = String::from_utf8_lossy(&cargo.stderr);
            return Err(format!("cargo did not build the program:\n{error}").into());
        }
    }
    output(Command::new(built).args(args).output()?)
}

/// Write the source of a program in a data target, then run it.
pub fn script(
    folder: &Path,
    target: &Target,
    name: &str,
    source: &str,
    args: &[String],
) -> Result<String> {
    let folder = folder.join(&target.name);
    let file = folder.join(format!("{name}.{}", target.extension()?));
    fs::create_dir_all(&folder)?;
    fs::write(&file, source)?;
    let command = target.command(&file)?;
    let (program, words) = command
        .split_first()
        .ok_or("a target needs a run command")?;
    let run = Command::new(program).args(words).args(args).output();
    output(run.map_err(|error| format!("{program}: {error}"))?)
}

/// What a program printed, or its error text.
fn output(run: std::process::Output) -> Result<String> {
    let text = |bytes| String::from_utf8_lossy(bytes).trim_end().to_owned();
    match run.status.success() {
        true => Ok(text(&run.stdout)),
        false => Err(text(&run.stderr).into()),
    }
}
