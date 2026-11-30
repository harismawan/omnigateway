//! Non-ASCII text through whole filters, at the characters where JS non-`u`
//! semantics and Unicode-aware regex classes disagree. Every case is the JS
//! reading; each has an ASCII control that proves the row decides the result.

use crate::common::*;

const ROW: &str = "-rw-r--r-- 1 u g 10 Aug 10 12:00";

fn listing(odd: &str) -> Vec<String> {
    cat(&[
        strs(&["total 120"]),
        gen_lines(120, |i| format!("{ROW} file-{i}.ts")),
        strs(&[odd]),
    ])
}

/// The kept head and tail of [`listing`] around its final row.
fn compressed_listing(odd: &str) -> String {
    let head = (0..6).map(|i| format!("{ROW} file-{i}.ts"));
    let tail = (115..120).map(|i| format!("{ROW} file-{i}.ts"));
    let mut lines = vec!["total 120".to_owned()];
    lines.extend(head.chain(tail));
    lines.push(odd.to_owned());
    lines.push("... 109 entries omitted from . ...".to_owned());
    lines.join("\n")
}

#[test]
fn long_listing_rows_read_whitespace_digits_and_dot_as_js_does() {
    // Accepted: U+FEFF and U+3000 are JS `\s`; an astral char in the name
    // keeps the row (one unit or two, `.+` matches it; the two-unit reading
    // is decided by `git_status_reads_an_astral_char_as_two_units` below).
    for odd in [
        "-rw-r--r--\u{feff}1 u g 10 Aug 10 12:00 feff.ts",
        "-rw-r--r--\u{3000}1 u g 10 Aug 10 12:00 wide.ts",
        "-rw-r--r-- 1 u g 10 Aug 10 12:00 \u{1F600}.ts",
        "-rw-r--r-- 1 u g 10 Aug 10 12:00 ascii.ts",
    ] {
        let f = run("ls -la", &listing(odd));
        assert!(has(&f.report, "tree-output"), "{odd:?}");
        assert_eq!(f.content, compressed_listing(odd), "{odd:?}");
    }
    // Rejected, so the listing fails open: U+0085 is not JS `\s`, U+0661 is
    // not `\d`, U+2028 is not matched by `.`.
    for odd in [
        "-rw-r--r--\u{85}1 u g 10 Aug 10 12:00 nel.ts",
        "-rw-r--r-- 1 u g \u{661}\u{660} Aug 10 12:00 digits.ts",
        "-rw-r--r-- 1 u g 10 Aug 10 12:00 sep\u{2028}x.ts",
        "-rw-r--r-- 1 u g 10 Aug 10 12:00",
    ] {
        let f = run("ls -la", &listing(odd));
        assert!(f.unchanged, "{odd:?}");
        assert!(!f.report.applied, "{odd:?}");
    }
}

fn packages(odd: &str) -> Vec<String> {
    cat(&[
        strs(&["added package@1.2.3"]),
        gen_lines(120, |i| format!("progress {i}")),
        strs(&[odd, "Saved lockfile", "installed 1 package"]),
    ])
}

#[test]
fn package_output_folds_case_in_ascii_only_and_bounds_words_in_ascii() {
    // `i` folds ASCII only: U+017F is not `s`, so this is not the
    // unassignable `DIAGNOSTIC` row that makes the filter fail open.
    let f = run("bun install", &packages("DIAGNO\u{17f}TIC note"));
    assert!(has(&f.report, "package-output"));
    assert_eq!(
        f.content,
        "added package@1.2.3\n... 121 lines omitted ...\nSaved lockfile\ninstalled 1 package"
    );
    assert!(run("bun install", &packages("DIAGNOSTIC note")).unchanged);

    // `\b` is the ASCII boundary: `é` is not a word char, so `npm warn\b`
    // starts a warning here, and `npm warnx` does not.
    let f = run("npm install", &packages("npm warn\u{e9} peer conflict"));
    assert!(has(&f.report, "package-output"));
    assert_eq!(
        f.content,
        "added package@1.2.3\n... 120 lines omitted ...\nnpm warn\u{e9} peer conflict\nSaved lockfile\ninstalled 1 package"
    );
    assert!(run("npm install", &packages("npm warnx peer conflict")).unchanged);
}

/// A long-form status whose only untracked row is `odd`, plus chatter for
/// the filter to drop.
fn untracked(odd: &str) -> Vec<String> {
    cat(&[
        strs(&["On branch main", "Changes not staged for commit:"]),
        gen_lines(40, |i| format!("\tmodified:   src/file-{i}.ts")),
        vec!["  (use \"git add <file>...\" to update what will be committed)".to_owned(); 10],
        strs(&["Untracked files:", odd]),
    ])
}

#[test]
fn git_status_reads_an_astral_char_as_two_units() {
    // `^\t\S.+$` needs two units after the tab. A lone astral char is two
    // in non-`u` JS (`\S` takes the high half, `.` the low), so it is a
    // record; read as one code point it is not, and the status fails open.
    let f = run("git status", &untracked("\t\u{1F600}"));
    assert!(has(&f.report, "git-status"));
    let mut kept = vec![
        "On branch main".to_owned(),
        "Changes not staged for commit:".to_owned(),
    ];
    kept.extend((0..40).map(|i| format!("\tmodified:   src/file-{i}.ts")));
    kept.extend(["Untracked files:".to_owned(), "\t\u{1F600}".to_owned()]);
    assert_eq!(f.content, kept.join("\n"));
    // Controls: one BMP char is one unit and fails open; two ASCII chars
    // are a record.
    assert!(run("git status", &untracked("\t\u{e9}")).unchanged);
    assert!(run("git status", &untracked("\ta")).unchanged);
    assert!(has(
        &run("git status", &untracked("\tab")).report,
        "git-status"
    ));
}
