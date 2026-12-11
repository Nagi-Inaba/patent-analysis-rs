use std::ffi::OsString;
use std::io::{self, Write};

use patent_analysis_core::{access, contracts, render};
use serde_json::json;

use crate::{ALLOWED_ROOT, NEWLINE, print_line, usage_error};

#[derive(Default)]
pub(super) struct Arguments {
    root: Option<OsString>,
    node: Option<OsString>,
    json: bool,
}

impl Arguments {
    pub(super) fn parse(args: &[OsString]) -> Option<Self> {
        let mut parsed = Self::default();
        let mut args = args.iter();
        while let Some(argument) = args.next() {
            let (name, inline) = crate::split_option(argument)?;
            match name {
                "--root" if parsed.root.is_none() => {
                    parsed.root = Some(crate::option_value(inline, &mut args)?)
                }
                "--node" if parsed.node.is_none() => {
                    parsed.node = Some(crate::option_value(inline, &mut args)?)
                }
                "--json" if inline.is_none() => parsed.json = true,
                _ => return None,
            }
        }
        Some(parsed)
    }
}

pub(super) fn run(args: &[OsString]) -> u8 {
    if crate::is_help(args) {
        return u8::from(
            print_line(
                "Usage: patent-analysis doctor [--root <directory>] [--node <path>] [--json]",
            )
            .is_err(),
        );
    }
    let Some(args) = Arguments::parse(args) else {
        return usage_error(args.iter().any(|arg| arg == "--json"));
    };
    let root = args.root.or_else(|| std::env::var_os(ALLOWED_ROOT));
    let root = root
        .as_deref()
        .map(|path| access::validate_allowed_root(path).is_ok());
    let runtime = render::diagnose_for_doctor(args.node.as_deref(), root != Some(false));
    let capabilities = contracts::describe_capabilities();
    let analyses = capabilities["analyses"].as_array().map_or(0, Vec::len);
    let marks = render::marks().count();
    let exit = if root == Some(false) {
        4
    } else if runtime["available"] == true {
        0
    } else {
        5
    };
    let root_status = match root {
        Some(true) => "ok",
        Some(false) => "root.invalid",
        None => "not_requested",
    };
    let written = if args.json {
        crate::write_json(&json!({
            "ok": exit == 0,
            "binary_version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "architecture": std::env::consts::ARCH,
            "analysis_count": analyses,
            "mark_count": marks,
            "root": {"status": root_status},
            "runtime": runtime,
        }))
    } else {
        let mut output = io::BufWriter::new(io::stdout().lock());
        write!(
            output,
            "patent-analysis {} ({} {}){NEWLINE}Analyses: {analyses}; SVG marks: {marks}{NEWLINE}Root: {root_status}{NEWLINE}Node.js: {} (required {}){NEWLINE}",
            env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH,
            runtime["detected_node_version"].as_str().unwrap_or("unavailable"),
            runtime["required_node_version"].as_str().unwrap_or_default(),
        )
        .and_then(|()| {
            runtime["checks"].as_array().into_iter().flatten().try_for_each(|check| {
                write!(output, "{}: {}{NEWLINE}",
                    check["component"].as_str().unwrap_or_default(),
                    check["code"].as_str().unwrap_or_default())
            })
        })
        .and_then(|()| output.flush())
    };
    if written.is_err() { 1 } else { exit }
}
