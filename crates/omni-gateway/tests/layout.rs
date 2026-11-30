//! Crate layout: `omni-gateway`, `omni-control` and `omni-cli` keep their
//! modules in area folders, and each `src/` root holds only the entry points
//! plus a short fixed list of cross-cutting files. A new module in a root
//! fails here, naming the folder it belongs in. Reads the tree only; it does
//! not parse Rust.
//!
//! Test layout: each `tests/*.rs` and `tests/<dir>/main.rs` of every crate is
//! built by exactly one test target, as its root or as a bare `mod x;` line
//! of one (read line by line from the root). The roots are the `[[test]]`
//! entries, plus cargo's inferred ones unless the crate sets
//! `autotests = false`.

use std::path::Path;

struct Layout {
    /// Directory name under `crates/`.
    krate: &'static str,
    /// Files allowed directly in `src/`.
    root_files: &'static [&'static str],
    /// Area folders allowed directly in `src/`.
    areas: &'static [&'static str],
}

const LAYOUTS: &[Layout] = &[
    Layout {
        krate: "omni-gateway",
        root_files: &["lib.rs", "main.rs"],
        areas: &[
            "api",
            "http",
            "inference",
            "oauth",
            "observability",
            "push",
            "runtime",
        ],
    },
    Layout {
        krate: "omni-control",
        root_files: &[
            "api.rs",
            "catalog.rs",
            "config.rs",
            "credentials.rs",
            "diagnostics.rs",
            "lib.rs",
            "plugins.rs",
            "setup.rs",
        ],
        areas: &[
            "database", "keys", "logs", "models", "quota", "settings", "support",
        ],
    },
    Layout {
        krate: "omni-cli",
        root_files: &[
            "args.rs",
            "context.rs",
            "date.rs",
            "lib.rs",
            "main.rs",
            "output.rs",
            "registry.rs",
        ],
        areas: &["commands", "service"],
    },
];

fn names(dir: &Path) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|entry| {
            let entry = entry.expect("directory entry");
            let is_dir = entry.file_type().expect("file type").is_dir();
            (entry.file_name().to_string_lossy().into_owned(), is_dir)
        })
        .collect();
    out.sort();
    out
}

/// The area a stray root file belongs in: the folder named by the first
/// `_`-separated word of its stem, or the folder already holding a module of
/// that name (`dispatch_cache.rs` → `inference/`, beside `dispatch.rs`).
fn home(src: &Path, areas: &[&str], file: &str) -> Option<String> {
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    let word = stem.split('_').next().unwrap_or(stem);
    areas
        .iter()
        .copied()
        .find(|area| {
            *area == word
                || [stem, word].iter().any(|name| {
                    src.join(area).join(format!("{name}.rs")).is_file()
                        || src.join(area).join(name).is_dir()
                })
        })
        .map(|area| format!("{area}/"))
}

fn violations(src: &Path, layout: &Layout) -> Vec<String> {
    let mut failures = Vec::new();
    let present = names(src);
    for (name, is_dir) in &present {
        let path = format!("crates/{}/src/{name}", layout.krate);
        let allowed = if *is_dir {
            layout.areas.contains(&name.as_str())
        } else {
            layout.root_files.contains(&name.as_str())
        };
        if allowed {
            continue;
        }
        let folders = layout
            .areas
            .iter()
            .map(|a| format!("{a}/"))
            .collect::<Vec<_>>()
            .join(", ");
        failures.push(if *is_dir {
            format!(
                "{path}/ is not an area folder of {}; areas are {folders}",
                layout.krate
            )
        } else {
            match home(src, layout.areas, name) {
                Some(area) => format!("{path} sits in the crate root; it belongs in {area}"),
                None => format!(
                    "{path} sits in the crate root; move it into its area folder ({folders})"
                ),
            }
        });
    }
    for file in layout.root_files {
        if !present.iter().any(|(n, d)| !d && n.as_str() == *file) {
            failures.push(format!(
                "crates/{}/src/{file} is allowlisted but missing; drop it from tests/layout.rs",
                layout.krate
            ));
        }
    }
    for area in layout.areas {
        if !present.iter().any(|(n, d)| *d && n.as_str() == *area) {
            failures.push(format!(
                "crates/{}/src/{area}/ is allowlisted but missing; drop it from tests/layout.rs",
                layout.krate
            ));
        }
    }
    failures
}

#[test]
fn crate_roots_hold_only_their_allowlist() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates directory");
    let failures: Vec<String> = LAYOUTS
        .iter()
        .flat_map(|layout| violations(&crates.join(layout.krate).join("src"), layout))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The `[[test]]` targets in `manifest` as `(name, root)`: the root is `path`,
/// else `tests/<name>.rs`, else `tests/<name>/main.rs`, as cargo picks it.
/// Line-based; the manifests write one key per line.
fn test_targets(krate: &Path, manifest: &str) -> Vec<(String, String)> {
    let mut targets = Vec::new();
    let mut entry: Option<(Option<String>, Option<String>)> = None;
    let value = |line: &str, key: &str| {
        let rest = line.strip_prefix(key)?.trim_start().strip_prefix('=')?;
        Some(rest.trim().trim_matches('"').to_owned())
    };
    for line in manifest.lines().map(str::trim).chain(["["]) {
        if line.starts_with('[') {
            if let Some((name, path)) = entry.take() {
                let name = name.expect("a [[test]] without a name");
                let root = path.unwrap_or_else(|| {
                    let file = format!("tests/{name}.rs");
                    let dir = format!("tests/{name}/main.rs");
                    if !krate.join(&file).exists() && krate.join(&dir).exists() {
                        dir
                    } else {
                        file
                    }
                });
                targets.push((name, root));
            }
            if line == "[[test]]" {
                entry = Some((None, None));
            }
        } else if let Some((name, path)) = entry.as_mut() {
            if let Some(v) = value(line, "name") {
                *name = Some(v);
            } else if let Some(v) = value(line, "path") {
                *path = Some(v);
            }
        }
    }
    targets
}

/// The files cargo infers as test targets, as `(name, root)`:
/// `tests/<name>.rs` and `tests/<name>/main.rs`.
fn target_files(krate: &Path) -> Vec<(String, String)> {
    let tests = krate.join("tests");
    let mut files = Vec::new();
    for (entry, is_dir) in names(&tests) {
        if is_dir {
            if tests.join(&entry).join("main.rs").is_file() {
                files.push((entry.clone(), format!("tests/{entry}/main.rs")));
            }
        } else if let Some(stem) = entry.strip_suffix(".rs") {
            files.push((stem.to_owned(), format!("tests/{entry}")));
        }
    }
    files
}

/// The `mod x;` lines of `source`, each with whether an outer attribute
/// (`#[cfg(...)]`, `#[path = ...]`) stands before it, on its line or above.
fn modules(source: &str) -> Vec<(String, bool)> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut attributed = false;
    for line in source.lines() {
        let mut rest = line.trim();
        loop {
            if depth == 0 {
                let Some(inner) = rest.strip_prefix("#[") else {
                    break;
                };
                depth = 1;
                attributed = true;
                rest = inner;
            }
            let mut close = None;
            for (i, c) in rest.char_indices() {
                match c {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            match close {
                Some(i) => rest = rest[i + 1..].trim_start(),
                None => {
                    rest = "";
                    break;
                }
            }
        }
        if rest.is_empty() || rest.starts_with("//") {
            continue;
        }
        if let Some(module) = rest.strip_prefix("mod ").and_then(|m| m.strip_suffix(';')) {
            found.push((module.trim().to_owned(), attributed));
        }
        attributed = false;
    }
    found
}

/// Each target file of `krate` against the targets that build it: a file no
/// target builds is a suite that never runs, one built twice runs twice.
/// Returns the number of files checked and the failures; `None` without
/// `tests/`.
fn test_build_failures(krate: &Path) -> Option<(usize, Vec<String>)> {
    if !krate.join("tests").is_dir() {
        return None;
    }
    let manifest = std::fs::read_to_string(krate.join("Cargo.toml")).expect("Cargo.toml");
    let inferred = !manifest.lines().any(|l| l.trim() == "autotests = false");
    let name = krate.file_name().expect("crate dir").to_string_lossy();
    let declared = test_targets(krate, &manifest);
    let files = target_files(krate);
    let mut roots: Vec<(&str, &str)> = declared
        .iter()
        .map(|(_, root)| (root.as_str(), "its own [[test]]"))
        .collect();
    if inferred {
        for (target, root) in &files {
            if !declared.iter().any(|(n, r)| n == target || r == root) {
                roots.push((root, "a target cargo infers (no `autotests = false`)"));
            }
        }
    }
    let mut failures = Vec::new();
    let mut built: Vec<(String, String)> = Vec::new();
    for (root, how) in roots {
        built.push((root.to_owned(), how.to_owned()));
        let source = std::fs::read_to_string(krate.join(root))
            .unwrap_or_else(|e| panic!("crates/{name}/{root}: {e}"));
        let dir = Path::new(root).parent().expect("root dir");
        for (module, attributed) in modules(&source) {
            if attributed {
                failures.push(format!(
                    "crates/{name}/{root}: `mod {module};` has an attribute before it, which can \
                     compile it to nothing (`#[cfg]`) or build another file (`#[path]`); write a \
                     bare `mod {module};` line"
                ));
                continue;
            }
            built.push((
                dir.join(format!("{module}.rs"))
                    .to_string_lossy()
                    .into_owned(),
                format!("a module of {root}"),
            ));
        }
    }
    for (stem, path) in &files {
        let by: Vec<&str> = built
            .iter()
            .filter(|(f, _)| f == path)
            .map(|(_, how)| how.as_str())
            .collect();
        match by.len() {
            1 => {}
            0 if path.ends_with("/main.rs") => failures.push(format!(
                "crates/{name}/{path} is never built: add a `[[test]]` with \
                 `path = \"{path}\"` to Cargo.toml"
            )),
            0 => failures.push(format!(
                "crates/{name}/{path} is never built: add `mod {stem};` to tests/suite.rs, or a \
                 `[[test]]` in Cargo.toml if it needs a process of its own"
            )),
            _ => failures.push(format!(
                "crates/{name}/{path} is built twice ({}); its tests would run twice",
                by.join(", ")
            )),
        }
    }
    Some((files.len(), failures))
}

#[test]
fn every_integration_test_file_is_built_once() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates directory");
    let mut checked = 0;
    let mut failures = Vec::new();
    for (krate, is_dir) in names(crates) {
        let krate = crates.join(krate);
        if !is_dir || !krate.join("Cargo.toml").is_file() {
            continue;
        }
        if let Some((files, found)) = test_build_failures(&krate) {
            checked += files;
            failures.extend(found);
        }
    }
    assert!(checked > 0, "no crate has a tests/ file to check");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
