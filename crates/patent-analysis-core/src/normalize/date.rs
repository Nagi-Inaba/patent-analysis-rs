use std::fmt;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: u32,
    month: u32,
    day: u32,
}

fn month_days(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    }
}

fn year_start(year: u32) -> u32 {
    let prior = year - 1;
    365 * prior + prior / 4 - prior / 100 + prior / 400
}

fn digits(value: &str) -> Option<u32> {
    (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| value.parse().ok())
        .flatten()
}

impl Date {
    fn new(year: u32, month: u32, day: u32) -> Option<Self> {
        ((1..=9999).contains(&year) && (1..=month_days(year, month)).contains(&day))
            .then_some(Self { year, month, day })
    }

    pub fn iso(value: &str) -> Option<Self> {
        if !value.is_ascii() || value.len() != 10 || &value[4..5] != "-" || &value[7..8] != "-" {
            return None;
        }
        Self::new(
            digits(&value[..4])?,
            digits(&value[5..7])?,
            digits(&value[8..])?,
        )
    }

    fn from_ordinal(ordinal: u32) -> Self {
        let mut year = ordinal / 365 + 1;
        while year_start(year) > ordinal {
            year -= 1;
        }
        let mut day = ordinal - year_start(year);
        let mut month = 1;
        while day >= month_days(year, month) {
            day -= month_days(year, month);
            month += 1;
        }
        Self {
            year,
            month,
            day: day + 1,
        }
    }

    pub fn minus_18_months(self) -> Self {
        let absolute = (self.year - 1) * 12 + self.month - 1;
        let target = absolute.saturating_sub(18);
        let year = target / 12 + 1;
        let month = target % 12 + 1;
        let day = if absolute < 18 {
            1
        } else {
            self.day.min(month_days(year, month))
        };
        Self { year, month, day }
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

pub enum AutoDate {
    Year(u32),
    Day(Date),
}

impl AutoDate {
    pub fn year(&self) -> u32 {
        match self {
            Self::Year(year) => *year,
            Self::Day(date) => date.year,
        }
    }
}

pub fn auto(value: &str) -> Option<AutoDate> {
    let clean: String = crate::unicode16::trim(value).nfkc().collect();
    if let Some(n) = digits(&clean) {
        return match clean.len() {
            4 if n > 0 => Some(AutoDate::Year(n)),
            8 => Date::new(n / 10_000, n / 100 % 100, n % 100).map(AutoDate::Day),
            // Serial 1 is 1900-01-01. Published serials are past the fictitious
            // 1900-02-29, so they are one day ahead of the Gregorian count.
            5 if (20_000..=60_000).contains(&n) => {
                Some(AutoDate::Day(Date::from_ordinal(year_start(1900) + n - 2)))
            }
            _ => None,
        };
    }
    let separator = if clean.contains('-') { '-' } else { '/' };
    let mut parts = clean.split(separator);
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if year.len() != 4 || month.len() > 2 || day.len() > 2 || parts.next().is_some() {
        return None;
    }
    Date::new(digits(year)?, digits(month)?, digits(day)?).map(AutoDate::Day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_date_forms_and_serial_boundaries() {
        assert!(matches!(auto("２０２４"), Some(AutoDate::Year(2024))));
        for input in ["20240515", "2024-05-15", "2024/5/15", "45427"] {
            assert!(
                matches!(auto(input), Some(AutoDate::Day(day)) if day.to_string() == "2024-05-15")
            );
        }
        assert!(
            matches!(auto("20000"), Some(AutoDate::Day(day)) if day.to_string() == "1954-10-03")
        );
        assert!(
            matches!(auto("60000"), Some(AutoDate::Day(day)) if day.to_string() == "2064-04-08")
        );
        for bad in [
            "19999",
            "60001",
            "1900-02-29",
            "20230229",
            "2024/5-15",
            "2024/015/15",
            "2024-5-0",
            "+2024",
            "0000",
            "x2024",
        ] {
            assert!(auto(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn cutoff_is_calendar_based_and_clamps_the_day() {
        assert_eq!(
            Date::iso("2026-08-31")
                .unwrap()
                .minus_18_months()
                .to_string(),
            "2025-02-28"
        );
        assert_eq!(
            Date::iso("2025-08-31")
                .unwrap()
                .minus_18_months()
                .to_string(),
            "2024-02-29"
        );
        assert!(Date::iso("2024/02/29").is_none());
    }
}
