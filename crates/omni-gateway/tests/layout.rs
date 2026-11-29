//! Crate layout: `omni-gateway`, `omni-control` and `omni-cli` keep their
//! modules in area folders, and each `src/` root holds only the entry points
//! plus a short fixed list of cross-cutting files. A new module in a root
//! fails here, naming the folder it belongs in. Reads the tree only; it does
//! not parse Rust.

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
