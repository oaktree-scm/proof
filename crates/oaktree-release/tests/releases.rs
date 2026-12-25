use oaktree_crypto::HybridKeypair;
use oaktree_release::build::{Program, fingerprint, shipped};
use oaktree_release::manifest::{Manifest, make, reproduce, sign, verify};
use oaktree_release::parts::list_parts;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

type Any<T> = Result<T, Box<dyn std::error::Error>>;

fn toy(root: &Path) -> Any<Vec<Program>> {
    let files = [
        ("Cargo.toml", "[workspace]\nresolver = \"3\"\nmembers = [\"crates/toy\"]\n"),
        (
            "crates/toy/Cargo.toml",
            "[package]\nname = \"toy\"\nversion = \"1.2.3\"\nedition = \"2024\"\n",
        ),
        (
            "crates/toy/src/main.rs",
            "fn main() { assert!(std::env::args().count() > 5, \"in {}\", file!()); }\n",
        ),
        ("Cargo.lock", "version = 4\n\n[[package]]\nname = \"toy\"\nversion = \"1.2.3\"\n"),
    ];
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().ok_or("no folder")?)?;
        fs::write(path, text)?;
    }
    Ok(vec![Program {
        package: "toy".to_string(),
        name: "toy".to_string(),
        target: "x86_64-unknown-linux-gnu".to_string(),
    }])
}

#[test]
fn a_release_can_be_built_again_and_nothing_in_it_can_be_changed() -> Any<()> {
    let dir = tempfile::tempdir()?;
    let (root, out) = (dir.path().join("sources"), dir.path().join("out"));
    let programs = toy(&root)?;
    let made = make(&root, &dir.path().join("work"), &out, &programs)?;
    assert!(make(&root, &dir.path().join("work"), &out, &programs).is_err());
    let (key, other) = (HybridKeypair::generate()?, HybridKeypair::generate()?);
    sign(&out, &key)?;
    assert_eq!(verify(&out, &key.public_key())?, made);
    assert!(verify(&out, &other.public_key()).is_err());
    let program = fs::read(out.join("toy"))?;
    let own = dir.path().as_os_str().as_encoded_bytes();
    assert!(!program.windows(own.len()).any(|window| window == own), "it names the build folder");
    reproduce(&root, &made, &programs)?;

    for name in ["toy", "parts.cdx.json", "manifest.json"] {
        let path = out.join(name);
        let whole = fs::read(&path)?;
        let mut changed = whole.clone();
        changed[whole.len() / 2] ^= 1;
        fs::write(&path, changed)?;
        assert!(verify(&out, &key.public_key()).is_err(), "{name}");
        fs::write(&path, whole)?;
    }
    verify(&out, &key.public_key())?;

    let edited = root.join("crates/toy/src/main.rs");
    fs::write(&edited, "fn main() {}\n")?;
    assert!(reproduce(&root, &made, &programs).is_err());
    let honest_sources = Manifest {
        sources: fingerprint(&root)?,
        ..made
    };
    assert!(reproduce(&root, &honest_sources, &programs).is_err());
    Ok(())
}

#[test]
fn the_list_of_parts_names_what_is_shipped_and_only_that() -> Any<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let list = list_parts(&root, &shipped())?;
    assert_eq!(list, list_parts(&root, &shipped())?);
    let parts = list["components"].as_array().ok_or("no parts")?;
    let name = |part: &Value| part["name"].as_str().unwrap_or_default().to_string();
    let names: BTreeSet<String> = parts.iter().map(name).collect();
    for wanted in ["oaktree-cli", "oaktree-guest", "oaktree-runner", "oaktree-server", "rustls", "redb"] {
        assert!(names.contains(wanted), "{wanted}");
    }
    for unwanted in ["proptest", "oaktree-testing", "oaktree-bench", "oaktree-release"] {
        assert!(!names.contains(unwanted), "{unwanted}");
    }
    for part in parts.iter().filter(|part| !name(part).starts_with("oaktree-")) {
        let sum = part["hashes"][0]["content"].as_str().unwrap_or_default();
        assert_eq!(sum.len(), 64, "{part}");
        assert!(part["licenses"][0]["expression"].is_string(), "{part}");
    }
    for part in parts.iter().filter(|part| ["oaktree-server", "oaktree-iam"].contains(&name(part).as_str())) {
        let place = part["externalReferences"][0]["url"].as_str().unwrap_or_default();
        assert!(place.starts_with("https://github.com/oaktree-scm/"), "{part}");
        assert_eq!(place.split_once('#').map_or(0, |(_, commit)| commit.len()), 40, "{part}");
    }
    let known: BTreeSet<&str> = parts.iter().filter_map(|part| part["bom-ref"].as_str()).collect();
    for link in list["dependencies"].as_array().ok_or("no links")? {
        for to in link["dependsOn"].as_array().ok_or("no links")? {
            assert!(known.contains(to.as_str().unwrap_or_default()), "{to}");
        }
    }
    Ok(())
}
