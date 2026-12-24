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

/// Most workspace members read.
const MAX_MEMBERS: usize = 500;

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

/// Whether the project at `cwd` depends on or has installed `name`.
pub fn is_dependency(cwd: &Path, name: &str) -> bool {
    let wanted = normalize(name);
    let installed_js = ts::is_package_name(name) && cwd.join("node_modules").join(name).is_dir();
    let declared_js = read_json(&cwd.join("package.json")).is_some_and(|m| {
        JS_DEPENDENCY_TABLES
            .iter()
            .any(|table| m.get(table).and_then(|t| t.get(name)).is_some())
    });
    installed_js
        || declared_js
        || site_packages(cwd)
            .iter()
            .any(|dir| installed_version(dir, &wanted).is_some())
        || declared_requirements(cwd)
            .iter()
            .any(|(found, _)| *found == wanted)
}

/// Whether the JS package `name` belongs to the project rather than a registry.
pub fn is_local_name(cwd: &Path, name: &str) -> bool {
    local_js_names(cwd).iter().any(|local| local == name)
        || is_local_package(cwd, Language::JsTs, name)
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
    let mut names = workspace_names(cwd);
    names.extend(alias_names(cwd));
    let Some(manifest) = read_json(&cwd.join("package.json")) else {
        return names;
    };
    names.extend(
        manifest
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string),
    );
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

/// The workspace root above `cwd` and every member of it: siblings are linked
/// into the root's `node_modules`, where they look like any other dependency.
fn workspace_names(cwd: &Path) -> Vec<String> {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    for root in cwd.ancestors().take(6) {
        let manifest = read_json(&root.join("package.json"));
        let declared = manifest.as_ref().and_then(|m| m.get("workspaces"));
        let mut patterns: Vec<String> = declared
            .and_then(|w| w.as_array().or_else(|| w.get("packages")?.as_array()))
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        // Only the list items matter, so no YAML parser is needed.
        if let Some(yaml) = read_capped(&root.join("pnpm-workspace.yaml")) {
            patterns.extend(yaml.lines().filter_map(|line| {
                let item = line.trim().strip_prefix("- ")?;
                Some(item.trim_matches([' ', '"', '\'']).to_string())
            }));
        }
        if patterns.is_empty() {
            continue;
        }
        let members = patterns.iter().flat_map(|p| member_dirs(root, p));
        return std::iter::once(root.to_path_buf())
            .chain(members.take(MAX_MEMBERS))
            .filter_map(|dir| {
                let manifest = read_json(&dir.join("package.json"))?;
                Some(manifest.get("name")?.as_str()?.to_string())
            })
            .collect();
    }
    Vec::new()
}

/// The directories a workspace pattern such as `packages/*` names.
fn member_dirs(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let mut found = vec![root.to_path_buf()];
    if pattern.starts_with('!') {
        return Vec::new();
    }
    for part in pattern
        .split('/')
        .filter(|p| !matches!(*p, "" | "." | ".."))
    {
        let Some((head, tail)) = part.split_once('*') else {
            found = found.into_iter().map(|dir| dir.join(part)).collect();
            continue;
        };
        // `**` also reaches one and two levels further down.
        let depth = if part == "**" { 3 } else { 1 };
        let mut level = found;
        found = Vec::new();
        for _ in 0..depth {
            level = level
                .iter()
                .flat_map(|dir| subdirectories(dir))
                .filter(|dir| {
                    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    part == "**" || (name.starts_with(head) && name.ends_with(tail))
                })
                .take(MAX_MEMBERS)
                .collect();
            found.extend(level.iter().cloned());
        }
    }
    found
}

fn subdirectories(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(2000)
        .filter(|e| e.file_name() != "node_modules")
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect()
}

/// Import prefixes that `tsconfig.json` maps into the project: the keys of
/// `paths`, and whatever sits directly under `baseUrl`.
fn alias_names(cwd: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut queue: Vec<PathBuf> = [
        "tsconfig.json",
        "tsconfig.base.json",
        "tsconfig.app.json",
        "jsconfig.json",
    ]
    .iter()
    .map(|file| cwd.join(file))
    .collect();
    let mut read = 0;
    while let Some(file) = queue.pop() {
        let Some(config) = read_capped(&file)
            .and_then(|text| serde_json::from_str::<Value>(&plain_json(&text)).ok())
        else {
            continue;
        };
        read += 1;
        if read > 8 {
            break;
        }
        let dir = file.parent().unwrap_or(cwd);
        if let Some(base) = config.get("extends").and_then(Value::as_str) {
            if base.starts_with('.') {
                queue.push(dir.join(base));
            }
        }
        let options = &config["compilerOptions"];
        for key in options["paths"].as_object().into_iter().flatten() {
            let prefix = key.0.trim_end_matches('*').trim_end_matches('/');
            if !prefix.is_empty() {
                names.push(prefix.to_string());
            }
        }
        if let Some(base) = options["baseUrl"].as_str() {
            let entries = std::fs::read_dir(dir.join(base));
            for entry in entries.into_iter().flatten().flatten().take(500) {
                let path = entry.path();
                let source = path.extension().is_some_and(|e| {
                    ["ts", "tsx", "js", "jsx"]
                        .iter()
                        .any(|known| e.eq_ignore_ascii_case(known))
                });
                let name = if path.is_dir() {
                    path.file_name()
                } else if source {
                    path.file_stem()
                } else {
                    None
                };
                names.extend(
                    name.and_then(|n| n.to_str())
                        .filter(|n| *n != "node_modules" && !n.starts_with('.'))
                        .map(str::to_string),
                );
            }
        }
    }
    // A folder under `baseUrl` may share its name with a real dependency.
    names.retain(|name| !is_dependency(cwd, name));
    names
}

/// `tsconfig.json` allows comments and trailing commas.
fn plain_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('/', Some('/')) => while chars.next_if(|c| *c != '\n').is_some() {},
            ('/', Some('*')) => {
                chars.next();
                let mut previous = ' ';
                for c in chars.by_ref() {
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
            }
            ('}' | ']', _) => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.remove(kept - 1);
                }
                out.push(c);
            }
            _ => {
                in_string = c == '"';
                out.push(c);
            }
        }
    }
    out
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
