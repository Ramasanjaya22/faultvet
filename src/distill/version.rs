//! Targeted version probe: looks up only the one or two packages the error
//! names, and finds out which names belong to the project itself.
//!
//! Package names come from logs and versions from files, so both are
//! validated: a name must not escape the directory it is joined onto, and a
//! version must look like a version before it can reach a query.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{python, ts, Language, TargetLib, VersionSource};

/// Manifests larger than this are ignored.
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

const JS_DEPENDENCY_TABLES: &[&str] = &[
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// Fills in versions. Fails silently: a missing file just means no version.
pub fn probe(cwd: &Path, language: Language, targets: &mut [TargetLib]) {
    match language {
        Language::JsTs => probe_js(cwd, targets),
        Language::Python => probe_python(cwd, targets),
        Language::Unknown => {}
    }
}

fn probe_js(cwd: &Path, targets: &mut [TargetLib]) {
    let mut manifest: Option<Option<Value>> = None;
    for target in targets.iter_mut().filter(|t| ts::is_package_name(&t.name)) {
        let installed = read_json(
            &cwd.join("node_modules")
                .join(&target.name)
                .join("package.json"),
        )
        .and_then(|p| plausible(p.get("version")?.as_str()?));
        if let Some(version) = installed {
            set(target, version, VersionSource::Installed);
            continue;
        }
        let manifest = manifest.get_or_insert_with(|| read_json(&cwd.join("package.json")));
        let declared = manifest.as_ref().and_then(|m| {
            JS_DEPENDENCY_TABLES
                .iter()
                .find_map(|table| plausible(m.get(table)?.get(&target.name)?.as_str()?))
        });
        if let Some(version) = declared {
            set(target, version, VersionSource::Declared);
        }
    }
}

fn probe_python(cwd: &Path, targets: &mut [TargetLib]) {
    let site_packages = site_packages(cwd);
    let mut requirements: Option<Vec<(String, String)>> = None;
    for target in targets
        .iter_mut()
        .filter(|t| python::is_distribution_name(t.registry_name()))
    {
        let wanted = normalize(target.registry_name());
        if let Some(version) = site_packages
            .iter()
            .find_map(|dir| installed_version(dir, &wanted))
        {
            set(target, version, VersionSource::Installed);
            continue;
        }
        let declared = requirements
            .get_or_insert_with(|| declared_requirements(cwd))
            .iter()
            .find(|(name, _)| *name == wanted)
            .and_then(|(_, constraint)| plausible(constraint));
        if let Some(version) = declared {
            set(target, version, VersionSource::Declared);
        }
    }
}

/// Whether an installed `name` is really local code: a package marked private,
/// a workspace member linked into `node_modules`, or a Python package installed
/// from a directory or a direct URL.
pub fn is_local_package(cwd: &Path, language: Language, name: &str) -> bool {
    match language {
        Language::JsTs if ts::is_package_name(name) => {
            let dir = cwd.join("node_modules").join(name);
            let private = read_json(&dir.join("package.json"))
                .is_some_and(|p| p.get("private").and_then(Value::as_bool) == Some(true));
            // pnpm links stay inside a `node_modules`; workspace links do not.
            let linked_out = std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_symlink())
                && dir
                    .canonicalize()
                    .is_ok_and(|real| !real.components().any(|c| c.as_os_str() == "node_modules"));
            private || linked_out
        }
        Language::Python if python::is_distribution_name(name) => {
            let wanted = normalize(name);
            site_packages(cwd)
                .iter()
                .filter_map(|dir| std::fs::read_dir(dir).ok())
                .flat_map(|entries| entries.flatten())
                .any(|entry| {
                    let file_name = entry.file_name();
                    file_name
                        .to_str()
                        .and_then(|n| n.strip_suffix(".dist-info")?.rsplit_once('-'))
                        .is_some_and(|(found, _)| normalize(found) == wanted)
                        && entry.path().join("direct_url.json").is_file()
                })
        }
        _ => false,
    }
}

/// Names that are the project's own and must not be searched for.
pub fn local_names(cwd: &Path, language: Language) -> Vec<String> {
    match language {
        Language::JsTs => local_js_names(cwd),
        Language::Python => local_python_names(cwd),
        Language::Unknown => Vec::new(),
    }
}

fn local_js_names(cwd: &Path) -> Vec<String> {
    let Some(manifest) = read_json(&cwd.join("package.json")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = manifest
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .into_iter()
        .collect();
    for table in JS_DEPENDENCY_TABLES {
        let Some(entries) = manifest.get(table).and_then(Value::as_object) else {
            continue;
        };
        for (name, spec) in entries {
            let spec = spec.as_str().unwrap_or("");
            // Workspace, path, link and git dependencies are not on the registry.
            let local = [
                "workspace:",
                "file:",
                "link:",
                "portal:",
                "git:",
                "git+",
                "github:",
                "ssh:",
                "http:",
                "https:",
                ".",
                "/",
            ]
            .iter()
            .any(|prefix| spec.starts_with(prefix));
            if local {
                names.push(name.clone());
            }
        }
    }
    names
}

fn local_python_names(cwd: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for dir in [cwd.to_path_buf(), cwd.join("src")] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten().take(2000) {
            let path = entry.path();
            let module = if path.is_dir() {
                path.file_name()
            } else if path.extension().is_some_and(|e| e == "py") {
                path.file_stem()
            } else {
                None
            };
            if let Some(name) = module.and_then(|n| n.to_str()) {
                names.push(name.to_string());
            }
        }
    }
    if let Some(project) = pyproject(cwd) {
        let own = project
            .get("project")
            .or_else(|| project.get("tool").and_then(|t| t.get("poetry")))
            .and_then(|p| p.get("name"))
            .and_then(toml::Value::as_str);
        names.extend(own.map(str::to_string));
    }
    names
}

fn set(target: &mut TargetLib, version: String, source: VersionSource) {
    target.version = Some(version);
    target.version_source = Some(source);
}

/// Rejects URLs, paths and anything else that is not a version constraint.
fn plausible(version: &str) -> Option<String> {
    let version = version.trim();
    let ok = !version.is_empty()
        && version.len() <= 40
        && version.bytes().any(|b| b.is_ascii_digit())
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" .*^~<>=!,|+-".contains(&b));
    ok.then(|| version.to_string())
}

fn read_capped(path: &Path) -> Option<String> {
    // Opening a FIFO would block, so only regular files are read.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = String::new();
    File::open(path)
        .ok()?
        .take(MAX_MANIFEST_BYTES)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(read_capped(path)?.trim_start_matches('\u{feff}')).ok()
}

fn pyproject(cwd: &Path) -> Option<toml::Table> {
    read_capped(&cwd.join("pyproject.toml"))?.parse().ok()
}

/// PEP 503 name normalisation.
pub(super) fn normalize(name: &str) -> String {
    name.to_ascii_lowercase()
        .split(['-', '_', '.'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn site_packages(cwd: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for venv in [".venv", "venv"] {
        let venv = cwd.join(venv);
        // Windows layout.
        let windows = venv.join("Lib").join("site-packages");
        if windows.is_dir() {
            found.push(windows);
        }
        if let Ok(entries) = std::fs::read_dir(venv.join("lib")) {
            for entry in entries.flatten() {
                if entry.file_name().to_string_lossy().starts_with("python") {
                    let dir = entry.path().join("site-packages");
                    if dir.is_dir() {
                        found.push(dir);
                    }
                }
            }
        }
    }
    found
}

/// Reads the version from the `<name>-<version>.dist-info` directory name.
fn installed_version(site_packages: &Path, wanted: &str) -> Option<String> {
    std::fs::read_dir(site_packages)
        .ok()?
        .flatten()
        .find_map(|entry| {
            let file_name = entry.file_name();
            let (name, version) = file_name
                .to_str()?
                .strip_suffix(".dist-info")?
                .rsplit_once('-')?;
            (normalize(name) == wanted).then(|| plausible(version))?
        })
}

/// `(normalised name, constraint)` pairs from `pyproject.toml`.
fn declared_requirements(cwd: &Path) -> Vec<(String, String)> {
    let Some(document) = pyproject(cwd) else {
        return Vec::new();
    };
    let mut lists: Vec<&toml::Value> = Vec::new();
    if let Some(project) = document.get("project") {
        lists.extend(project.get("dependencies"));
        if let Some(extras) = project
            .get("optional-dependencies")
            .and_then(|v| v.as_table())
        {
            lists.extend(extras.values());
        }
    }
    if let Some(groups) = document.get("dependency-groups").and_then(|v| v.as_table()) {
        lists.extend(groups.values());
    }
    let mut found: Vec<(String, String)> = lists
        .iter()
        .filter_map(|list| list.as_array())
        .flatten()
        .filter_map(toml::Value::as_str)
        .filter_map(split_requirement)
        .collect();

    let poetry = document
        .get("tool")
        .and_then(|t| t.get("poetry"))
        .and_then(|p| p.get("dependencies"))
        .and_then(|d| d.as_table());
    for (name, spec) in poetry.into_iter().flatten() {
        let version = spec
            .as_str()
            .or_else(|| spec.get("version").and_then(toml::Value::as_str));
        if let Some(version) = version {
            found.push((normalize(name), version.to_string()));
        }
    }
    found
}

/// Splits a PEP 508 requirement into name and version constraint.
fn split_requirement(requirement: &str) -> Option<(String, String)> {
    let requirement = requirement.split(';').next()?.trim();
    // A direct URL reference carries no version, and the URL stays here.
    if requirement.contains('@') {
        return None;
    }
    let end = requirement
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .unwrap_or(requirement.len());
    let (name, mut rest) = requirement.split_at(end);
    if let Some(extras) = rest.trim_start().strip_prefix('[') {
        rest = extras.split_once(']')?.1;
    }
    let constraint = rest
        .trim()
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    (!name.is_empty() && !constraint.is_empty()).then(|| (normalize(name), constraint.to_string()))
}
