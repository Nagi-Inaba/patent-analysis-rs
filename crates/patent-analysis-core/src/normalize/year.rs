use crate::unicode16::decimal_digit;

/// A match requires ASCII 18/19/20/21 and two Unicode decimal scalars.
pub fn extract_year(value: &str) -> &str {
    let mut run_start = None;
    let mut digits = 0;
    for (end, scalar) in value
        .char_indices()
        .chain(std::iter::once((value.len(), '\0')))
    {
        if decimal_digit(scalar).is_some() {
            run_start.get_or_insert(end);
            digits += 1;
        } else {
            if let Some(start) = run_start.take()
                && digits == 4
                && matches!(
                    value.as_bytes().get(start..start + 2),
                    Some(b"18" | b"19" | b"20" | b"21")
                )
            {
                return &value[start..end];
            }
            digits = 0;
        }
    }
    ""
}

pub fn four_digit_year(value: &str) -> Option<i64> {
    let mut year = 0;
    let mut count = 0;
    for scalar in value.chars() {
        let digit = decimal_digit(scalar)?;
        year = year * 10 + i64::from(digit);
        count += 1;
        if count > 4 {
            return None;
        }
    }
    (count == 4).then_some(year)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_decimal_boundaries() {
        assert_eq!(extract_year("x20２４年"), "20２４");
        assert_eq!(extract_year("９2024/2100"), "2100");
        assert_eq!(extract_year("٢٠٢٤"), "");
        assert_eq!(four_digit_year("20２４"), Some(2024));
    }
}
