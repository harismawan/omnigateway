//! The shortest round-trip digits of a double: Ryu (Ulf Adams, "Ryu: fast
//! float-to-string conversion", PLDI 2018), with ECMAScript's choice among
//! the shortest.
//!
//! A positive double is `m2 * 2^(e2 + 2)` for an integer `m2 < 2^53`. In
//! units of `2^e2` it is `mv = 4 * m2`, and the midpoints to its neighbours
//! are `mp = mv + 2` and `mm = mv - 2`, or `mv - 1` when it is a power of two
//! above the smallest normal (its lower neighbour is half as far away). The
//! reals strictly between the midpoints read back as the double, and so do
//! the midpoints themselves when `m2` is even (round half to even).
//!
//! [`shortest`] scales all three by `2^e2 / 10^e10` and keeps the integer
//! parts `vm`, `vr`, `vp`. `e10` is chosen so that the scale lies in
//! `[10, 100)`, putting them at least ten units apart: the answer then drops
//! at least one digit, and the first digit dropped is known. Near `e2 = 0`
//! (`q = 0` in [`shortest`]) the scale is `2^e2` or `5^-e2` itself instead:
//! the three are then exact, and may lie under ten units apart (as few as
//! three, at `e2 = 0`). Low digits of all three go together while a number
//! with one digit fewer still lies in the interval; the last digit dropped
//! from `vr` then rounds to the closest candidate. `vr_exact` (the scaling and
//! every digit dropped before the last were exact zeros) tells an exact half,
//! which keeps the even digit, from a half and a bit. `vm_exact` (the lower
//! midpoint is `vm` exactly, and reads back) admits the lower midpoint itself.
//!
//! Scaling is a 64 x 128-bit product and a shift: by an over-approximation of
//! `2^k / 5^q` ([`POW5_INV`]) for `e2 >= 0`, an under-approximation of `5^i`
//! ([`POW5`]) for `e2 < 0`. The paper bounds the bits an entry needs for the
//! floors to be exact for every input a double produces; 125 is what its
//! reference implementation uses for binary64. The tables are generated data,
//! regenerated from scratch with big integers by `ryu/tests.rs`.
//!
//! Of the two exactness flags only one can matter per sign of `e2` (see
//! [`shortest`]): ties need `e2 < 0`, a midpoint as the answer needs
//! `e2 >= 0`.

mod tables;

#[cfg(test)]
mod tests;

use tables::{POW5, POW5_INV};

/// Significant bits in a table entry: `2^(BITS - 1) <= POW5[i] < 2^BITS` and
/// `2^(BITS - 1) < POW5_INV[q] <= 2^BITS + 1`.
const BITS: u32 = 125;

/// The largest `q` with `5^q <= mp < 2^55 + 2`: no larger power of five
/// divides a midpoint.
const MAX_POW5_FACTOR: u32 = 23;

/// `floor(e * log10(2))` for `0 <= e <= 1650`.
fn log10_pow2(e: u32) -> u32 {
    ((u64::from(e) * 1_292_913_986) >> 32) as u32
}

/// `floor(e * log10(5))` for `0 <= e <= 1650`.
fn log10_pow5(e: u32) -> u32 {
    ((u64::from(e) * 3_002_053_309) >> 32) as u32
}

/// The bit length of `5^e`, `floor(e * log2(5)) + 1`, for `0 <= e <= 1650`.
fn pow5_bits(e: u32) -> u32 {
    ((u64::from(e) * 9_972_605_231) >> 32) as u32 + 1
}

/// `floor(m * factor / 2^shift)` for `64 <= shift < 128` and a quotient
/// below `2^64`, without the 192-bit product: the low 64 bits of
/// `m * factor` only carry into the rest.
fn mul_shift(m: u64, factor: u128, shift: u32) -> u64 {
    let low = u128::from(m) * u128::from(factor as u64);
    let high = u128::from(m) * (factor >> 64);
    (((low >> 64) + high) >> ((shift - 64) & 63)) as u64
}

/// The number of decimal digits of `x > 0`: `floor(bits * log10(2))`
/// (`1233 / 4096` is just above `log10(2)`) is the count or one short.
fn decimal_len(x: u64) -> usize {
    const POW10: [u64; 20] = [
        1,
        10,
        100,
        1_000,
        10_000,
        100_000,
        1_000_000,
        10_000_000,
        100_000_000,
        1_000_000_000,
        10_000_000_000,
        100_000_000_000,
        1_000_000_000_000,
        10_000_000_000_000,
        100_000_000_000_000,
        1_000_000_000_000_000,
        10_000_000_000_000_000,
        100_000_000_000_000_000,
        1_000_000_000_000_000_000,
        10_000_000_000_000_000_000,
    ];
    let guess = (((64 - x.leading_zeros()) * 1233) >> 12) as usize;
    guess + usize::from(x >= POW10[guess])
}

/// Whether `5^p` divides `x`.
fn divisible_by_pow5(mut x: u64, p: u32) -> bool {
    for _ in 0..p {
        if !x.is_multiple_of(5) {
            return false;
        }
        x /= 5;
    }
    true
}

/// ECMA-262 `Number::toString`'s `s`, `n - k` and `k` for a positive finite
/// double: `(s, e10, k)`, `s` with as few digits as possible such that
/// `s * 10^e10` reads back as `magnitude`; of those, the closest to
/// `magnitude`, and of two equally close the even one. `s` has `k <= 17`
/// digits and no trailing zero.
pub(super) fn shortest(magnitude: f64) -> (u64, i32, usize) {
    let bits = magnitude.to_bits();
    let fraction = bits & ((1 << 52) - 1);
    // Positive: the sign bit is clear, so this is the biased exponent.
    let biased = (bits >> 52) as u32;
    let (m2, e2) = if biased == 0 {
        (fraction, -1076)
    } else {
        (fraction | (1 << 52), biased as i32 - 1077)
    };
    let inclusive = m2.is_multiple_of(2);
    let mv = 4 * m2;
    let mp = mv + 2;
    let mm = mv - if fraction == 0 && biased > 1 { 1 } else { 2 };

    // `e10 = q` and `2^e2 / 10^q` lies in [10, 100) (q > 0) or is 2^e2 (q = 0).
    let (mut vr, mut vp, mut vm, e10, mut vr_exact, mut vm_exact);
    if e2 >= 0 {
        let e2 = e2.unsigned_abs();
        let q = log10_pow2(e2).saturating_sub(1);
        let factor = POW5_INV[q as usize];
        let shift = pow5_bits(q) - 1 + BITS + q - e2;
        vr = mul_shift(mv, factor, shift);
        vp = mul_shift(mp, factor, shift);
        vm = mul_shift(mm, factor, shift);
        e10 = q as i32;
        // No tie here. Halfway between `s * 10^r` and `(s + 1) * 10^r`, the
        // double would hold exactly `r - 1` factors of two, so
        // `r - 1 >= e2 + 2`; both candidates in the `2^(e2 + 2)`-wide
        // interval needs `10^r <= 2^(e2 + 2)`.
        vr_exact = false;
        // `2^q` divides `2^e2`, so a midpoint scales exactly when `5^q`
        // divides it.
        let small = q <= MAX_POW5_FACTOR;
        vm_exact = inclusive && small && divisible_by_pow5(mm, q);
        if !inclusive && small && divisible_by_pow5(mp, q) {
            vp -= 1;
        }
    } else {
        // `e10 = e2 + q` and `5^i / 2^q = 2^e2 / 10^e10` lies in [10, 100)
        // (q > 0) or is 5^-e2 (q = 0).
        let minus_e2 = e2.unsigned_abs();
        let q = log10_pow5(minus_e2).saturating_sub(1);
        let i = minus_e2 - q;
        let factor = POW5[i as usize];
        let shift = q + BITS - pow5_bits(i);
        vr = mul_shift(mv, factor, shift);
        vp = mul_shift(mp, factor, shift);
        vm = mul_shift(mm, factor, shift);
        e10 = e2 + q as i32;
        // `5^i` is odd: `vr` is exact when `2^q` divides `mv`.
        vr_exact = mv.trailing_zeros() >= q;
        // A midpoint is an odd multiple of `2^e2` or `2^(e2 + 1)`: its last
        // nonzero digit is no higher than the double's own, so it never has
        // fewer digits than the double, itself a candidate that wins any
        // tie in length. Whether a midpoint reads back never matters.
        vm_exact = false;
    }

    // Counted here, off the path of the loops: each digit dropped takes
    // one off, and rounding up never adds one (it would end in a zero,
    // which the loops would have dropped) except from an emptied `vr`.
    let vr_len = decimal_len(vr);
    let mut removed = 0;
    let output = if vr_exact || vm_exact {
        let mut last = 0;
        while vp / 10 > vm / 10 {
            vm_exact &= vm.is_multiple_of(10);
            vr_exact &= last == 0;
            last = vr % 10;
            vr /= 10;
            vp /= 10;
            vm /= 10;
            removed += 1;
        }
        if vm_exact {
            // The lower midpoint is a candidate and ends in a zero: drop
            // it. `vm > 0`, so this ends. `vr` sits at most halfway into
            // the interval, under ten units wide here, so the digits it
            // drops stay below 5 and the answer is `vm` (no tie either).
            while vm.is_multiple_of(10) {
                last = vr % 10;
                vr /= 10;
                vm /= 10;
                removed += 1;
            }
        }
        if vr_exact && last == 5 && vr.is_multiple_of(2) {
            // Exactly halfway: keep the even digit.
            last = 4;
        }
        vr + u64::from((vr == vm && !vm_exact) || last >= 5)
    } else {
        // Nothing is exact: a dropped 5 is a half and a bit, and `vm` lies
        // below the lower midpoint. Two digits at a time while possible.
        let mut round_up = false;
        while vp / 100 > vm / 100 {
            round_up = vr % 100 >= 50;
            vr /= 100;
            vp /= 100;
            vm /= 100;
            removed += 2;
        }
        while vp / 10 > vm / 10 {
            round_up = vr % 10 >= 5;
            vr /= 10;
            vp /= 10;
            vm /= 10;
            removed += 1;
        }
        vr + u64::from(vr == vm || round_up)
    };
    (
        output,
        e10 + removed as i32,
        vr_len.saturating_sub(removed).max(1),
    )
}
