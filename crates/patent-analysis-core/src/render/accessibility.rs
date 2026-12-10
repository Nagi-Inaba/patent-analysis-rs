use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::RenderError;

fn opening(svg: &[u8]) -> Option<usize> {
    static ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"\A[ \t\r\n]+([A-Za-z][A-Za-z0-9:_-]*)[ \t\r\n]*=[ \t\r\n]*(?:"([^"]*)"|'([^']*)')"#,
        )
        .expect("static XML attribute pattern")
    });
    let length = svg.iter().position(|byte| *byte == b'>')?;
    let mut attributes = std::str::from_utf8(svg.get(..length)?)
        .ok()?
        .strip_prefix("<svg")?;
    let mut names = HashSet::new();
    while !attributes.trim_matches([' ', '\t', '\r', '\n']).is_empty() {
        let token = ATTRIBUTE.captures(attributes)?;
        let name = token.get(1)?.as_str();
        let value = token.get(2).or_else(|| token.get(3))?.as_str();
        if !names.insert(name)
            || value.contains(['<', '>', '&'])
            || value
                .chars()
                .any(|c| c < ' ' && !matches!(c, '\t' | '\r' | '\n'))
        {
            return None;
        }
        match name {
            "width" | "height" | "viewBox" => {}
            "xmlns" if value == "http://www.w3.org/2000/svg" || value.is_empty() => {}
            _ => return None,
        }
        attributes = attributes.get(token.get(0)?.end()..)?;
    }
    Some(length)
}

fn xml_text(raw: &str) -> String {
    use std::fmt::Write;
    let mut result = String::new();
    for character in raw.chars() {
        match character {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '\u{fffe}' | '\u{ffff}' => {
                let _ = write!(result, "\\u{:04x}", character as u32);
            }
            c if crate::unicode16::control_or_format(c) => {
                let _ = write!(result, "\\u{:04x}", c as u32);
            }
            c => result.push(c),
        }
    }
    result
}

pub(super) fn add(svg: &[u8], model: &Value, model_bytes: &[u8]) -> Result<Vec<u8>, RenderError> {
    let end = opening(svg).ok_or(RenderError::Unavailable)?;
    let title = model["title"]
        .as_str()
        .filter(|title| !title.is_empty() && title.chars().count() <= 4096)
        .ok_or(RenderError::Unavailable)?;
    let warnings = model["warnings"]
        .as_array()
        .ok_or(RenderError::Unavailable)?
        .len();
    let input_rows = model["population"]["input_rows"]
        .as_u64()
        .ok_or(RenderError::Unavailable)?;
    let analyzed_rows = model["population"]["analyzed_rows"]
        .as_u64()
        .ok_or(RenderError::Unavailable)?;
    let mut sha = Sha256::new();
    sha.update(model_bytes);
    sha.update(svg);
    let suffix = format!("{:x}", sha.finalize());
    let prefix = format!("pa-a11y-{}", &suffix[..24]);
    let id = format!("id=\"{prefix}-");
    if memchr::memmem::find(svg, id.as_bytes()).is_some() {
        return Err(RenderError::Unavailable);
    }
    let attributes = format!(
        " role=\"img\" aria-labelledby=\"{prefix}-title\" aria-describedby=\"{prefix}-desc\">"
    );
    let description = format!(
        "入力: {input_rows}行。分析対象: {analyzed_rows}件。警告: {warnings}件。\
数値、分析条件、警告の詳細は対応する集計表を参照してください。"
    );
    let metadata = format!(
        "<title id=\"{prefix}-title\">{}</title><desc id=\"{prefix}-desc\">{}</desc>",
        xml_text(title),
        xml_text(&description)
    );
    if metadata.len() > 64 * 1024 {
        return Err(RenderError::Unavailable);
    }
    let mut output = Vec::with_capacity(svg.len() + attributes.len() + metadata.len() - 1);
    output.extend(&svg[..end]);
    output.extend(attributes.as_bytes());
    output.extend(metadata.as_bytes());
    output.extend(&svg[end + 1..]);
    Ok(output)
}
