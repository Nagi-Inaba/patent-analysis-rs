use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use patent_analysis_core::access::VerifiedDirectory;

use super::contracts::ToolError;

pub struct Roots {
    inputs: HashMap<String, VerifiedDirectory>,
    outputs: HashMap<String, VerifiedDirectory>,
    pub node: Option<OsString>,
}

pub struct Input<'a> {
    pub root: &'a Path,
    pub relative: PathBuf,
    _file: File,
}

fn valid_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 64
        && bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn relative(value: &str) -> Result<Vec<&str>, ToolError> {
    let segments: Vec<_> = value.split(['/', '\\']).collect();
    if value.len() > 4096
        || segments.len() > 128
        || segments.iter().any(|segment| {
            segment.is_empty()
                || matches!(*segment, "." | "..")
                || segment.chars().count() > 255
                || segment.ends_with(['.', ' '])
                || segment.contains(':')
                || segment.bytes().any(|byte| byte < 32 || byte == 127)
        })
    {
        return Err(ToolError::Input);
    }
    Ok(segments)
}

pub struct StartupArguments {
    inputs: Vec<(String, OsString)>,
    outputs: Vec<(String, OsString)>,
    node: Option<OsString>,
}

impl StartupArguments {
    pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Option<Self> {
        let mut options = Self {
            inputs: Vec::new(),
            outputs: Vec::new(),
            node: None,
        };
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let argument = argument.to_str()?;
            let (option, inline) = argument
                .split_once('=')
                .map_or((argument, None), |(key, value)| (key, Some(value)));
            let value = match inline {
                Some(value) => OsString::from(value),
                None => arguments
                    .next()
                    .filter(|arg| !arg.to_string_lossy().starts_with('-'))?,
            };
            if option == "--node" {
                options.node = Some(value);
                continue;
            }
            let (id, path) = value.to_str()?.split_once('=')?;
            if !valid_id(id)
                || options
                    .inputs
                    .iter()
                    .chain(&options.outputs)
                    .any(|(known, _)| known == id)
            {
                return None;
            }
            let destinations = match option {
                "--input-root" => &mut options.inputs,
                "--output-root" => &mut options.outputs,
                _ => return None,
            };
            destinations.push((id.to_owned(), path.into()));
        }
        (!options.inputs.is_empty() && !options.outputs.is_empty()).then_some(options)
    }

    pub(super) fn open(self) -> Result<Roots, ToolError> {
        let mut roots = Roots {
            inputs: HashMap::new(),
            outputs: HashMap::new(),
            node: self.node,
        };
        for (input, entries) in [(true, self.inputs), (false, self.outputs)] {
            for (id, path) in entries {
                let directory = VerifiedDirectory::open(&path).map_err(|_| ToolError::Input)?;
                if roots
                    .inputs
                    .values()
                    .chain(roots.outputs.values())
                    .any(|existing| existing.overlaps(&directory))
                {
                    return Err(ToolError::Input);
                }
                let destinations = if input {
                    &mut roots.inputs
                } else {
                    &mut roots.outputs
                };
                destinations.insert(id, directory);
            }
        }
        Ok(roots)
    }
}

impl Roots {
    pub fn input(&self, root: &str, value: &str) -> Result<Input<'_>, ToolError> {
        let directory = self.inputs.get(root).ok_or(ToolError::Input)?;
        let relative: PathBuf = relative(value)?.into_iter().collect();
        let (relative, file) = directory
            .open_file(&relative)
            .map_err(|_| ToolError::Input)?;
        Ok(Input {
            root: directory.path(),
            relative,
            _file: file,
        })
    }

    pub fn output(&self, root: &str, value: &str) -> Result<VerifiedDirectory, ToolError> {
        let root = self.outputs.get(root).ok_or(ToolError::Input)?;
        let segments = relative(value)?;
        let mut current = None;
        for segment in segments {
            let parent = current.as_ref().unwrap_or(root);
            parent.verify().map_err(|_| ToolError::Input)?;
            let candidate = parent.path().join(segment);
            match fs::symlink_metadata(&candidate) {
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    fs::create_dir(&candidate).map_err(|_| ToolError::Input)?;
                }
                Err(_) => return Err(ToolError::Input),
            }
            current =
                Some(VerifiedDirectory::open(candidate.as_os_str()).map_err(|_| ToolError::Input)?);
        }
        current.ok_or(ToolError::Input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_reject_windows_and_posix_escapes() {
        for invalid in [
            "",
            ".",
            "..",
            "../x",
            "child//file",
            "child/../file",
            r"C:\x",
            r"C:x",
            r"\x",
            r"\\server\share\x",
            "name:stream",
            "child.\\x",
            "child \\x",
            "a/\x7f",
            "a/\0",
            "a/\n",
        ] {
            assert_eq!(relative(invalid), Err(ToolError::Input));
        }
        assert_eq!(relative("月/分類.csv"), Ok(vec!["月", "分類.csv"]));
        assert!(valid_id("Input-42_1"));
        assert!(!valid_id("_input"));
    }
}
