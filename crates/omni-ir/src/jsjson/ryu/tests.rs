//! The tables and the logarithm shortcuts against exact big-integer
//! arithmetic computed here from scratch, and `shortest` on the cases each
//! of its rules exists for.

use super::{BITS, POW5, POW5_INV, decimal_len, log10_pow2, log10_pow5, pow5_bits, shortest};

/// A non-negative integer, little-endian base-2^32 limbs, no high zero limb.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Big(Vec<u32>);

impl Big {
    fn one() -> Self {
        Self(vec![1])
    }

    fn mul_small(&self, factor: u32) -> Self {
        let mut limbs = Vec::with_capacity(self.0.len() + 1);
        let mut carry = 0u64;
        for &limb in &self.0 {
            let product = u64::from(limb) * u64::from(factor) + carry;
            limbs.push(product as u32);
            carry = product >> 32;
        }
        if carry != 0 {
            limbs.push(carry as u32);
        }
        Self(limbs)
    }

    fn bit_len(&self) -> u32 {
        let top = *self.0.last().expect("non-zero");
        32 * (self.0.len() as u32 - 1) + (32 - top.leading_zeros())
    }

    fn bit(&self, at: u32) -> bool {
        self.0
            .get((at / 32) as usize)
            .is_some_and(|limb| limb >> (at % 32) & 1 == 1)
    }

    /// `floor(self / 2^shift)` when that has at most 128 bits, or
    /// `self * 2^-shift` for a negative shift.
    fn to_u128_shifted(&self, shift: i64) -> u128 {
        let mut value = 0u128;
        for at in (0..self.bit_len()).rev() {
            let at = i64::from(at);
            if at >= shift && self.bit(at as u32) {
                value |= 1u128 << (at - shift);
            }
        }
        value
    }

    fn twice_plus(&self, bit: bool) -> Self {
        let mut limbs = Vec::with_capacity(self.0.len() + 1);
        let mut carry = u32::from(bit);
        for &limb in &self.0 {
            limbs.push(limb << 1 | carry);
            carry = limb >> 31;
        }
        if carry != 0 {
            limbs.push(carry);
        }
        while limbs.len() > 1 && limbs.last() == Some(&0) {
            limbs.pop();
        }
        Self(limbs)
    }

    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }

    fn minus(&self, other: &Self) -> Self {
        let mut limbs = Vec::with_capacity(self.0.len());
        let mut borrow = 0i64;
        for (at, &limb) in self.0.iter().enumerate() {
            let mut d = i64::from(limb) - i64::from(other.0.get(at).copied().unwrap_or(0)) - borrow;
            borrow = i64::from(d < 0);
            if d < 0 {
                d += 1 << 32;
            }
            limbs.push(d as u32);
        }
        assert_eq!(borrow, 0, "minus underflow");
        while limbs.len() > 1 && limbs.last() == Some(&0) {
            limbs.pop();
        }
        Self(limbs)
    }

    /// `floor(2^k / self)`, which must fit 128 bits: binary long division.
    fn divide_power_of_two(&self, k: u32) -> u128 {
        let mut quotient = 0u128;
        let mut remainder = Self(vec![0]);
        for at in (0..=k).rev() {
            remainder = remainder.twice_plus(at == k);
            quotient <<= 1;
            if remainder.cmp(self) != std::cmp::Ordering::Less {
                remainder = remainder.minus(self);
                quotient |= 1;
            }
        }
        quotient
    }
}

fn powers(base: u32, count: usize) -> Vec<Big> {
    let mut out = vec![Big::one()];
    while out.len() < count {
        let next = out.last().expect("one").mul_small(base);
        out.push(next);
    }
    out
}

#[test]
fn tables_match_a_bignum_regeneration() {
    let pow5 = powers(5, POW5.len().max(POW5_INV.len()));
    let mut wrong = Vec::new();
    for (i, &entry) in POW5.iter().enumerate() {
        let len = pow5[i].bit_len();
        let want = pow5[i].to_u128_shifted(i64::from(len) - i64::from(BITS));
        if entry != want {
            wrong.push(format!("POW5[{i}] = {entry:#x}, want {want:#x}"));
        }
    }
    for (q, &entry) in POW5_INV.iter().enumerate() {
        let len = pow5[q].bit_len();
        let want = pow5[q].divide_power_of_two(len - 1 + BITS) + 1;
        if entry != want {
            wrong.push(format!("POW5_INV[{q}] = {entry:#x}, want {want:#x}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The first and last index each table serves, over every binary exponent
/// (`POW5[0]` is never read).
#[test]
fn tables_cover_exactly_the_double_exponents() {
    let mut inv = Vec::new();
    let mut pow = Vec::new();
    for e2 in -1076i32..=969 {
        if e2 >= 0 {
            inv.push(log10_pow2(e2 as u32).saturating_sub(1));
        } else {
            let q = log10_pow5(e2.unsigned_abs()).saturating_sub(1);
            pow.push(e2.unsigned_abs() - q);
        }
    }
    assert_eq!(inv.iter().min(), Some(&0));
    assert_eq!(
        inv.iter().max().map(|&q| q as usize + 1),
        Some(POW5_INV.len())
    );
    assert_eq!(pow.iter().min(), Some(&1));
    assert_eq!(pow.iter().max().map(|&i| i as usize + 1), Some(POW5.len()));
}

#[test]
fn logarithm_shortcuts_are_exact_floors() {
    let count = 1651;
    let pow2 = powers(2, count);
    let pow5 = powers(5, count);
    let pow10 = powers(10, count);
    // Both floors only grow with `e`: walk them up.
    let (mut floor2, mut floor5) = (0, 0);
    for e in 0..count {
        let at_most = |p: &Big, x: &Big| p.cmp(x) != std::cmp::Ordering::Greater;
        while at_most(&pow10[floor2 + 1], &pow2[e]) {
            floor2 += 1;
        }
        while at_most(&pow10[floor5 + 1], &pow5[e]) {
            floor5 += 1;
        }
        let e32 = e as u32;
        assert_eq!(log10_pow2(e32), floor2 as u32, "log10_pow2({e})");
        assert_eq!(log10_pow5(e32), floor5 as u32, "log10_pow5({e})");
        assert_eq!(pow5_bits(e32), pow5[e].bit_len(), "pow5_bits({e})");
    }
}

/// Every binary exponent, with the smallest and largest significand: the
/// table index and shift stay in range, and the digits read back.
#[test]
fn every_exponent_converts() {
    for biased in 0u64..2047 {
        for fraction in [0, 1, (1 << 52) - 1] {
            let value = f64::from_bits(biased << 52 | fraction);
            if value != 0.0 {
                let (digits, exponent, k) = shortest(value);
                let text = format!("{digits}e{exponent}");
                assert_eq!(text.parse::<f64>(), Ok(value), "{value:e}");
                assert_ne!(digits % 10, 0, "{value:e}: trailing zero");
                assert_eq!(k, digits.to_string().len(), "{value:e}: digit count");
            }
        }
    }
}

fn digits_of(value: f64) -> String {
    let (digits, exponent, k) = shortest(value);
    assert_eq!(k, digits.to_string().len(), "{value:e}: digit count");
    format!("{digits}e{exponent}")
}

/// An exact tie keeps the even digit (core's `{:e}` keeps the upper one),
/// unless the even one does not read back.
#[test]
fn exact_ties_keep_the_even_digit() {
    // 2^-25 = 2.98023223876953125e-8, halfway between ...12 and ...13.
    assert_eq!(digits_of(2f64.powi(-25)), "29802322387695312e-24");
    // 2^-24 = 5.9604644775390625e-8: ...062 does not read back.
    assert_eq!(digits_of(2f64.powi(-24)), "5960464477539063e-23");
}

/// A midpoint of an even significand reads back, so it is a candidate: 10^23
/// is exactly halfway between two doubles and the even one prints as `1e23`;
/// the odd one may not use it.
#[test]
fn midpoints_count_only_for_even_significands() {
    let below = 1e23f64;
    let above = f64::from_bits(below.to_bits() + 1);
    assert_eq!(below.to_bits() % 2, 0);
    assert_eq!(digits_of(below), "1e23");
    assert_eq!(digits_of(above), "10000000000000001e7");
}

/// With the lower midpoint exact, the digits dropped from `vr` are still
/// inexact: a dropped 5 over more digits rounds up, it is no tie.
#[test]
fn an_exact_lower_midpoint_makes_no_tie() {
    assert_eq!(
        digits_of(f64::from_bits(0x43a5_4efe_c769_4dee)),
        "7677223276992899e2"
    );
    assert_eq!(
        digits_of(f64::from_bits(0x444b_1ae4_d6e3_5d6c)),
        "10000000000036947e5"
    );
}

/// A power of two has its lower neighbour half as far away as its upper
/// one, except the smallest normal, whose lower neighbour is a subnormal
/// the same distance away.
#[test]
fn powers_of_two_use_the_closer_lower_neighbour() {
    let power = |biased: u64| f64::from_bits(biased << 52);
    assert_eq!(digits_of(power(1)), "22250738585072014e-324");
    assert_eq!(digits_of(power(2)), "4450147717014403e-323");
    assert_eq!(digits_of(power(2046)), "898846567431158e293");
    assert_eq!(digits_of(f64::from_bits(1)), "5e-324");
    assert_eq!(digits_of(f64::MAX), "17976931348623157e292");
}

#[test]
fn decimal_len_counts_digits_at_every_boundary() {
    let mut power = 1u64;
    for digits in 1..=20 {
        assert_eq!(decimal_len(power), digits, "{power}");
        if digits > 1 {
            assert_eq!(decimal_len(power - 1), digits - 1, "{}", power - 1);
        }
        power = power.saturating_mul(10);
    }
    for bits in 0..64 {
        let x = 1u64 << bits;
        assert_eq!(decimal_len(x), x.to_string().len(), "{x}");
        assert_eq!(decimal_len(x | (x - 1)), (x | (x - 1)).to_string().len());
    }
    assert_eq!(decimal_len(u64::MAX), 20);
}
