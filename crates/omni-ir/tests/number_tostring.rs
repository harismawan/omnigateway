//! `write_number` (ECMA-262 `Number::toString(x, 10)`, as `JSON.stringify`
//! writes a number) against outputs frozen in `fixtures/number-tostring.tsv`
//! while `ryu-js` 1.0 was the formatter: the layout boundaries (`1e21`,
//! `1e-6`/`1e-7`), `-0`, subnormals, the extremes, powers of 10 and 2,
//! integers around 2^53 and beyond, seeded random bit patterns, and decimals
//! just past the short-decimal fast path's range. One line per value: the f64
//! bits in hex, a tab, the text; `#` starts a comment line.

use omni_ir::jsjson::write_number;

fn fixture() -> Vec<(u64, &'static str)> {
    include_str!("fixtures/number-tostring.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| {
            let (bits, text) = l.split_once('\t').expect("tab");
            (u64::from_str_radix(bits, 16).expect("hex bits"), text)
        })
        .collect()
}

#[test]
fn every_frozen_value_prints_as_frozen() {
    let rows = fixture();
    assert!(rows.len() > 4000, "fixture truncated: {}", rows.len());
    let mut wrong = Vec::new();
    let mut s = String::new();
    for (bits, want) in &rows {
        s.clear();
        write_number(f64::from_bits(*bits), &mut s);
        if s != *want {
            wrong.push(format!(
                "{bits:016x} ({:e}): want {want}, got {s}",
                f64::from_bits(*bits)
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ, first: {:#?}",
        wrong.len(),
        rows.len(),
        &wrong[..wrong.len().min(12)]
    );
}

/// Appends: earlier text in the buffer is kept.
#[test]
fn writes_after_what_the_buffer_holds() {
    let mut s = String::from("[1,");
    write_number(-1.5e-7, &mut s);
    s.push(',');
    write_number(2.5, &mut s);
    assert_eq!(s, "[1,-1.5e-7,2.5");
}
