use crate::{At, Done, failed};
use oaktree_crypto::{HashDomain, ObjectId, hash_chunks};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SOURCES: [&str; 5] = [".cargo", "Cargo.toml", "Cargo.lock", "crates", "rust-toolchain.toml"];
const CPU: &str = "x86-64-v2";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub package: String,
    pub name: String,
    pub target: String,
}

pub fn shipped() -> Vec<Program> {
    let program = |package: &str, name: &str, target: &str| Program {
        package: package.to_string(),
        name: name.to_string(),
        target: target.to_string(),
    };
    const USUAL: &str = "x86_64-unknown-linux-gnu";
    const ALONE: &str = "x86_64-unknown-linux-musl";
    vec![
        program("oaktree-programs", "oak", USUAL),
        program("oaktree-guest", "oak-guest", ALONE),
        program("oaktree-programs", "oak-runner", USUAL),
        program("oaktree-programs", "oak-server", USUAL),
    ]
}

fn gather(place: &Path, found: &mut Vec<PathBuf>) -> Done<()> {
    if place.is_dir() {
        for entry in fs::read_dir(place).at(place)? {
            let path = entry.at(place)?.path();
            if path.file_name().is_some_and(|name| name != "target") {
                gather(&path, found)?;
            }
        }
    } else if place.is_file() {
        found.push(place.to_path_buf());
    }
    Ok(())
}

pub fn sources(root: &Path) -> Done<Vec<PathBuf>> {
    let mut found = Vec::new();
    for name in SOURCES {
        gather(&root.join(name), &mut found)?;
    }
    let mut inner: Vec<PathBuf> =
        found.iter().filter_map(|path| path.strip_prefix(root).ok()).map(Path::to_path_buf).collect();
    inner.sort();
    Ok(inner)
}

pub fn fingerprint(root: &Path) -> Done<ObjectId> {
    let mut parts = Vec::new();
    for path in sources(root)? {
        let bytes = fs::read(root.join(&path)).at(&path)?;
        parts.push(path.as_os_str().as_encoded_bytes().to_vec());
        parts.push(hash_chunks(HashDomain::Artifact, &[&bytes]).as_bytes().to_vec());
    }
    let parts: Vec<Vec<u8>> = parts
        .into_iter()
        .flat_map(|part| [(part.len() as u64).to_le_bytes().to_vec(), part])
        .collect();
    let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    Ok(hash_chunks(HashDomain::Artifact, &parts))
}

pub fn copy_sources(from: &Path, to: &Path) -> Done<()> {
    for path in sources(from)? {
        let place = to.join(&path);
        if let Some(folder) = place.parent() {
            fs::create_dir_all(folder).at(folder)?;
        }
        fs::copy(from.join(&path), &place).at(&path)?;
    }
    Ok(())
}

fn cargo_home() -> Done<PathBuf> {
    let set = |name: &str| std::env::var_os(name).map(PathBuf::from);
    match set("CARGO_HOME").or_else(|| set("HOME").map(|home| home.join(".cargo"))) {
        Some(home) => Ok(home),
        None => failed("set CARGO_HOME"),
    }
}

fn flags(root: &Path, work: &Path) -> Done<(OsString, OsString)> {
    let home = cargo_home()?;
    let (mut rust, mut c) = (OsString::from("-Ctarget-cpu="), OsString::new());
    rust.push(CPU);
    for (from, to) in [(home.as_path(), "/cargo"), (work, "/work"), (root, "/oak")] {
        rust.push("\u{1f}--remap-path-prefix=");
        rust.push(from);
        rust.push("=");
        rust.push(to);
        c.push(" -ffile-prefix-map=");
        c.push(from);
        c.push("=");
        c.push(to);
    }
    Ok((rust, c))
}

pub fn rust_version() -> Done<String> {
    let rustc = Command::new("rustc").arg("--version").output().at(Path::new("rustc"))?;
    Ok(String::from_utf8_lossy(&rustc.stdout).trim().to_string())
}

pub fn build(root: &Path, work: &Path, programs: &[Program]) -> Done<Vec<PathBuf>> {
    let root = root.canonicalize().at(root)?;
    fs::create_dir_all(work).at(work)?;
    let work = work.canonicalize().at(work)?;
    let (rust, c) = flags(&root, &work)?;
    let mut targets: Vec<&str> = programs.iter().map(|program| program.target.as_str()).collect();
    targets.sort_unstable();
    targets.dedup();
    for target in targets {
        let mut cargo = Command::new("cargo");
        cargo.args(["build", "--release", "--locked", "--target", target, "--target-dir"]);
        cargo.arg(&work);
        for program in programs.iter().filter(|program| program.target == target) {
            cargo.args(["-p", &program.package, "--bin", &program.name]);
        }
        let done = cargo
            .current_dir(&root)
            .env_remove("RUSTFLAGS")
            .env("RUSTC_WRAPPER", "")
            .env("RUSTC_WORKSPACE_WRAPPER", "")
            .env("CARGO_ENCODED_RUSTFLAGS", &rust)
            .env("CFLAGS", &c)
            .env("CXXFLAGS", &c)
            .env("CARGO_INCREMENTAL", "0")
            .env("CARGO_PROFILE_RELEASE_STRIP", "symbols")
            .env("SOURCE_DATE_EPOCH", "0")
            .stdin(Stdio::null())
            .status()
            .at(Path::new("cargo"))?;
        if !done.success() {
            return failed(format!("the build for {target} failed"));
        }
    }
    Ok(programs
        .iter()
        .map(|program| work.join(&program.target).join("release").join(&program.name))
        .collect())
}
