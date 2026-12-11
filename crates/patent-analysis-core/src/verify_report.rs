use std::{
    collections::{BTreeMap, HashMap},
    ffi::{OsStr, OsString},
    ops::Range,
    sync::LazyLock,
};

use regex::Regex;
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;

use crate::{
    access::VerifiedDirectory,
    dataset::{Dataset, SnapshotLimit},
    normalize::date::Date,
};

const MAX_REPORT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ANALYSIS_BYTES: u64 = 8 * 1024 * 1024;
const MAX_ANALYSES_BYTES: u64 = 32 * 1024 * 1024;
const MAX_FINDINGS: usize = 1_000;

static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"[-+−＋－]?(?:(?:[0-9０-９]{1,3}(?:[,，][0-9０-９]{3})+|[0-9０-９]+)(?:[.．][0-9０-９]+)?|[.．][0-9０-９]+)(?:[eE][-+]?[0-9０-９]+)?[%％]?"
).unwrap()
});
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\{(.+?)\}\}").unwrap());
static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(?:https?://|ftp://|www\.)[^\s<>\]`"｜。、，）]+"#).unwrap()
});
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]{4}-[0-9]{2}-[0-9]{2}").unwrap());
static CLASS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-HY][0-9]{2}(?:[A-Z](?:[ \t]*[0-9]{1,4}/[0-9]{2,6})?)?").unwrap()
});
static PUBLICATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"(?i)(?:(?:WO|EP|US|JP|CN|KR|DE|FR|GB|CA|AU|TW|RU|ES|IT|BR|IN|PCT/[A-Z]{2})[ \t]*[0-9]{4,}(?:[-/][0-9]+)?(?:[ \t]*[A-Z][0-9]?)?|(?:特開|特表|特許|再公表|実開|実用新案登録)[ \t]*(?:(?:昭|平|令|昭和|平成|令和)[ \t]*)?[0-9]{1,}(?:[-－][0-9]+)?号?)"
).unwrap()
});
static LIST_ITEM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ {0,3}(?:[-+*][ \t]|[0-9]{1,9}[.)][ \t])").unwrap());
static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^ {0,3}(?:#{1,6}[ \t]+(?:第[ \t]*)?(?:[0-9]+\.)*[0-9]+(?:[.)、章節])?(?:[ \t]+|$)|[0-9]{1,9}[.)][ \t]+)"
).unwrap()
});

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyError {
    Access,
    Contract(&'static str),
}

fn contract(message: &'static str) -> VerifyError {
    VerifyError::Contract(message)
}

struct Findings {
    items: Vec<Value>,
    truncated: bool,
}

impl Findings {
    fn add(&mut self, code: &str, line: usize, excerpt: &str) {
        if self.items.len() >= MAX_FINDINGS {
            self.truncated = true;
        } else {
            let excerpt: String = excerpt
                .trim()
                .chars()
                .filter(|ch| !ch.is_control())
                .take(160)
                .collect();
            self.items
                .push(json!({"code": code, "line": line, "excerpt": excerpt}));
        }
    }
}

#[derive(Default)]
struct Ranges(Vec<Range<usize>>);

impl Ranges {
    fn push(&mut self, range: Range<usize>) {
        self.0.push(range);
    }

    fn merge(&mut self) {
        self.0.sort_unstable_by_key(|item| (item.start, item.end));
        let mut used: usize = 0;
        for index in 0..self.0.len() {
            let range = self.0[index].clone();
            if used > 0 && range.start <= self.0[used - 1].end {
                self.0[used - 1].end = self.0[used - 1].end.max(range.end);
            } else {
                self.0[used] = range;
                used += 1;
            }
        }
        self.0.truncate(used);
    }

    fn touches(&self, range: &Range<usize>) -> bool {
        self.0
            .get(self.0.partition_point(|item| item.end <= range.start))
            .is_some_and(|item| item.start < range.end)
    }
}

fn tick_runs(line: &str) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = None;
    for (index, byte) in line.bytes().chain([0]).enumerate() {
        if byte == b'`' {
            start.get_or_insert(index);
        } else if let Some(start) = start.take() {
            runs.push(start..index);
        }
    }
    runs
}

fn inline_code(line: &str) -> Ranges {
    let runs = tick_runs(line);
    let mut next = HashMap::new();
    let mut closes = vec![None; runs.len()];
    for (index, run) in runs.iter().enumerate().rev() {
        closes[index] = next.insert(run.len(), index);
    }
    let mut exclusions = Ranges::default();
    let mut index = 0;
    while index < runs.len() {
        if let Some(end) = closes[index] {
            exclusions.push(runs[index].start..runs[end].end);
            index = end + 1;
        } else {
            index += 1;
        }
    }
    exclusions
}

fn fence(line: &str) -> Option<(u8, usize, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let kind = *trimmed.as_bytes().first()?;
    if !matches!(kind, b'`' | b'~') {
        return None;
    }
    let count = trimmed.bytes().take_while(|byte| *byte == kind).count();
    (count >= 3).then(|| (kind, count, &trimmed[count..]))
}

fn comments<'a>(
    line: &'a str,
    hidden: &Ranges,
    in_comment: &mut bool,
) -> Vec<(Range<usize>, Option<&'a str>)> {
    let mut output = Vec::new();
    let mut next = 0;
    if *in_comment {
        if let Some(end) = line.find("-->") {
            output.push((0..end + 3, None));
            next = end + 3;
            *in_comment = false;
        } else {
            return vec![(0..line.len(), None)];
        }
    }
    while let Some(offset) = line[next..].find("<!--") {
        let start = next + offset;
        next = start + 4;
        if hidden.touches(&(start..next)) {
            continue;
        }
        if let Some(offset) = line[next..].find("-->") {
            let end = next + offset;
            output.push((start..end + 3, Some(line[next..end].trim())));
            next = end + 3;
        } else {
            output.push((start..line.len(), None));
            *in_comment = true;
            break;
        }
    }
    output
}

fn pointer_valid(pointer: &str) -> bool {
    (pointer.is_empty() || pointer.starts_with('/'))
        && pointer
            .split('~')
            .skip(1)
            .all(|chunk| chunk.starts_with(['0', '1']))
}

fn lookup<'a>(documents: &'a BTreeMap<String, Value>, reference: &str) -> Option<&'a Value> {
    if let Some((id, pointer)) = reference.split_once(':') {
        if !pointer_valid(pointer) {
            return None;
        }
        let document = documents.get(id)?;
        return document.pointer(pointer);
    }
    let (id, mut value) = documents.iter().rev().find(|(id, _)| {
        reference
            .strip_prefix(id.as_str())
            .is_some_and(|tail| tail.starts_with('.'))
    })?;
    for segment in reference[id.len() + 1..].split('.') {
        value = match value {
            Value::Object(fields) => fields.get(segment)?,
            Value::Array(items) => items.get(segment.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(value)
}

fn decimal(text: &str) -> Option<(f64, f64, bool)> {
    if !NUMBER
        .find(text)
        .is_some_and(|found| found.len() == text.len())
    {
        return None;
    }
    let text: String = text
        .nfkc()
        .filter(|ch| *ch != ',')
        .map(|ch| if ch == '−' { '-' } else { ch })
        .collect();
    let percent = text.ends_with('%');
    let text = text.strip_suffix('%').unwrap_or(&text);
    let (base, exponent) = if let Some((base, exp)) = text.split_once(['e', 'E']) {
        (base, exp.parse::<i32>().ok()?)
    } else {
        (text, 0)
    };
    let digits = base
        .split_once('.')
        .map_or(0, |(_, suffix)| suffix.len() as i32);
    if !(-324..=308).contains(&exponent) {
        return None;
    }
    let value: f64 = text.parse().ok()?;
    value.is_finite().then(|| {
        (
            value,
            (0.5 * 10_f64.powi(exponent.saturating_sub(digits))).max(1e-6),
            percent,
        )
    })
}

fn expected(reference: &str, value: &Value, display: &str) -> bool {
    if let (Some(actual), Some((shown, tolerance, percent))) = (value.as_f64(), decimal(display)) {
        let field = reference.rsplit(['/', '.']).next().unwrap_or_default();
        let actual = if percent && !field.ends_with("_percent") && field != "percent" {
            actual * 100.0
        } else {
            actual
        };
        return (actual - shown).abs() <= tolerance;
    }
    if let Ok(typed) = serde_json::from_str::<Value>(display) {
        return *value == typed;
    }
    value.as_str() == Some(display)
}

fn check_reference(
    documents: &BTreeMap<String, Value>,
    reference: &str,
    display: Option<&str>,
) -> Option<&'static str> {
    let Some(value) = lookup(documents, reference) else {
        return Some("invalid_reference");
    };
    if display.is_some_and(|display| !expected(reference, value, display)) {
        return Some("value_mismatch");
    }
    None
}

fn placeholder(documents: &BTreeMap<String, Value>, body: &str) -> Option<&'static str> {
    let body = body.trim();
    if lookup(documents, body).is_some() {
        return None;
    }
    if let Some((reference, display)) = body.rsplit_once('=') {
        return check_reference(documents, reference.trim(), Some(display.trim()));
    }
    Some("invalid_reference")
}

fn quote(line: &str) -> Option<(&str, &str, &str)> {
    let rest = line
        .trim_start()
        .strip_prefix('>')?
        .trim_start()
        .strip_prefix('[')?;
    let (address, text) = rest.split_once(']')?;
    let (key, field) = address.split_once(':')?;
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| text.strip_prefix('「').and_then(|s| s.strip_suffix('」')))?;
    Some((key.trim(), field.trim(), text))
}

struct Excerpts {
    data: Dataset,
    by_key: HashMap<String, Option<usize>>,
}

impl Excerpts {
    fn new(data: Dataset, key: &str) -> Result<Self, VerifyError> {
        let column = data
            .header
            .iter()
            .position(|item| item == key)
            .ok_or(contract("Dataset key column is unknown"))?;
        let mut by_key = HashMap::new();
        for (index, row) in data.rows.iter().enumerate() {
            if !row[column].trim().is_empty() {
                by_key
                    .entry(row[column].clone())
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(index));
            }
        }
        Ok(Self { data, by_key })
    }

    fn contains(&self, key: &str, name: &str, text: &str) -> bool {
        let field = self.data.header.iter().position(|field| field == name);
        match (self.by_key.get(key), field) {
            (Some(Some(row)), Some(column)) => {
                !text.is_empty() && self.data.rows[*row][column].contains(text)
            }
            _ => false,
        }
    }
}

fn excerpt(line: &str, range: Range<usize>) -> &str {
    let start = line.ceil_char_boundary(range.start.saturating_sub(40));
    let end = line.floor_char_boundary(line.len().min(range.end + 80));
    &line[start..end]
}

fn ascii_edge(line: &str, start: usize, end: usize) -> bool {
    !line
        .as_bytes()
        .get(start.wrapping_sub(1))
        .is_some_and(u8::is_ascii_alphanumeric)
        && !line
            .as_bytes()
            .get(end)
            .is_some_and(u8::is_ascii_alphanumeric)
}

fn add_exemptions(line: &str, ranges: &mut Ranges) {
    ranges.0.extend(
        DATE.find_iter(line)
            .filter(|dated| {
                let before = line.as_bytes().get(dated.start().wrapping_sub(1));
                let after = line.as_bytes().get(dated.end());
                !before.is_some_and(u8::is_ascii_digit)
                    && !after.is_some_and(u8::is_ascii_digit)
                    && Date::iso(dated.as_str()).is_some()
            })
            .map(|m| m.range()),
    );
    ranges.0.extend(
        CLASS
            .find_iter(line)
            .filter(|m| {
                ascii_edge(line, m.start(), m.end()) && line.as_bytes().get(m.end()) != Some(&b'/')
            })
            .map(|m| m.range()),
    );
    ranges.0.extend(
        PUBLICATION
            .find_iter(line)
            .filter(|m| ascii_edge(line, m.start(), m.end()))
            .map(|m| m.range()),
    );
    ranges.0.extend(HEADING.find_iter(line).map(|m| m.range()));
}

fn inspect_line(
    line: &str,
    line_number: usize,
    strict: bool,
    documents: &BTreeMap<String, Value>,
    excerpts: Option<&Excerpts>,
    in_comment: &mut bool,
    findings: &mut Findings,
) -> Result<(), VerifyError> {
    let mut hidden = inline_code(line);
    hidden.0.extend(URL.find_iter(line).map(|m| m.range()));
    hidden.merge();
    let comments = comments(line, &hidden, in_comment);
    let visible_quote =
        !hidden.touches(&(0..1)) && !comments.iter().any(|(range, _)| range.start == 0);
    if strict
        && visible_quote
        && let Some((key, column, text)) = quote(line)
    {
        let excerpts = excerpts.ok_or(contract(
            "Dataset quotations require --dataset and --key-column",
        ))?;
        if !excerpts.contains(key, column, text) {
            findings.add("excerpt_mismatch", line_number, line);
        }
        return Ok(());
    }
    let mut ranges = Ranges(
        comments
            .iter()
            .map(|(range, _)| range.clone())
            .chain(hidden.0.iter().cloned())
            .collect(),
    );
    ranges.merge();
    let mut backed = Vec::new();
    for field in PLACEHOLDER.captures_iter(line) {
        let all = field.get(0).unwrap();
        if ranges.touches(&all.range()) {
            continue;
        }
        if let Some(code) = placeholder(documents, &field[1]) {
            findings.add(code, line_number, all.as_str());
        }
        backed.push(all.range());
    }
    ranges.0.append(&mut backed);
    ranges.merge();

    let numbers: Vec<_> = NUMBER.find_iter(line).collect();
    let mut allowance = HashMap::<&str, usize>::new();
    for (range, contents) in comments {
        let Some(contents) = contents else {
            continue;
        };
        if let Some(reference) = contents.strip_prefix("ref:") {
            let where_number = numbers.partition_point(|number| number.end() <= range.start);
            let number = where_number
                .checked_sub(1)
                .and_then(|index| numbers.get(index))
                .filter(|number| {
                    !ranges.touches(&number.range())
                        && line[number.end()..range.start]
                            .trim_matches(|c: char| c.is_whitespace() || c == '*' || c == '_')
                            .is_empty()
                });
            if let Some(number) = number {
                if let Some(code) =
                    check_reference(documents, reference.trim(), Some(number.as_str()))
                {
                    findings.add(code, line_number, line);
                }
                backed.push(number.range());
            } else {
                findings.add("invalid_reference", line_number, line);
            }
        } else if let Some(numbers) = contents.strip_prefix("allow-number:") {
            for value in NUMBER.find_iter(numbers) {
                *allowance.entry(value.as_str()).or_default() += 1;
            }
        }
    }
    if strict {
        ranges.0.append(&mut backed);
        add_exemptions(line, &mut ranges);
        ranges.merge();
        for number in numbers {
            let value = number.as_str();
            if ranges.touches(&number.range())
                || (value.len() == 4
                    && value
                        .parse::<u32>()
                        .is_ok_and(|year| (1900..=2199).contains(&year)))
            {
                continue;
            }
            if let Some(count) = allowance.get_mut(value)
                && *count > 0
            {
                *count -= 1;
                continue;
            }
            findings.add(
                "unbacked_number",
                line_number,
                excerpt(line, number.range()),
            );
        }
    }
    Ok(())
}

pub struct Options<'a> {
    pub analyses: &'a [OsString],
    pub dataset: Option<&'a OsStr>,
    pub key_column: Option<&'a str>,
    pub strict: bool,
}

pub fn verify(report: &OsStr, root: &OsStr, options: Options<'_>) -> Result<Value, VerifyError> {
    if !(1..=64).contains(&options.analyses.len()) {
        return Err(contract("Supply between one and 64 analysis documents"));
    }
    if options.dataset.is_some() != options.key_column.is_some() {
        return Err(contract(
            "--dataset and --key-column must be supplied together",
        ));
    }
    let root = VerifiedDirectory::open(root).map_err(|_| VerifyError::Access)?;
    let raw = root
        .read_relative(report, MAX_REPORT_BYTES)
        .map_err(|_| VerifyError::Access)?
        .1;
    let contents = std::str::from_utf8(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw))
        .map_err(|_| contract("Report must be UTF-8 Markdown"))?;
    let mut documents = BTreeMap::<String, Value>::new();
    let mut remaining = MAX_ANALYSES_BYTES;
    for name in options.analyses {
        let (_, raw) = root
            .read_relative(name, remaining.min(MAX_ANALYSIS_BYTES))
            .map_err(|_| VerifyError::Access)?;
        remaining -= raw.len() as u64;
        let document: Value = serde_json::from_slice(&raw)
            .map_err(|_| contract("Analysis document is not valid JSON"))?;
        let id = document["analysis_id"]
            .as_str()
            .or_else(|| {
                (document["receipt"]["algorithm_id"] == "ranking.v1").then_some("ranking.v1")
            })
            .filter(|id| !id.is_empty())
            .ok_or(contract("Analysis document requires an analysis_id"))?;
        if documents.insert(id.to_owned(), document).is_some() {
            return Err(contract("Analysis documents repeat the same analysis_id"));
        }
    }
    let excerpts = if let (Some(dataset), Some(key)) = (options.dataset, options.key_column) {
        let (_, data) = SnapshotLimit::default()
            .read(dataset, &root)
            .map_err(|error| {
                if matches!(
                    error,
                    crate::InspectError::Access | crate::InspectError::Read
                ) {
                    VerifyError::Access
                } else {
                    contract("Dataset input is invalid")
                }
            })?;
        Some(Excerpts::new(data, key)?)
    } else {
        None
    };

    let mut findings = Findings {
        items: Vec::new(),
        truncated: false,
    };
    let mut active_fence = None;
    let mut in_comment = false;
    let mut after_blank = true;
    let mut indented_code = false;
    let mut list = false;
    for (index, line) in contents.lines().enumerate() {
        if let Some((kind, length)) = active_fence {
            if fence(line).is_some_and(|(close, count, rest)| {
                kind == close && count >= length && rest.trim().is_empty()
            }) {
                active_fence = None;
                after_blank = true;
            }
            continue;
        }
        if !in_comment
            && let Some((kind, count, rest)) = fence(line)
            && (kind != b'`' || !rest.contains('`'))
        {
            active_fence = Some((kind, count));
            continue;
        }
        let indented = line.starts_with("    ") || line.starts_with('\t');
        if !in_comment && !list && indented && (after_blank || indented_code) {
            indented_code = true;
            continue;
        }
        let blank = line.trim().is_empty();
        if !blank {
            indented_code = false;
            if !indented {
                list = LIST_ITEM.is_match(line);
            }
        }
        after_blank = blank;
        inspect_line(
            line,
            index + 1,
            options.strict,
            &documents,
            excerpts.as_ref(),
            &mut in_comment,
            &mut findings,
        )?;
    }
    Ok(
        json!({"verified": findings.items.is_empty(), "findings": findings.items, "truncated": findings.truncated}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_compare_rounding_percent_units_and_strict_pointer_escapes() {
        let documents = BTreeMap::from([
            ("ranking".to_owned(), json!({"data":{"x":9}})),
            (
                "ranking.v2".to_owned(),
                json!({"data":{"x":10.2451,"x_percent":24.99,"a~2b":1,"path/part":[2,3]}}),
            ),
        ]);
        for reference in [
            "ranking.v2.data.x",
            "ranking.v2:/data/x=10.25",
            "ranking.v2:/data/x_percent=25.0%",
            "ranking.v2:/data/path~1part/1=3",
        ] {
            assert_eq!(placeholder(&documents, reference), None, "{reference}");
        }
        assert_eq!(
            placeholder(&documents, "ranking.v2:/data/a~2b"),
            Some("invalid_reference")
        );
        assert_eq!(
            placeholder(&documents, "ranking.v2:/data/path~1part/01"),
            Some("invalid_reference")
        );
        assert_eq!(
            placeholder(&documents, "ranking.v2:/data/x=10.23"),
            Some("value_mismatch")
        );
        assert_eq!(
            placeholder(&documents, "ranking.v2:/data/x_percent=0.25%"),
            Some("value_mismatch")
        );
    }

    #[test]
    fn strict_number_exemptions_keep_the_adjacent_number_visible() {
        let mut findings = Findings {
            items: Vec::new(),
            truncated: false,
        };
        let mut comment = false;
        let line = "分類A01B 1/00 C02F 10/20、日付2024-12-24、移行前1840、件数55。";
        inspect_line(
            line,
            6,
            true,
            &BTreeMap::new(),
            None,
            &mut comment,
            &mut findings,
        )
        .unwrap();
        assert_eq!(findings.items.len(), 2);
        assert_eq!(findings.items[1]["code"], "unbacked_number");
        assert_eq!(findings.items[1]["line"], 6);
    }
}
