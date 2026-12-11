use std::{collections::BTreeSet, ffi::OsString};

use crate::{doctor, is_help, parse, parse_render, report_commands, skills};

fn examples(document: &str) -> Vec<(usize, &str)> {
    let mut fenced = false;
    let mut commands = Vec::new();
    for (line, text) in document.lines().enumerate() {
        let text = text.trim();
        if text.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            if !text.starts_with('#')
                && let Some(start) = text.find("patent-analysis ")
            {
                commands.push((line + 1, &text[start + "patent-analysis ".len()..]));
            }
        } else {
            commands.extend(
                text.split('`')
                    .skip(1)
                    .step_by(2)
                    .filter_map(|snippet| snippet.strip_prefix("patent-analysis "))
                    .map(|snippet| (line + 1, snippet)),
            );
        }
    }
    commands
}

fn arguments(example: &str) -> Vec<OsString> {
    let mut args = Vec::new();
    let mut token = String::new();
    let mut quoted = None;
    let mut chars = example.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' | '"' => match quoted {
                None => quoted = Some(ch),
                Some(open) if open == ch => quoted = None,
                Some(_) => token.push(ch),
            },
            '<' => {
                let placeholder: String = chars.by_ref().take_while(|&item| item != '>').collect();
                assert!(example.contains(&format!("<{placeholder}>")));
                token.push_str(match placeholder.as_str() {
                    "input-root-dir" => "fixture/input",
                    "svg-output-dir" => "fixture/output",
                    "skill-dir" => "fixture/skill",
                    "name" => "analysis-spec-v2.schema.json",
                    _ => panic!("unknown command example placeholder: {placeholder}"),
                });
            }
            ch if quoted.is_none() && ch.is_whitespace() => {
                if !token.is_empty() {
                    args.push(std::mem::take(&mut token).into());
                }
            }
            _ => token.push(ch),
        }
    }
    assert!(quoted.is_none(), "unclosed quote: {example}");
    if !token.is_empty() {
        args.push(token.into());
    }
    args
}

#[test]
fn documented_examples_pass_the_live_command_parsers() {
    let mut subcommands = BTreeSet::new();
    for (name, document) in [
        ("README.md", include_str!("../../../README.md")),
        ("SKILL.md", skills::SKILL),
        ("commands.md", skills::COMMANDS),
    ] {
        let commands = examples(document);
        assert!(!commands.is_empty(), "{name} has no examples");
        for (line, example) in commands {
            let args = arguments(example);
            let (command, tail) = args.split_first().unwrap();
            let command = command.to_str().unwrap();
            subcommands.insert(command.to_owned());
            let valid = match command {
                "doctor" => doctor::Arguments::parse(tail).is_some(),
                "mcp" => {
                    patent_analysis_mcp::StartupArguments::parse(tail.iter().cloned()).is_some()
                }
                "skills" => skills::Action::parse(tail).is_some(),
                "verify-report" | "diff" => report_commands::documented_syntax(command, tail),
                "render" => parse_render(tail).is_some(),
                _ => is_help(&args) || parse(&args).is_some(),
            };
            assert!(valid, "{name}:{line}: patent-analysis {example}");
        }
    }
    for command in [
        "analyze",
        "capabilities",
        "contract",
        "diff",
        "doctor",
        "inspect",
        "mcp",
        "merge",
        "render",
        "schema",
        "skills",
        "validate-plan",
        "validate-spec",
        "verify-report",
    ] {
        assert!(
            subcommands.contains(command),
            "missing example for {command}"
        );
    }
}

#[test]
fn documented_analysis_catalog_matches_the_installed_registry() {
    use patent_analysis_core::contracts::describe_capabilities;
    let ids: BTreeSet<_> = describe_capabilities()["analyses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["analysis_id"].as_str().unwrap().to_owned())
        .collect();
    let listed: BTreeSet<_> = skills::COMMANDS
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|word| word.contains(".v") && !word.contains([' ', '\n', '/']))
        .map(str::to_owned)
        .collect();
    assert_eq!(listed, ids);
}
