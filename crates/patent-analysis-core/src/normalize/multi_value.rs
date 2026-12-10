use std::collections::HashSet;

use unicode_normalization::UnicodeNormalization;

use crate::InspectError;
use crate::unicode16::{casefold, py_isspace, trim};

pub fn classification_role(role: &str) -> bool {
    let normalized: String = role.nfkc().collect();
    let mut key = String::new();
    let mut separator = false;
    for scalar in casefold(trim(&normalized)).chars() {
        if py_isspace(scalar) || scalar == '-' {
            if !separator {
                key.push('_');
            }
            separator = true;
        } else {
            separator = false;
            key.push(scalar);
        }
    }
    matches!(
        key.as_str(),
        "classification"
            | "ipc"
            | "main_ipc"
            | "cpc"
            | "fi"
            | "f_term"
            | "fterm"
            | "ftm"
            | "pcl"
            | "ipc分類"
            | "cpc分類"
            | "fi分類"
            | "fターム"
            | "特許分類"
            | "分類コード"
    )
}

pub fn split(value: &str, classification: bool) -> Result<Vec<&str>, InspectError> {
    let value = trim(value);
    if value.is_empty() || value == "(空白)" {
        return Ok(Vec::new());
    }
    let mut seen = HashSet::new();
    let mut values = Vec::new();
    let parts = value
        .split(|scalar| {
            (classification && scalar == ',')
                || matches!(scalar, '|' | ';' | '；' | '、' | '，' | '\r' | '\n')
        })
        .map(trim)
        .filter(|part| !part.is_empty());
    for (index, part) in parts.enumerate() {
        if index == 1000 {
            return Err(InspectError::Invalid);
        }
        if seen.insert(part) {
            values.push(part);
        }
    }
    Ok(values)
}
