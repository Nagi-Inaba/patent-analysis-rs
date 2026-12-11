use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    iter::Peekable,
    slice::Iter,
};

use patent_analysis_core::{diff, verify_report};

use crate::{
    ALLOWED_ROOT, INPUT_MESSAGE, NEWLINE, USAGE_MESSAGE, analysis_failure, analysis_input_error,
    print_line, write_json,
};

type Arguments<'a> = Peekable<Iter<'a, OsString>>;

fn flag(value: &OsStr) -> bool {
    value.to_string_lossy().starts_with('-')
}

fn option(arg: &OsStr) -> Option<(&str, Option<&str>)> {
    let option = arg.to_str()?;
    Some(
        option
            .split_once('=')
            .map_or((option, None), |(key, value)| (key, Some(value))),
    )
}

fn value(inline: Option<&str>, iter: &mut Arguments<'_>) -> Option<OsString> {
    inline
        .map(OsString::from)
        .filter(|item| !item.is_empty())
        .or_else(|| {
            if inline.is_some() {
                None
            } else {
                iter.next().filter(|s| !flag(s)).cloned()
            }
        })
}

fn usage(as_json: bool) -> u8 {
    analysis_failure(as_json, "1.0.0", "usage.invalid", USAGE_MESSAGE, 4)
}

struct VerifyArguments {
    report: OsString,
    analyses: Vec<OsString>,
    dataset: Option<OsString>,
    key_column: Option<String>,
    strict: bool,
    json: bool,
}

impl VerifyArguments {
    fn parse(args: &[OsString]) -> Option<Self> {
        let mut iter = args.iter().peekable();
        let mut out = Self {
            report: iter.next().filter(|arg| !flag(arg))?.clone(),
            analyses: Vec::new(),
            dataset: None,
            key_column: None,
            strict: false,
            json: false,
        };
        while let Some(arg) = iter.next() {
            let (name, inline) = option(arg)?;
            match name {
                "--analyses" => {
                    out.analyses.push(value(inline, &mut iter)?);
                    while iter.peek().is_some_and(|arg| !flag(arg)) {
                        out.analyses.push(iter.next()?.clone());
                    }
                }
                "--dataset" if out.dataset.is_none() => {
                    out.dataset = Some(value(inline, &mut iter)?)
                }
                "--key-column" if out.key_column.is_none() => {
                    out.key_column = Some(value(inline, &mut iter)?.into_string().ok()?)
                }
                "--strict" if inline.is_none() => out.strict = true,
                "--json" if inline.is_none() => out.json = true,
                _ => return None,
            }
        }
        (!out.analyses.is_empty()).then_some(out)
    }
}

pub fn verify(args: &[OsString]) -> u8 {
    if matches!(args, [one] if one == "--help" || one == "-h") {
        return u8::from(print_line("Usage: patent-analysis verify-report <report.md> --analyses <analysis.json> [...] [--dataset <data> --key-column <column>] [--strict] [--json]").is_err());
    }
    let Some(args) = VerifyArguments::parse(args) else {
        return usage(args.iter().any(|arg| arg == "--json"));
    };
    let Some(root) = std::env::var_os(ALLOWED_ROOT) else {
        return analysis_input_error(args.json, INPUT_MESSAGE);
    };
    let result = match verify_report::verify(
        &args.report,
        &root,
        verify_report::Options {
            analyses: &args.analyses,
            dataset: args.dataset.as_deref(),
            key_column: args.key_column.as_deref(),
            strict: args.strict,
        },
    ) {
        Ok(value) => value,
        Err(verify_report::VerifyError::Access) => {
            return analysis_input_error(args.json, "Report inputs could not be read");
        }
        Err(verify_report::VerifyError::Contract(message)) => {
            return analysis_failure(args.json, "1.0.0", "report.invalid", message, 2);
        }
    };
    let verified = result["verified"] == true;
    let written = if args.json {
        write_json(&result)
    } else if verified {
        print_line("レポートの検証に合格しました。")
    } else {
        let mut output = io::BufWriter::new(io::stdout().lock());
        result["findings"]
            .as_array()
            .into_iter()
            .flatten()
            .try_for_each(|finding| {
                writeln!(
                    output,
                    "{}行 {} {}",
                    finding["line"],
                    finding["code"].as_str().unwrap(),
                    finding["excerpt"].as_str().unwrap()
                )
            })
            .and_then(|()| output.flush())
    };
    if written.is_err() {
        1
    } else if verified {
        0
    } else {
        3
    }
}

#[derive(Default)]
struct DiffArguments {
    key: Option<String>,
    applicant: Option<String>,
    class: Option<String>,
    status: Option<String>,
    markdown: Option<bool>,
    top_n: Option<usize>,
    json: bool,
}

impl DiffArguments {
    fn parse(args: &[OsString]) -> Option<Self> {
        let mut iter = args.iter().peekable();
        let mut out = Self::default();
        while let Some(arg) = iter.next() {
            let (name, inline) = option(arg)?;
            let mut text = || value(inline, &mut iter)?.into_string().ok();
            match name {
                "--key" if out.key.is_none() => out.key = Some(text()?),
                "--applicant-col" if out.applicant.is_none() => out.applicant = Some(text()?),
                "--class-col" if out.class.is_none() => out.class = Some(text()?),
                "--status-col" if out.status.is_none() => out.status = Some(text()?),
                "--top-n" if out.top_n.is_none() => {
                    let n = text()?.parse().ok().filter(|n| (1..=1000).contains(n))?;
                    out.top_n = Some(n);
                }
                "--format" if out.markdown.is_none() => {
                    out.markdown = Some(match text()?.as_str() {
                        "json" => false,
                        "markdown" => true,
                        _ => return None,
                    });
                }
                "--json" if inline.is_none() => out.json = true,
                _ => return None,
            }
        }
        (out.key.is_some() && !(out.json && out.markdown == Some(true))).then_some(out)
    }
}

fn parse_diff(args: &[OsString]) -> Option<(&OsStr, &OsStr, DiffArguments)> {
    let [baseline, current, rest @ ..] = args else {
        return None;
    };
    let options = DiffArguments::parse(rest).filter(|_| !flag(baseline) && !flag(current))?;
    Some((baseline, current, options))
}

#[cfg(test)]
pub(super) fn documented_syntax(command: &str, args: &[OsString]) -> bool {
    match command {
        "verify-report" => VerifyArguments::parse(args).is_some(),
        "diff" => parse_diff(args).is_some(),
        _ => false,
    }
}

pub fn diff(args: &[OsString]) -> u8 {
    if matches!(args, [one] if one == "--help" || one == "-h") {
        return u8::from(print_line("Usage: patent-analysis diff <baseline> <current> --key <column> [--applicant-col <column>] [--class-col <column>] [--status-col <column>] [--top-n <N>] [--format json|markdown] [--json]").is_err());
    }
    let requested_json = args
        .iter()
        .any(|arg| arg == "--json" || arg == "--format=json")
        || args
            .windows(2)
            .any(|pair| pair[0] == "--format" && pair[1] == "json");
    let Some((baseline, current, args)) = parse_diff(args) else {
        return usage(requested_json);
    };
    let markdown = args.markdown == Some(true);
    let Some(root) = std::env::var_os(ALLOWED_ROOT) else {
        return analysis_input_error(!markdown, INPUT_MESSAGE);
    };
    let result = match diff::compare(
        baseline,
        current,
        &root,
        diff::Options {
            key: args.key.as_deref().unwrap(),
            applicant: args.applicant.as_deref(),
            class: args.class.as_deref(),
            status: args.status.as_deref(),
            top_n: args.top_n.unwrap_or(20),
        },
    ) {
        Ok(value) => value,
        Err(_) => return analysis_input_error(!markdown, "Snapshots could not be compared"),
    };
    u8::from(
        if markdown {
            io::stdout()
                .lock()
                .write_all(diff::markdown(&result).replace('\n', NEWLINE).as_bytes())
        } else {
            write_json(&result)
        }
        .is_err(),
    )
}
