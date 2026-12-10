use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::unicode16::{decimal_digit, decimal_pattern, py_isspace, trim, uppercase};

static SYMBOL: LazyLock<Regex> = LazyLock::new(|| {
    let d = decimal_pattern();
    Regex::new(&format!(
        r"^([A-HY]) *({d}{{2}}) *([A-Zİ])(?:[ -]*({d}{{1,4}})(?: */ *({d}{{1,6}}))?)?(.*)$",
    ))
    .expect("compiled classification grammar")
});

fn text(value: &str) -> String {
    let normalized: String = value
        .nfkc()
        .map(|c| match c {
            '－' | 'ー' | '―' | '–' | '—' => '-',
            _ => c,
        })
        .collect();
    let normalized = uppercase(trim(&normalized));
    let mut output = String::new();
    let mut whitespace = false;
    for scalar in normalized.chars() {
        if py_isspace(scalar) {
            if !whitespace {
                output.push(' ');
            }
            whitespace = true;
        } else {
            whitespace = false;
            output.push(scalar);
        }
    }
    output
}

#[derive(Clone, Copy)]
pub enum Level {
    Full,
    Class,
    Subclass,
    MainGroup,
    Subgroup,
}

impl Level {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "full" => Self::Full,
            "class" => Self::Class,
            "subclass" => Self::Subclass,
            "main_group" => Self::MainGroup,
            "subgroup" => Self::Subgroup,
            _ => return None,
        })
    }
}

pub fn format(value: &str, level: Level) -> String {
    let normalized = text(value);
    let Some(capture) = SYMBOL.captures(&normalized) else {
        return normalized;
    };
    let mut prefix = format!("{}{}", &capture[1], &capture[2]);
    if matches!(level, Level::Class) {
        return prefix;
    }
    prefix.push_str(&capture[3]);
    if matches!(level, Level::Subclass) {
        return prefix;
    }
    if let Some(group) = capture.get(4) {
        let number = group
            .as_str()
            .chars()
            .fold(0_u32, |n, c| n * 10 + u32::from(decimal_digit(c).unwrap()));
        let subgroup = if matches!(level, Level::MainGroup) {
            "00"
        } else {
            capture.get(5).map_or("00", |m| m.as_str())
        };
        prefix.push_str(&format!(" {number}/{subgroup}"));
    }
    if !matches!(level, Level::Full) {
        return prefix;
    }
    let tail = trim(&capture[6]);
    if !tail.is_empty() {
        if !tail.starts_with('@') {
            prefix.push(' ');
        }
        prefix.push_str(tail);
    }
    prefix
}
