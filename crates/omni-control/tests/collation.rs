//! `locale_compare` against the order ICU's root collation gave ASCII text,
//! frozen in `fixtures/collation-icu-root.json` while `icu_collator` 2.4
//! (default options: tertiary strength, non-ignorable) was still the
//! comparator. Each set stores, per string, the rank of its tie group in ICU's
//! sorted order; the comparator must give every ordered pair the sign of the
//! rank difference, which pins the result at every level and every tie.
//! (At capture, ICU at secondary strength agreed with primary strength on
//! every pair of every set: ASCII has no secondary differences.)
//!
//! Sets: every ASCII code unit alone; every one- and two-unit string over
//! [`ALPHABET`]; a hand-written corpus (stored verbatim in the fixture);
//! seeded random strings with case, control-character and punctuation
//! variants. The generated sets are rebuilt here and checked against a hash
//! of the strings ICU saw, so a generator edit fails loudly instead of
//! comparing against ranks of other strings.

use omni_control::api::locale_compare;
use std::cmp::Ordering;

/// Controls (ICU: completely ignorable), whitespace, every punctuation and
/// symbol group, digits, and letters in both cases.
const ALPHABET: &str =
    "\u{0}\u{1}\u{1f}\u{7f}\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$019aAbBzZ";

fn singles() -> Vec<Vec<u16>> {
    (0..128u16).map(|u| vec![u]).collect()
}

fn doubles() -> Vec<Vec<u16>> {
    let alphabet: Vec<u16> = ALPHABET.encode_utf16().collect();
    let mut out = vec![Vec::new()];
    out.extend(alphabet.iter().map(|&a| vec![a]));
    for &a in &alphabet {
        for &b in &alphabet {
            out.push(vec![a, b]);
        }
    }
    out
}

/// splitmix64: deterministic, no dependency.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const PUNCT: &[u8] = b" _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$\t";

fn random_unit(rng: &mut Rng) -> u16 {
    match rng.below(10) {
        0..=3 => {
            let letter = b'a' + rng.below(26) as u8;
            u16::from(if rng.below(2) == 0 {
                letter
            } else {
                letter.to_ascii_uppercase()
            })
        }
        4 => u16::from(b'0' + rng.below(10) as u8),
        5..=6 => u16::from(PUNCT[rng.below(PUNCT.len() as u64) as usize]),
        7 => {
            let c = rng.below(33) as u16;
            if c == 32 { 0x7f } else { c }
        }
        _ => rng.below(128) as u16,
    }
}

fn random() -> Vec<Vec<u16>> {
    let mut rng = Rng(0x5eed_c011_a7e5);
    let mut out = Vec::new();
    for _ in 0..600 {
        let len = rng.below(11) as usize;
        let base: Vec<u16> = (0..len).map(|_| random_unit(&mut rng)).collect();
        // A case variant: same primary weights, tertiary differences.
        let mut cased = base.clone();
        for u in &mut cased {
            if rng.below(2) == 0 && (*u as u8).is_ascii_alphabetic() {
                *u ^= 0x20;
            }
        }
        // An ignorable inserted: equal to `base` at every level.
        let mut spaced = base.clone();
        let at = rng.below(base.len() as u64 + 1) as usize;
        spaced.insert(at, [0u16, 1, 0x1f, 0x7f, 0x08][rng.below(5) as usize]);
        // One unit replaced by another: a primary difference.
        let mut swapped = base.clone();
        if !swapped.is_empty() {
            let at = rng.below(swapped.len() as u64) as usize;
            swapped[at] = random_unit(&mut rng);
        }
        out.extend([base, cased, spaced, swapped]);
    }
    out
}

fn fnv(set: &[Vec<u16>]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for s in set {
        for &u in s.iter().chain(&[0xffff]) {
            for b in u.to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    format!("{h:016x}")
}

fn shown(s: &[u16]) -> String {
    serde_json::to_string(&String::from_utf16_lossy(s)).expect("json")
}

fn fixture() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/collation-icu-root.json")).expect("fixture")
}

fn ranks_of(value: &serde_json::Value) -> Vec<i64> {
    value
        .as_array()
        .expect("ranks")
        .iter()
        .map(|r| r.as_i64().expect("rank"))
        .collect()
}

/// Every ordered pair must have the sign of its rank difference.
fn check(name: &str, set: &[Vec<u16>], ranks: &[i64]) {
    assert_eq!(set.len(), ranks.len(), "{name}: size");
    let mut wrong = Vec::new();
    for (i, a) in set.iter().enumerate() {
        for (j, b) in set.iter().enumerate() {
            let want = ranks[i].cmp(&ranks[j]);
            let got = locale_compare(a, b);
            if got != want {
                wrong.push(format!(
                    "{} vs {}: want {want:?}, got {got:?}",
                    shown(a),
                    shown(b)
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{name}: {} of {} pairs differ from ICU, first: {:#?}",
        wrong.len(),
        set.len() * set.len(),
        &wrong[..wrong.len().min(12)]
    );
}

fn generated(name: &str, set: &[Vec<u16>]) {
    let f = fixture();
    let entry = &f[name];
    assert_eq!(
        entry["fnv"].as_str(),
        Some(fnv(set).as_str()),
        "{name}: generator changed; the frozen ranks are for other strings"
    );
    check(name, set, &ranks_of(&entry["ranks"]));
}

#[test]
fn every_ascii_unit_alone_sorts_as_icu_root() {
    generated("singles", &singles());
}

#[test]
fn every_two_unit_string_over_the_alphabet_sorts_as_icu_root() {
    generated("doubles", &doubles());
}

#[test]
fn random_strings_and_their_variants_sort_as_icu_root() {
    generated("random", &random());
}

#[test]
fn corpus_sorts_as_icu_root() {
    let f = fixture();
    let rows = f["corpus"].as_array().expect("corpus");
    let set: Vec<Vec<u16>> = rows
        .iter()
        .map(|r| r[0].as_str().expect("text").encode_utf16().collect())
        .collect();
    let ranks: Vec<i64> = rows.iter().map(|r| r[1].as_i64().expect("rank")).collect();
    check("corpus", &set, &ranks);
}

/// Text ICU orders but this comparator only approximates: it must still be
/// a total preorder (a sort may panic on one that is not), with ASCII
/// placed before every other unit at the primary level.
#[test]
fn non_ascii_is_a_deterministic_total_preorder() {
    let mut rng = Rng(7);
    let pool: Vec<u16> = [
        0x61, 0x41, 0x7a, 0x5a, 0x30, 0x2d, 0x01, 0xe9, 0xc9, 0xe4, 0x301, 0x4e2d, 0xd83d, 0xde00,
        0xfffe, 0xffff, 0x80, 0xa0,
    ]
    .to_vec();
    let set: Vec<Vec<u16>> = (0..300)
        .map(|_| {
            (0..rng.below(5))
                .map(|_| pool[rng.below(pool.len() as u64) as usize])
                .collect()
        })
        .collect();
    for a in &set {
        assert_eq!(locale_compare(a, a), Ordering::Equal);
        for b in &set {
            assert_eq!(locale_compare(a, b), locale_compare(b, a).reverse());
            for c in set.iter().step_by(7) {
                let (ab, bc) = (locale_compare(a, b), locale_compare(b, c));
                if ab == bc || bc == Ordering::Equal {
                    assert_eq!(locale_compare(a, c), ab, "{a:?} {b:?} {c:?}");
                } else if ab == Ordering::Equal {
                    assert_eq!(locale_compare(a, c), bc, "{a:?} {b:?} {c:?}");
                }
            }
        }
    }
    // After every ASCII letter, before nothing ASCII.
    for unit in [0x80u16, 0xe9, 0x4e2d, 0xffff] {
        assert_eq!(locale_compare(&[unit], &[0x5a]), Ordering::Greater);
        assert_eq!(locale_compare(&[unit], &[0x7a]), Ordering::Greater);
    }
    // Distinct non-ASCII units are never ignorable nor equal.
    assert_eq!(locale_compare(&[0x61, 0xe9], &[0x61]), Ordering::Greater);
    assert_eq!(locale_compare(&[0xe9], &[0xc9]), Ordering::Greater);
}
