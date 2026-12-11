use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;

use patent_analysis_core::{provenance, skill_files};
use serde_json::json;

use crate::{
    ALLOWED_ROOT, NEWLINE, is_help, option_value, print_line, split_option, usage_error, write_json,
};

pub(super) const SKILL: &str = include_str!("../resources/skill/SKILL.md");
pub(super) const COMMANDS: &str = include_str!("../resources/skill/references/commands.md");
const FILES: [(&str, &str); 2] = [("SKILL.md", SKILL), ("references/commands.md", COMMANDS)];

enum Target {
    Directory,
    Home(&'static str),
}

pub(super) enum Action {
    List { json: bool },
    Install(Install),
}

pub(super) struct Install {
    target: Target,
    destination: Option<OsString>,
    overwrite: bool,
    json: bool,
}

impl Action {
    pub(super) fn parse(args: &[OsString]) -> Option<Self> {
        let (action, args) = args.split_first()?;
        if action == "list" {
            return match args {
                [] => Some(Self::List { json: false }),
                [flag] if flag == "--json" => Some(Self::List { json: true }),
                _ => None,
            };
        }
        if action != "install" {
            return None;
        }
        let (mut target, mut destination, mut overwrite, mut json) = (None, None, false, false);
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let (name, inline) = split_option(arg)?;
            match name {
                "--target" if target.is_none() => {
                    target = Some(match option_value(inline, &mut args)?.to_str()? {
                        "dir" => Target::Directory,
                        "codex" => Target::Home(".codex"),
                        "claude" => Target::Home(".claude"),
                        "gemini" => Target::Home(".gemini"),
                        _ => return None,
                    });
                }
                "--dest" if destination.is_none() => {
                    destination = Some(option_value(inline, &mut args)?)
                }
                "--overwrite" if inline.is_none() => overwrite = true,
                "--json" if inline.is_none() => json = true,
                _ => return None,
            }
        }
        let target = target?;
        if matches!(target, Target::Directory) && destination.is_none() {
            return None;
        }
        Some(Self::Install(Install {
            target,
            destination,
            overwrite,
            json,
        }))
    }
}

impl Install {
    fn apply(&self) -> Result<(), skill_files::InstallError> {
        use skill_files::InstallError::Access;
        let (root, destination) = match (&self.target, &self.destination) {
            (Target::Directory, Some(dest)) => (
                Some(std::env::var_os(ALLOWED_ROOT).ok_or(Access)?),
                dest.clone(),
            ),
            (Target::Home(_), Some(dest)) => (None, dest.clone()),
            (Target::Home(client), None) => (
                Some(std::env::home_dir().ok_or(Access)?.into_os_string()),
                PathBuf::from(client)
                    .join("skills")
                    .join("patent-analysis-cli")
                    .into_os_string(),
            ),
            (Target::Directory, None) => return Err(Access),
        };
        skill_files::install(
            root.as_deref(),
            &destination,
            SKILL.as_bytes(),
            COMMANDS.as_bytes(),
            self.overwrite,
        )
    }
}

fn success(as_json: bool) -> u8 {
    let files = FILES.map(|(name, text)| (name, text.len(), provenance::hash(text.as_bytes())));
    let written = if as_json {
        write_json(&json!({ "files": files.map(|(path, bytes, sha256)| json!({
            "path": path, "bytes": bytes, "sha256": sha256
        })) }))
    } else {
        let mut output = io::BufWriter::new(io::stdout().lock());
        files
            .iter()
            .try_for_each(|(path, bytes, sha256)| {
                write!(output, "{path}  {bytes} B  {sha256}{NEWLINE}")
            })
            .and_then(|()| output.flush())
    };
    u8::from(written.is_err())
}

pub(super) fn run(args: &[OsString]) -> u8 {
    if is_help(args)
        || matches!(args, [verb, help] if (verb == "list" || verb == "install") && is_help(std::slice::from_ref(help)))
    {
        return u8::from(print_line(concat!(
            "Usage: patent-analysis skills list [--json]\r\n",
            "       patent-analysis skills install --target <codex|claude|gemini|dir> [--dest <directory>] [--overwrite] [--json]"
        )).is_err());
    }
    match Action::parse(args) {
        Some(Action::List { json }) => success(json),
        Some(Action::Install(install)) => match install.apply() {
            Ok(()) => success(install.json),
            Err(skill_files::InstallError::Access) => crate::analysis_failure(
                install.json,
                "1.0.0",
                "usage.invalid",
                "Skill installation directory is invalid",
                4,
            ),
            Err(skill_files::InstallError::Conflict) => crate::analysis_failure(
                install.json,
                "1.0.0",
                "output.conflict",
                "A skill file already exists",
                6,
            ),
        },
        None => usage_error(args.iter().any(|arg| arg == "--json")),
    }
}
