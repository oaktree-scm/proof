use crate::build::{self, Program};
use crate::parts::list_parts;
use crate::{At, Done, failed};
use oaktree_crypto::{HybridKeypair, HybridPublicKey, HybridSignature, ObjectId, sha256_hex};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

const DOMAIN: &[u8] = b"oaktree.release.v1";
const FORMAT: u32 = 1;
const MANIFEST: &str = "manifest.json";
const SIGNATURE: &str = "manifest.signature.json";
const PARTS: &str = "parts.cdx.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Released {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub sources: ObjectId,
    pub rust: String,
    pub files: Vec<Released>,
}

fn describe(name: &str, bytes: &[u8]) -> Released {
    Released {
        name: name.to_string(),
        size: bytes.len() as u64,
        sha256: sha256_hex(bytes),
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Done<T> {
    Ok(serde_json::from_slice(&fs::read(path).at(path)?)?)
}

fn write(path: &Path, bytes: &[u8]) -> Done<()> {
    fs::write(path, bytes).at(path)
}

pub fn make(root: &Path, work: &Path, out: &Path, programs: &[Program]) -> Done<Manifest> {
    if fs::read_dir(out).is_ok_and(|mut held| held.next().is_some()) {
        return failed(format!("{} is not empty", out.display()));
    }
    fs::create_dir_all(out).at(out)?;
    let sources = build::fingerprint(root)?;
    let mut files = Vec::new();
    for (program, path) in programs.iter().zip(build::build(root, work, programs)?) {
        let place = out.join(&program.name);
        fs::copy(&path, &place).at(&path)?;
        files.push(describe(&program.name, &fs::read(&place).at(&place)?));
    }
    let parts = serde_json::to_vec_pretty(&list_parts(root, programs)?)?;
    write(&out.join(PARTS), &parts)?;
    files.push(describe(PARTS, &parts));
    if build::fingerprint(root)? != sources {
        return failed("the sources changed during the build");
    }
    let manifest = Manifest {
        format: FORMAT,
        sources,
        rust: build::rust_version()?,
        files,
    };
    write(&out.join(MANIFEST), &serde_json::to_vec_pretty(&manifest)?)?;
    Ok(manifest)
}

pub fn sign(out: &Path, key: &HybridKeypair) -> Done<()> {
    let path = out.join(MANIFEST);
    let signature = key.sign(DOMAIN, &fs::read(&path).at(&path)?);
    write(&out.join(SIGNATURE), &serde_json::to_vec_pretty(&signature)?)
}

pub fn verify(out: &Path, key: &HybridPublicKey) -> Done<Manifest> {
    let path = out.join(MANIFEST);
    let raw = fs::read(&path).at(&path)?;
    let signature: HybridSignature = read(&out.join(SIGNATURE))?;
    key.verify(DOMAIN, &raw, &signature)?;
    let manifest: Manifest = serde_json::from_slice(&raw)?;
    if manifest.format != FORMAT {
        return failed(format!("format {} needs another version of this program", manifest.format));
    }
    for file in &manifest.files {
        if Path::new(&file.name).components().count() != 1 || file.name.starts_with('.') {
            return failed(format!("'{}' is not a file name", file.name));
        }
        let path = out.join(&file.name);
        if describe(&file.name, &fs::read(&path).at(&path)?) != *file {
            return failed(format!("{} is not the file that was signed", path.display()));
        }
    }
    Ok(manifest)
}

pub fn reproduce(root: &Path, signed: &Manifest, programs: &[Program]) -> Done<()> {
    let place = tempfile::tempdir().at(Path::new("a temporary directory"))?;
    let (copy, work, out) =
        (place.path().join("elsewhere"), place.path().join("work"), place.path().join("out"));
    build::copy_sources(root, &copy)?;
    let made = make(&copy, &work, &out, programs)?;
    if made.sources != signed.sources {
        return failed("these are not the sources of that release");
    }
    if made.rust != signed.rust {
        return failed(format!("it was built with '{}', not '{}'", signed.rust, made.rust));
    }
    let differs = |file: &&Released| !made.files.contains(file);
    let other: Vec<&str> =
        signed.files.iter().filter(differs).map(|file| file.name.as_str()).collect();
    if other.is_empty() && made.files.len() == signed.files.len() {
        Ok(())
    } else {
        failed(format!("built again, these came out different: {}", other.join(", ")))
    }
}
