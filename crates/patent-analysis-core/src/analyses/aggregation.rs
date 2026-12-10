use crate::inputs::{Measure, NormalizedRow};
use crate::unicode16::{decimal_digit, py_isspace, trim};

pub fn parse_number(value: &str) -> Option<f64> {
    let without_commas: String = trim(value).chars().filter(|&c| c != ',').collect();
    // Python's str.strip runs before comma removal. The subsequent float
    // conversion strips Unicode spaces but rejects ASCII separators U+001C–1F.
    let normalized =
        without_commas.trim_matches(|c| py_isspace(c) && !matches!(c, '\x1c'..='\x1f'));
    let mut characters = normalized.chars().peekable();
    let mut value = String::with_capacity(normalized.len());
    let mut previous_digit = false;
    while let Some(character) = characters.next() {
        if let Some(digit) = decimal_digit(character) {
            value.push(char::from(b'0' + digit));
            previous_digit = true;
        } else {
            if character == '_' {
                if !previous_digit || characters.peek().and_then(|&c| decimal_digit(c)).is_none() {
                    return None;
                }
            } else {
                value.push(character);
            }
            previous_digit = false;
        }
    }
    value.parse::<f64>().ok().filter(|value| value.is_finite())
}

pub fn row_number(row: &NormalizedRow, role: usize) -> Option<f64> {
    row.values[role]
        .iter()
        .find_map(|value| parse_number(value))
}

// CPython 3.14 float sum uses a compensated accumulator and preserves a
// non-finite primary sum when the compensation itself becomes non-finite.
pub fn sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut high: f64 = 0.0;
    let mut low: f64 = 0.0;
    for value in values {
        let next = high + value;
        low += if high.abs() >= value.abs() {
            (high - next) + value
        } else {
            (value - next) + high
        };
        high = next;
    }
    if low != 0.0 && low.is_finite() {
        high + low
    } else {
        high
    }
}

pub fn measure(rows: &[usize], mode: Measure, numbers: &[Option<f64>]) -> f64 {
    if mode == Measure::Count {
        return rows.len() as f64;
    }
    let mut values = rows.iter().filter_map(|&index| numbers[index]);
    match mode {
        Measure::Count => unreachable!(),
        Measure::Sum => sum(values),
        Measure::Average => {
            let mut count = 0;
            let total = sum(values.inspect(|_| count += 1));
            if count == 0 {
                0.0
            } else {
                total / f64::from(count)
            }
        }
        Measure::Min => values.next().map_or(0.0, |first| {
            values.fold(first, |best, value| if value < best { value } else { best })
        }),
        Measure::Max => values.next().map_or(0.0, |first| {
            values.fold(first, |best, value| if value > best { value } else { best })
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_numbers_and_compensated_sum() {
        assert_eq!(parse_number(" １_٢٣,٤.٥e+0 "), Some(1234.5));
        for bad in ["_1", "1_.0", "1e_0", "nan", "inf", "1e400"] {
            assert_eq!(parse_number(bad), None);
        }
        assert_eq!(sum([1e16, 1.0, -1e16].into_iter()), 1.0);
    }

    #[test]
    fn float_trims_whitespace_exposed_by_removed_commas() {
        for value in [", 1", "1 ,", "1\u{a0},"] {
            assert_eq!(parse_number(value), Some(1.0));
        }
        assert_eq!(parse_number(",  -2.5  ,"), Some(-2.5));
        assert_eq!(parse_number("\x1c1.25\x1c"), Some(1.25));
        assert_eq!(parse_number(",\x1c2.25"), None);
    }
}
