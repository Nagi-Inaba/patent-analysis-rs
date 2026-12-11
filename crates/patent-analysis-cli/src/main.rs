use patent_analysis_core::{
    InspectError, access,
    analyses::{self, RunError, TableFormat},
    canonical_v2, contracts, dataset, merge, render,
};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};

use serde_json::{Value, json};

const ALLOWED_ROOT: &str = "PATENT_ANALYSIS_ALLOWED_ROOT";
const PROFILE: &str = "column-alias.v2";
const INPUT_MESSAGE: &str = "Dataset input could not be read or parsed";
const SPEC_INPUT: &str = "AnalysisSpec input could not be read or parsed";
const PLAN_INPUT: &str = "OperationPlan input could not be read or parsed";
const USAGE_MESSAGE: &str = "Invalid patent-analysis command-line arguments";
const NEWLINE: &str = "\r\n";

enum Command {
    Inspect(bool),
    Merge {
        sources: Vec<OsString>,
        output: OsString,
        key: Option<String>,
        policy: merge::DedupePolicy,
        overwrite: bool,
    },
    Validate(Option<OsString>),
    Analyze {
        spec: OsString,
        format: Option<TableFormat>,
        context: bool,
        as_of_date: Option<String>,
    },
    Contract,
    Capabilities,
    CheckRuntime(Option<OsString>),
    Schema,
    Plan,
}

struct Arguments {
    command: Command,
    source: Option<OsString>,
    json: bool,
}

fn parse(arguments: &[OsString]) -> Option<Arguments> {
    let subcommand = arguments.first()?.to_str()?;
    let mut iter = arguments.iter().skip(1);
    let mut source = None;
    let mut sources = Vec::new();
    let mut output = None;
    let mut key: Option<String> = None;
    let mut policy = None;
    let mut overwrite = false;
    let mut spec = None;
    let mut dataset = None;
    let mut profile = false;
    let mut format = None;
    let mut context = false;
    let mut as_of_date: Option<String> = None;
    let mut json = false;
    let mut positional = false;
    let mut check_runtime = false;
    let mut node = None;
    while let Some(argument) = iter.next() {
        if !positional && argument == "--" {
            positional = true;
            continue;
        }
        if positional || argument == "-" || !argument.to_string_lossy().starts_with('-') {
            if subcommand == "merge" {
                sources.push(argument.clone());
            } else if source.replace(argument.clone()).is_some() {
                return None;
            }
            continue;
        }
        let option = argument.to_str()?;
        let (name, inline) = option
            .split_once('=')
            .map_or((option, None), |(name, value)| (name, Some(value)));
        let mut value = || {
            if let Some(value) = inline {
                return Some(value.into());
            }
            let next = iter.next()?;
            (next == "-" || !next.to_string_lossy().starts_with('-')).then(|| next.clone())
        };
        match (subcommand, name) {
            (_, "--json") if inline.is_none() => json = true,
            ("inspect", "--profile") if value()? == PROFILE => profile = true,
            ("merge", "--output") if output.is_none() => output = Some(value()?),
            ("merge", "--dedupe-key") if key.is_none() => key = Some(value()?.into_string().ok()?),
            ("merge", "--dedupe-policy") if policy.is_none() => {
                policy = Some(match value()?.to_str()? {
                    "first" => merge::DedupePolicy::First,
                    "last" => merge::DedupePolicy::Last,
                    _ => return None,
                });
            }
            ("merge", "--overwrite") if inline.is_none() => overwrite = true,
            ("analyze", "--spec") => spec = Some(value()?),
            ("analyze", "--as-of-date") if as_of_date.is_none() => {
                as_of_date = Some(value()?.into_string().ok()?);
            }
            ("analyze", "--include-context") if inline.is_none() => context = true,
            ("analyze", "--format") => {
                format = Some(match value()?.to_str()? {
                    "csv" => TableFormat::Csv,
                    "text" => TableFormat::Text,
                    _ => return None,
                });
            }
            ("validate-spec", "--dataset") => dataset = Some(value()?),
            ("capabilities", "--check-runtime") if inline.is_none() => check_runtime = true,
            ("capabilities", "--node") => node = Some(value()?),
            _ => return None,
        }
    }
    let command = match subcommand {
        "inspect" => Command::Inspect(profile),
        "merge" if sources.len() >= 2 && (policy.is_none() || key.is_some()) => Command::Merge {
            sources,
            output: output?,
            key,
            policy: policy.unwrap_or(merge::DedupePolicy::First),
            overwrite,
        },
        "validate-spec" => Command::Validate(dataset),
        "analyze" if !(json && format.is_some() || context && format.is_none()) => {
            Command::Analyze {
                spec: spec?,
                format,
                context,
                as_of_date,
            }
        }
        "contract" => Command::Contract,
        "capabilities" if check_runtime => Command::CheckRuntime(node),
        "capabilities" if node.is_none() => Command::Capabilities,
        "schema" => Command::Schema,
        "validate-plan" => Command::Plan,
        _ => return None,
    };
    if source.is_none()
        != matches!(
            command,
            Command::Contract
                | Command::Capabilities
                | Command::CheckRuntime(_)
                | Command::Merge { .. }
        )
    {
        return None;
    }
    Some(Arguments {
        command,
        source,
        json,
    })
}

// Match the reference's sort_keys=True, ensure_ascii=True and default separators,
// writing directly to a buffered stream even when the raw header is large.
fn json_string(value: &str, output: &mut impl Write) -> io::Result<()> {
    output.write_all(b"\"")?;
    let mut plain_start = 0;
    for (offset, character) in value.char_indices() {
        if matches!(character, ' '..='~') && character != '"' && character != '\\' {
            continue;
        }
        output.write_all(&value.as_bytes()[plain_start..offset])?;
        match character {
            '"' => output.write_all(br#"\""#)?,
            '\\' => output.write_all(br"\\")?,
            '\x08' => output.write_all(br"\b")?,
            '\x0c' => output.write_all(br"\f")?,
            '\n' => output.write_all(br"\n")?,
            '\r' => output.write_all(br"\r")?,
            '\t' => output.write_all(br"\t")?,
            _ => {
                for unit in character.encode_utf16(&mut [0; 2]) {
                    write!(output, "\\u{unit:04x}")?;
                }
            }
        }
        plain_start = offset + character.len_utf8();
    }
    output.write_all(&value.as_bytes()[plain_start..])?;
    output.write_all(b"\"")
}

fn write_value(value: &Value, output: &mut impl Write) -> io::Result<()> {
    match value {
        Value::String(value) => json_string(value, output),
        Value::Array(items) => {
            output.write_all(b"[")?;
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    output.write_all(b", ")?;
                }
                write_value(item, output)?;
            }
            output.write_all(b"]")
        }
        Value::Object(items) => {
            output.write_all(b"{")?;
            let mut sorted: Vec<_> = items.iter().collect();
            sorted.sort_unstable_by_key(|(key, _)| *key);
            for (index, (key, value)) in sorted.into_iter().enumerate() {
                if index > 0 {
                    output.write_all(b", ")?;
                }
                json_string(key, output)?;
                output.write_all(b": ")?;
                write_value(value, output)?;
            }
            output.write_all(b"}")
        }
        Value::Number(number) => output.write_all(canonical_v2::python_number(number).as_bytes()),
        _ => write!(output, "{value}"),
    }
}

fn write_json(value: &Value) -> io::Result<()> {
    let mut output = io::BufWriter::new(io::stdout().lock());
    write_value(value, &mut output)?;
    output.write_all(NEWLINE.as_bytes())?;
    output.flush()
}

fn print_line(line: &str) -> io::Result<()> {
    write!(io::stdout().lock(), "{line}{NEWLINE}")
}

fn failure(
    as_json: bool,
    version_key: &str,
    version: &str,
    code: &str,
    message: &str,
    details: Value,
) {
    let _ = if as_json {
        write_json(&json!({
            (version_key): version, "ok": false,
            "error": {"code": code, "message": message, "retryable": false, "details": details},
        }))
    } else {
        write!(io::stderr().lock(), "{message}{NEWLINE}")
    };
}

fn analysis_failure(as_json: bool, version: &str, code: &str, message: &str, exit: u8) -> u8 {
    failure(
        as_json,
        "analysis_contract_version",
        version,
        code,
        message,
        json!({}),
    );
    exit
}

fn spec_error(as_json: bool, message: &str) -> u8 {
    if message == "analysis spec is not legacy JSON" {
        analysis_input_error(as_json, SPEC_INPUT)
    } else {
        analysis_failure(as_json, "1.0.0", "analysis.invalid", message, 2)
    }
}

fn analysis_input_error(as_json: bool, message: &str) -> u8 {
    analysis_failure(as_json, "1.0.0", "input.invalid", message, 3)
}

fn run_error(as_json: bool, error: RunError) -> u8 {
    match error {
        RunError::Input(_) | RunError::Internal => analysis_input_error(as_json, INPUT_MESSAGE),
        RunError::Contract(error) => spec_error(as_json, error.0),
    }
}

fn inspect(
    source: &OsStr,
    root: &OsStr,
    json: bool,
    v2: bool,
) -> Result<io::Result<()>, InspectError> {
    let (manifest, resolution) = if v2 {
        dataset::inspect_v2(source, root, json)?
    } else {
        (dataset::read_v1(source, root)?.manifest(false), None)
    };
    Ok(if json {
        let mut payload = json!({"analysis_contract_version": if v2 { "2.0.0" } else { "1.0.0" },
            "ok": true, "dataset": manifest});
        if let Some(resolution) = resolution {
            payload["resolution"] = resolution;
        }
        write_json(&payload)
    } else {
        print_line(&format!(
            "Dataset: {} rows, {} columns",
            manifest["row_count"], manifest["column_count"]
        ))
    })
}

fn read_spec(source: &OsStr, root: Option<&OsStr>) -> Result<Vec<u8>, InspectError> {
    if source == "-" {
        access::read_bounded_stdin(contracts::MAX_SPEC_BYTES)
    } else {
        access::read_verified_bytes(
            source,
            root.ok_or(InspectError::Access)?,
            contracts::MAX_SPEC_BYTES,
        )
    }
}

fn print_entries(output: &Value, json: bool, key: &str, first: Option<&str>) -> io::Result<()> {
    if json {
        return write_json(output);
    }
    if let Some(first) = first {
        print_line(first)?;
    }
    for entry in output[key].as_array().unwrap() {
        print_line(
            entry
                .as_str()
                .unwrap_or_else(|| entry["analysis_id"].as_str().unwrap()),
        )?;
    }
    Ok(())
}

#[derive(Default)]
struct RenderArguments {
    analysis: Option<OsString>,
    overlay: Option<OsString>,
    output: Option<OsString>,
    node: Option<OsString>,
    mark: Option<OsString>,
    palette: Option<OsString>,
    value_labels: Option<OsString>,
    json: bool,
}

fn render_error(error: render::RenderError) -> u8 {
    let _ = write_json(&error.payload());
    error.exit()
}

fn run_render(arguments: &[OsString]) -> u8 {
    use render::RenderError;
    if arguments.iter().any(|arg| arg == "--json")
        && arguments.iter().any(|arg| arg == "--help" || arg == "-h")
    {
        return render_error(RenderError::Usage);
    }
    if arguments.iter().any(|arg| arg == "--help" || arg == "-h") {
        let marks = render::marks().collect::<Vec<_>>().join(",");
        let help = r#"usage: patent-analysis render [-h] --analysis ANALYSIS_SOURCE
                              [--overlay OVERLAY_SOURCE]
                              --output OUTPUT_DIRECTORY
                              [--node NODE_EXECUTABLE]
                              [--mark {marks}]
                              [--value-labels {hidden,shown}]
                              [--palette {standard,colorblind,monochrome,high-contrast}]
                              --json

options:
  -h, --help            show this help message and exit
  --analysis ANALYSIS_SOURCE
  --overlay OVERLAY_SOURCE
  --output OUTPUT_DIRECTORY
  --node NODE_EXECUTABLE
  --mark {marks}
  --value-labels {hidden,shown}
                        Count labels on the matrix bubble mark (default:
                        hidden)
  --palette {standard,colorblind,monochrome,high-contrast}
                        Colour palette for every mark (default: standard)
  --json"#;
        let mut output = io::BufWriter::new(io::stdout().lock());
        return u8::from(
            write!(
                output,
                "{}{NEWLINE}",
                help.replace("{marks}", &format!("{{{marks}}}"))
                    .replace('\n', NEWLINE)
            )
            .and_then(|_| output.flush())
            .is_err(),
        );
    }
    let mut args = RenderArguments::default();
    let mut iter = arguments.iter();
    while let Some(argument) = iter.next() {
        let Some(argument) = argument.to_str() else {
            return render_error(RenderError::Usage);
        };
        let (name, inline) = argument
            .split_once('=')
            .map_or((argument, None), |(name, value)| (name, Some(value)));
        if name == "--json" && inline.is_none() {
            args.json = true;
            continue;
        }
        let Some(value) = inline.map(OsString::from).or_else(|| {
            let next = iter.next()?;
            (next == "-" || !next.to_string_lossy().starts_with('-')).then(|| next.clone())
        }) else {
            return render_error(RenderError::Usage);
        };
        match name {
            "--analysis" => args.analysis = Some(value),
            "--overlay" => args.overlay = Some(value),
            "--output" => args.output = Some(value),
            "--node" => args.node = Some(value),
            "--mark" if value.to_str().is_some_and(render::is_mark) => args.mark = Some(value),
            "--palette"
                if matches!(
                    value.to_str(),
                    Some("standard" | "colorblind" | "monochrome" | "high-contrast")
                ) =>
            {
                args.palette = Some(value);
            }
            "--value-labels" if matches!(value.to_str(), Some("shown" | "hidden")) => {
                args.value_labels = Some(value)
            }
            _ => return render_error(RenderError::Usage),
        }
    }
    let (Some(source), Some(output)) = (args.analysis.as_deref(), args.output.as_deref()) else {
        return render_error(RenderError::Usage);
    };
    let overlay = args.overlay.as_deref();
    if !args.json || (source == "-" && overlay.is_some_and(|path| path == "-")) {
        return render_error(RenderError::Usage);
    }
    let root = std::env::var_os(ALLOWED_ROOT);
    let read = |source: &OsStr, limit: u64| {
        if source == "-" {
            access::read_bounded_stdin(limit)
        } else {
            access::read_verified_bytes(source, root.as_deref().ok_or(InspectError::Access)?, limit)
        }
    };
    let Ok(raw) = read(source, render::MAX_ANALYSIS_BYTES) else {
        return render_error(RenderError::Input);
    };
    let Ok(overlay) = overlay
        .map(|source| read(source, render::MAX_OVERLAY_BYTES))
        .transpose()
    else {
        return render_error(RenderError::Input);
    };
    match render::render(
        &raw,
        overlay.as_deref(),
        render::Options {
            output,
            node: args.node.as_deref(),
            mark: args.mark.as_deref().and_then(OsStr::to_str),
            palette: args.palette.as_deref().and_then(OsStr::to_str),
            value_labels: args.value_labels.as_deref().and_then(OsStr::to_str),
        },
    ) {
        Ok(receipt) => u8::from(write_json(&receipt).is_err()),
        Err(error) => render_error(error),
    }
}

fn run(arguments: &[OsString]) -> u8 {
    if arguments.first().is_some_and(|arg| arg == "merge")
        && arguments
            .get(1)
            .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        return u8::from(print_line("Usage: patent-analysis merge <input> <input> [...] --output <out.csv> [--dedupe-key <column> [--dedupe-policy first|last]] [--overwrite] [--json]").is_err());
    }
    if arguments.first().is_some_and(|arg| arg == "render") {
        return run_render(&arguments[1..]);
    }
    let requested_json = arguments.iter().any(|argument| argument == "--json");
    if !requested_json
        && arguments.iter().any(|arg| arg == "--help" || arg == "-h")
        && arguments
            .first()
            .and_then(|arg| arg.to_str())
            .is_some_and(|arg| {
                matches!(
                    arg,
                    "-h" | "--help"
                        | "inspect"
                        | "analyze"
                        | "validate-spec"
                        | "validate-plan"
                        | "contract"
                        | "capabilities"
                        | "schema"
                )
            })
    {
        return u8::from(print_line("Usage: patent-analysis <contract | capabilities | validate-plan | validate-spec | schema | inspect | analyze> [options]").is_err());
    }
    let Some(args) = parse(arguments) else {
        let _ = if requested_json {
            write_json(&json!({"contract_version": "1.0.0", "ok": false, "error": {
                "code": "usage.invalid", "message": USAGE_MESSAGE, "retryable": false, "details": {}
            }}))
        } else {
            write!(io::stderr().lock(), "{USAGE_MESSAGE}{NEWLINE}")
        };
        return 4;
    };
    let root = std::env::var_os(ALLOWED_ROOT);
    let root = root.as_deref();
    let source = args.source.as_deref().unwrap_or_else(|| OsStr::new(""));
    let result = match args.command {
        Command::Contract => print_entries(
            &contracts::describe_contract(),
            args.json,
            "operations",
            Some("OperationPlan contract 1.0.0"),
        ),
        Command::Capabilities => print_entries(
            &contracts::describe_capabilities(),
            args.json,
            "analyses",
            None,
        ),
        Command::CheckRuntime(node) => {
            let mut capabilities = contracts::describe_capabilities();
            let diagnosed = render::diagnose(node.as_deref());
            let available = diagnosed["available"] == true;
            capabilities["runtime"] = diagnosed;
            return if write_json(&capabilities).is_err() {
                1
            } else if available {
                0
            } else {
                5
            };
        }
        Command::Schema => {
            let name = source.to_string_lossy();
            let Some(schema) = contracts::public_schema(&name) else {
                return spec_error(args.json, "Public schema is unavailable");
            };
            write_json(&json!({"schema_name": name, "schema": schema}))
        }
        Command::Plan => {
            let Ok(raw) = read_spec(source, root) else {
                failure(
                    args.json,
                    "contract_version",
                    "1.0.0",
                    "input.invalid",
                    PLAN_INPUT,
                    json!({}),
                );
                return 3;
            };
            if let Err(error) = contracts::validate_plan(&raw) {
                failure(
                    args.json,
                    "contract_version",
                    "1.0.0",
                    error.code,
                    &error.message,
                    error.details,
                );
                return if error.code == "input.invalid" { 3 } else { 2 };
            }
            if args.json {
                write_json(&json!({"contract_version": "1.0.0", "ok": true}))
            } else {
                print_line("OperationPlan is valid")
            }
        }
        Command::Inspect(profile) => {
            let v2 = profile || dataset::is_json(source);
            match root
                .ok_or(InspectError::Access)
                .and_then(|root| inspect(source, root, args.json, v2))
            {
                Ok(write) => write,
                Err(_) => {
                    return analysis_failure(
                        args.json,
                        if v2 { "2.0.0" } else { "1.0.0" },
                        "input.invalid",
                        INPUT_MESSAGE,
                        3,
                    );
                }
            }
        }
        Command::Merge {
            sources,
            output,
            key,
            policy,
            overwrite,
        } => {
            let Some(root) = root else {
                return analysis_input_error(args.json, INPUT_MESSAGE);
            };
            match merge::merge(&sources, root, &output, key.as_deref(), policy, overwrite) {
                Ok(receipt) if args.json => write_json(&receipt),
                Ok(receipt) => print_line(&format!(
                    "Merge complete: {} rows",
                    receipt["output"]["row_count"]
                )),
                Err(merge::MergeError::Input(_)) => {
                    return analysis_input_error(args.json, INPUT_MESSAGE);
                }
                Err(merge::MergeError::OutputPath) => {
                    return analysis_input_error(args.json, "Merge output path is not permitted");
                }
                Err(merge::MergeError::Conflict) => {
                    return analysis_failure(
                        args.json,
                        "1.0.0",
                        "output.conflict",
                        "Merge output could not be published",
                        6,
                    );
                }
            }
        }
        Command::Validate(dataset) => {
            let Ok(raw) = read_spec(source, root) else {
                return analysis_input_error(args.json, SPEC_INPUT);
            };
            let spec = match contracts::validate_spec(&raw) {
                Ok(value) => value,
                Err(err) => return spec_error(args.json, err.0),
            };
            if let Some(dataset) = dataset {
                let Some(root) = root else {
                    return analysis_input_error(args.json, INPUT_MESSAGE);
                };
                let report = match analyses::preflight(&dataset, root, &spec) {
                    Ok(report) => report,
                    Err(error) => return run_error(args.json, error),
                };
                let _ = write_json(&report);
                return if report["checks_passed"] == true {
                    0
                } else {
                    3
                };
            }
            if args.json {
                write_json(
                    &json!({"analysis_id": spec.analysis_id(), "spec_variant": spec.variant(), "valid": true}),
                )
            } else {
                print_line(&format!("AnalysisSpec is valid: {}", spec.analysis_id()))
            }
        }
        Command::Analyze {
            spec,
            format,
            context,
            as_of_date,
        } => {
            let Some(root) = root.filter(|root| access::validate_allowed_root(root).is_ok()) else {
                return analysis_input_error(args.json, SPEC_INPUT);
            };
            let Ok(raw) = read_spec(&spec, Some(root)) else {
                return analysis_input_error(args.json, SPEC_INPUT);
            };
            let spec = match contracts::validate_spec(&raw) {
                Ok(value) => value,
                Err(err) => return spec_error(args.json, err.0),
            };
            let output =
                match analyses::analyze_with_as_of(source, root, &spec, as_of_date.as_deref()) {
                    Ok(payload) => payload,
                    Err(error) => return run_error(args.json, error),
                };
            if let Some(format) = format {
                match analyses::format_table(output, &raw, format, context) {
                    Ok(table) => io::stdout().lock().write_all(table.as_bytes()),
                    Err(error) => return spec_error(args.json, error.0),
                }
            } else if args.json {
                write_json(&output)
            } else if let Some(rows) = output["result"]["rows"].as_array() {
                print_line(&format!("Analysis complete: {} result rows", rows.len()))
            } else {
                print_line(&format!(
                    "Analysis complete: {} ({})",
                    spec.analysis_id(),
                    output["result_variant"].as_str().unwrap()
                ))
            }
        }
    };
    u8::from(result.is_err())
}

fn main() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    std::process::ExitCode::from(run(&arguments))
}
