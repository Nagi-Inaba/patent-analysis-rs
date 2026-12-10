/// The reference compares calendar dates only when both sides are valid.
pub fn date_key(raw: &str) -> Option<u32> {
    let value = raw.trim_matches(crate::catalog::is_space).as_bytes();
    if value.len() != 10 || !matches!(value[4], b'-' | b'/') || value[7] != value[4] {
        return None;
    }
    let number = |slice: &[u8]| {
        slice.iter().try_fold(0_u32, |n, digit| {
            digit
                .is_ascii_digit()
                .then(|| n * 10 + u32::from(digit - b'0'))
        })
    };
    let year = number(&value[..4])?;
    let month = number(&value[5..7])?;
    let day = number(&value[8..])?;
    if year == 0 {
        return None;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let last = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (1..=last)
        .contains(&day)
        .then_some(year * 10_000 + month * 100 + day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_date_and_separator() {
        assert_eq!(date_key(" \u{feff}2000/02/29"), Some(20000229));
        for bad in [
            "1900-02-29",
            "0000-02-29",
            "2000/02-29",
            "2000-2-29",
            "2000-04-31",
        ] {
            assert_eq!(date_key(bad), None);
        }
    }
}
