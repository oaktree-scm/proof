use crate::build::Program;
use crate::{At, Done, failed};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    resolve: Resolve,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    license: Option<String>,
    source: Option<String>,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    deps: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    pkg: String,
    dep_kinds: Vec<Kind>,
}

#[derive(Deserialize)]
struct Kind {
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Lock {
    package: Vec<Locked>,
}

#[derive(Deserialize)]
struct Locked {
    name: String,
    version: String,
    checksum: Option<String>,
}

fn ask_cargo(root: &Path, target: &str) -> Done<Metadata> {
    let told = Command::new("cargo")
        .args(["metadata", "--locked", "--format-version", "1", "--filter-platform", target])
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .at(Path::new("cargo"))?;
    if !told.status.success() {
        return failed(String::from_utf8_lossy(&told.stderr).trim());
    }
    Ok(serde_json::from_slice(&told.stdout)?)
}

fn needed(all: &Metadata, packages: &BTreeSet<&str>) -> BTreeSet<String> {
    let nodes: BTreeMap<&str, &Node> =
        all.resolve.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let mut waiting: Vec<&str> = all
        .packages
        .iter()
        .filter(|package| packages.contains(package.name.as_str()))
        .map(|package| package.id.as_str())
        .collect();
    let mut found = BTreeSet::new();
    while let Some(id) = waiting.pop() {
        if found.insert(id.to_string())
            && let Some(node) = nodes.get(id)
        {
            waiting.extend(uses(node));
        }
    }
    found
}

fn uses(node: &Node) -> impl Iterator<Item = &str> {
    node.deps
        .iter()
        .filter(|one| one.dep_kinds.iter().any(|kind| kind.kind.as_deref() != Some("dev")))
        .map(|one| one.pkg.as_str())
}

fn address(package: &Package) -> String {
    format!("pkg:cargo/{}@{}", package.name, package.version)
}

fn pinned_commit(source: &str) -> Option<String> {
    let (place, commit) = source.strip_prefix("git+")?.split_once('#')?;
    let is_whole = commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
    let place = place.split_once('?').map_or(place, |(place, _)| place);
    is_whole.then(|| format!("{place}#{commit}"))
}

pub fn list_parts(root: &Path, programs: &[Program]) -> Done<Value> {
    let lock = root.join("Cargo.lock");
    let lock: Lock = toml::from_str(&fs::read_to_string(&lock).at(&lock)?)?;
    let checksums: BTreeMap<(&str, &str), &str> = lock
        .package
        .iter()
        .filter_map(|one| {
            Some(((one.name.as_str(), one.version.as_str()), one.checksum.as_deref()?))
        })
        .collect();
    let (mut parts, mut links) = (BTreeMap::new(), BTreeMap::<String, BTreeSet<String>>::new());
    let targets: BTreeSet<&str> = programs.iter().map(|program| program.target.as_str()).collect();
    for target in targets {
        let own = programs.iter().filter(|program| program.target == target);
        let packages: BTreeSet<&str> = own.map(|program| program.package.as_str()).collect();
        let all = ask_cargo(root, target)?;
        let needed = needed(&all, &packages);
        let known: BTreeMap<&str, &Package> =
            all.packages.iter().map(|package| (package.id.as_str(), package)).collect();
        for node in all.resolve.nodes.iter().filter(|node| needed.contains(&node.id)) {
            let Some(package) = known.get(node.id.as_str()) else {
                return failed(format!("cargo did not describe {}", node.id));
            };
            let place = address(package);
            let to = uses(node).filter_map(|id| known.get(id)).map(|package| address(package));
            links.entry(place.clone()).or_default().extend(to);
            let mut part = json!({
                "type": "library",
                "bom-ref": place,
                "name": package.name,
                "version": package.version,
                "purl": place,
            });
            if let Some(license) = &package.license {
                part["licenses"] = json!([{ "expression": license.replace('/', " OR ") }]);
            }
            let sum = checksums.get(&(package.name.as_str(), package.version.as_str()));
            match (sum, &package.source) {
                (Some(sum), _) => {
                    part["hashes"] = json!([{ "alg": "SHA-256", "content": sum }]);
                }
                (None, Some(source)) => {
                    let Some(commit) = pinned_commit(source) else {
                        return failed(format!("{place} has no checksum in Cargo.lock"));
                    };
                    part["externalReferences"] = json!([{ "type": "vcs", "url": commit }]);
                }
                (None, None) => {}
            }
            parts.insert(place, part);
        }
    }
    let links: Vec<Value> =
        links.into_iter().map(|(from, to)| json!({ "ref": from, "dependsOn": to })).collect();
    Ok(json!({
        "bomFormat": "CycloneDX",
        "specVersion": "1.6",
        "version": 1,
        "metadata": { "component": { "type": "application", "name": "oak" } },
        "components": parts.into_values().collect::<Vec<_>>(),
        "dependencies": links,
    }))
}

#[cfg(test)]
mod tests {
    use super::pinned_commit;

    #[test]
    fn a_part_from_a_repository_names_the_exact_commit() {
        let commit = "c69ce7eb28fc1745950909f0097c377be29481f6";
        let place = "https://example.com/org/api";
        assert_eq!(
            pinned_commit(&format!("git+{place}?tag=v0.1.0#{commit}")),
            Some(format!("{place}#{commit}"))
        );
        for loose in [
            format!("git+{place}?branch=main"),
            format!("git+{place}#{}", &commit[..8]),
            format!("registry+{place}#{commit}"),
        ] {
            assert_eq!(pinned_commit(&loose), None, "{loose}");
        }
    }
}
