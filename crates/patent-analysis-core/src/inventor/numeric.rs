//! Finite inventor metrics, Python-compatible rounding and exact JSON boundaries.

use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{One, Signed, ToPrimitive, Zero};
use serde_json::{Value, json};

use crate::{InspectError, canonical_v2::python_json};

pub(crate) const MAX_RESULT_BYTES: usize = 200 * 1024;

pub(crate) fn checked(value: BigRational) -> Result<BigRational, InspectError> {
    if value.denom().is_zero() {
        return Err(InspectError::Invalid);
    }
    let value = value.reduced();
    if value.numer().bits().max(value.denom().bits()) > 128 {
        Err(InspectError::Invalid)
    } else {
        Ok(value)
    }
}

fn round_decimal_12(value: &BigRational) -> Result<f64, InspectError> {
    let scale = BigInt::from(1_000_000_000_000_u64);
    let scaled = value.numer().abs() * &scale;
    let mut quotient = &scaled / value.denom();
    let remainder = scaled % value.denom();
    let doubled = remainder * 2;
    if doubled > *value.denom()
        || (doubled == *value.denom() && (&quotient % 2_u8) != BigInt::zero())
    {
        quotient += BigInt::one();
    }
    if value.is_negative() {
        quotient = -quotient;
    }
    let rounded = BigRational::new(quotient, scale)
        .to_f64()
        .filter(|number| number.is_finite())
        .ok_or(InspectError::Invalid)?;
    Ok(if rounded == 0.0 { 0.0 } else { rounded })
}

pub(crate) fn round_ratio(value: &BigRational) -> Result<f64, InspectError> {
    let value = checked(value.clone())?;
    // With <=128-bit numerator/denominator, a nontie differs from a 12-place
    // midpoint by at least 1/(2*denominator*10^12). Decimal precision 160 has
    // vastly smaller error even at the largest possible magnitude. Exact
    // integer half-even rounding therefore matches that isolated context.
    round_decimal_12(&value)
}

pub(crate) fn round_float(value: f64) -> Result<f64, InspectError> {
    let value = BigRational::from_float(value).ok_or(InspectError::Invalid)?;
    // This path deliberately has no fraction-bit bound: an f64 can require
    // 1075 bits in its exact binary representation.
    round_decimal_12(&value)
}

pub(crate) fn exact(value: &BigRational) -> Result<Value, InspectError> {
    let value = checked(value.clone())?;
    Ok(
        json!({"value": round_ratio(&value)?, "numerator": value.numer().to_string(),
        "denominator": value.denom().to_string()}),
    )
}

/// CPython math.fsum's partials algorithm, including its final half-even fixup.
pub(crate) fn fsum(values: impl IntoIterator<Item = f64>) -> Result<f64, InspectError> {
    let mut partials: Vec<f64> = Vec::new();
    for mut value in values {
        if !value.is_finite() {
            return Err(InspectError::Invalid);
        }
        let mut kept = 0;
        for index in 0..partials.len() {
            let mut other = partials[index];
            if value.abs() < other.abs() {
                std::mem::swap(&mut value, &mut other);
            }
            let high = value + other;
            let low = other - (high - value);
            if low != 0.0 {
                partials[kept] = low;
                kept += 1;
            }
            value = high;
        }
        partials.truncate(kept);
        if !value.is_finite() {
            // Python raises on intermediate overflow even if later values
            // would cancel it; do not silently substitute an exact sum.
            return Err(InspectError::Invalid);
        }
        if value != 0.0 {
            partials.push(value);
        }
    }
    let Some(mut high) = partials.pop() else {
        return Ok(0.0);
    };
    let mut low = 0.0;
    while let Some(other) = partials.pop() {
        let previous = high;
        high = previous + other;
        low = other - (high - previous);
        if low != 0.0 {
            break;
        }
    }
    if partials
        .last()
        .is_some_and(|&tail| (low < 0.0 && tail < 0.0) || (low > 0.0 && tail > 0.0))
    {
        let doubled = low * 2.0;
        let next = high + doubled;
        if doubled == next - high {
            high = next;
        }
    }
    if high.is_finite() {
        Ok(high)
    } else {
        Err(InspectError::Invalid)
    }
}

pub(crate) fn person_token(kind: &str, value: &str) -> String {
    python_json(&json!([kind, value]), false, false)
}

pub(crate) fn json_size(value: &Value) -> Result<usize, InspectError> {
    Ok(python_json(value, false, false).len())
}

pub(crate) fn finish(value: Value, reserve_bytes: usize) -> Result<Value, InspectError> {
    let mut pending = vec![&value];
    while let Some(item) = pending.pop() {
        match item {
            Value::Number(number) if !number.is_f64() => {
                if number
                    .as_i64()
                    .is_none_or(|integer| integer.unsigned_abs() > 9_007_199_254_740_991)
                {
                    return Err(InspectError::Invalid);
                }
            }
            Value::Number(number) => {
                if number.as_f64().is_none_or(|number| !number.is_finite()) {
                    return Err(InspectError::Invalid);
                }
            }
            Value::Array(items) => pending.extend(items),
            Value::Object(items) => pending.extend(items.values()),
            _ => {}
        }
    }
    if json_size(&value)?
        .checked_add(reserve_bytes)
        .is_none_or(|size| size > MAX_RESULT_BYTES)
    {
        Err(InspectError::Invalid)
    } else {
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ratio(numerator: i64, denominator: i64) -> BigRational {
        BigRational::new(numerator.into(), denominator.into())
    }

    #[test]
    fn rational_rounding_and_binary_rounding_have_distinct_tie_choices() {
        assert_eq!(
            round_ratio(&ratio(2_469_135_780_247, 2_000_000_000_000))
                .unwrap()
                .to_bits(),
            0x3ff3_c0ca_428c_638a
        );
        assert_eq!(
            round_ratio(&ratio(2_469_135_780_249, 2_000_000_000_000))
                .unwrap()
                .to_bits(),
            0x3ff3_c0ca_428c_638a
        );
        assert_eq!(
            round_float(1.2345678901235).unwrap().to_bits(),
            0x3ff3_c0ca_428c_51f2
        );
        assert_eq!(
            round_float(1.2345678901245).unwrap().to_bits(),
            0x3ff3_c0ca_428c_7521
        );
        assert_eq!(
            round_ratio(&ratio(1, 2_000_000_000_000)).unwrap().to_bits(),
            0
        );
        assert_eq!(round_ratio(&ratio(3, 2_000_000_000_000)).unwrap(), 2e-12);
        assert_eq!(round_float(-0.0).unwrap().to_bits(), 0);
        assert_eq!(round_float(f64::from_bits(1)).unwrap().to_bits(), 0);
        assert_eq!(round_float(f64::MAX).unwrap(), f64::MAX);
        assert!(round_float(f64::INFINITY).is_err());
    }

    #[test]
    fn fraction_bit_bound_is_applied_after_reduction() {
        let wide = BigInt::one() << 256_usize;
        assert_eq!(
            checked(BigRational::new_raw(wide.clone(), wide)).unwrap(),
            BigRational::one()
        );
        assert!(checked(BigRational::from_integer(BigInt::one() << 128)).is_err());
        assert!(checked(BigRational::from_integer((BigInt::one() << 128) - 1)).is_ok());
        assert_eq!(
            exact(&ratio(-2, 6)).unwrap(),
            json!({"value": -0.333333333333, "numerator": "-1", "denominator": "3"})
        );
    }

    #[test]
    fn fsum_uses_exact_partials_and_half_even_correction() {
        assert_eq!(fsum([1e16, 1.0, -1e16]).unwrap(), 1.0);
        assert_eq!(
            fsum([1e-16, 1.0, 1e16]).unwrap().to_bits(),
            0x4341_c379_37e0_8001
        );
        assert_eq!(
            fsum([9_007_199_254_740_992.0, 1.0, 1.0]).unwrap().to_bits(),
            0x4340_0000_0000_0001
        );
        assert_eq!(fsum([-0.0]).unwrap().to_bits(), 0);
        assert!(fsum([1e308, 1e308, -1e308]).is_err());
    }

    #[test]
    fn compact_json_keeps_python_float_spelling_and_exact_byte_budget() {
        assert_eq!(json_size(&json!([0.0, "特"])).unwrap(), 11);
        assert_eq!(person_token("name", "A\n特"), "[\"name\",\"A\\n特\"]");
        assert!(finish(json!({"x": 9_007_199_254_740_992_u64}), 0).is_err());
        let value = json!({"x": "a"});
        let size = json_size(&value).unwrap();
        assert!(finish(value.clone(), MAX_RESULT_BYTES - size).is_ok());
        assert!(finish(value, MAX_RESULT_BYTES - size + 1).is_err());
    }

    #[test]
    fn seeded_cpython_rounding_and_fsum_bit_oracles() {
        // Fingerprints measured with signed CPython 3.14 against the frozen
        // inventor_numeric.number and math.fsum; no Python runtime is needed
        // during Rust tests. Each xor folds the full output binary64 bits.
        fn next(state: &mut u64) -> u64 {
            *state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            *state
        }
        fn fold(hash: u64, value: f64) -> u64 {
            (hash ^ value.to_bits()).wrapping_mul(0x100_0000_01b3)
        }
        let seed = 0x6a09_e667_f3bc_c909;
        let initial = 0xcbf2_9ce4_8422_2325;
        let mut state = seed;
        let mut hash = initial;
        let mut finite = 0;
        for _ in 0..2000 {
            let value = f64::from_bits(next(&mut state));
            if value.is_finite() {
                hash = fold(hash, round_float(value).unwrap());
                finite += 1;
            }
        }
        assert_eq!(finite, 1999);
        assert_eq!(hash, 0x553d_87f8_adc7_69e7);
        state = seed;
        hash = initial;
        for index in 0..1000 {
            let mut numerator =
                (BigInt::from(next(&mut state)) << 64_usize) + BigInt::from(next(&mut state));
            let denominator = ((BigInt::from(next(&mut state)) << 64_usize)
                + BigInt::from(next(&mut state)))
                | BigInt::one();
            if index % 2 == 1 {
                numerator = -numerator;
            }
            hash = fold(
                hash,
                round_ratio(&BigRational::new(numerator, denominator)).unwrap(),
            );
        }
        assert_eq!(hash, 0xc1bc_c3dc_e012_2eac);
        state = seed;
        hash = initial;
        for _ in 0..200 {
            let values = (0..32)
                .map(|_| {
                    let bits = next(&mut state);
                    let exponent = 256 + ((bits >> 52) % 1024);
                    f64::from_bits((bits & 0x800f_ffff_ffff_ffff) | (exponent << 52))
                })
                .collect::<Vec<_>>();
            hash = fold(hash, fsum(values).unwrap());
        }
        assert_eq!(hash, 0xe72a_dc54_970f_c1b0);
    }
}
