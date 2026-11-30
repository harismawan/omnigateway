//! How this crate's `regex` is built.

use regex::Regex;

/// `crates/omni-rtk/Cargo.toml` builds `regex` without its Unicode tables
/// (`default-features = false`, `std` + `perf`, in both dependency tables;
/// CLAUDE.md, "`omni-rtk`'s `regex` has no Unicode tables"). Feature
/// unification means either table turning `unicode*` on turns it on here, so
/// this test sees both lines.
#[test]
fn regex_is_built_without_unicode_tables() {
    for pattern in [r"\d", r"\w", r"\s", r"\b", r"\p{L}", "(?i)a"] {
        assert!(
            Regex::new(pattern).is_err(),
            "{pattern:?} compiled, so `regex` has Unicode tables: keep both `regex` lines in \
             crates/omni-rtk/Cargo.toml at `default-features = false, features = [\"std\", \
             \"perf\"]` (CLAUDE.md, \"`omni-rtk`'s `regex` has no Unicode tables\")"
        );
    }
    // Control: the same classes without Unicode compile, so the refusals
    // above are the missing tables and not a broken build.
    for pattern in [
        r"(?-u:\d)",
        r"(?-u:\w)",
        r"(?-u:\s)",
        r"(?-u:\b)",
        "(?i-u)a",
    ] {
        assert!(Regex::new(pattern).is_ok(), "{pattern:?}");
    }
}
