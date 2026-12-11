use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::{
    InspectError,
    access::{VerifiedDirectory, VerifiedReader},
    atomic_output::{Temporary, valid_filename},
    canonical_v2,
};

const MAX_MANIFEST: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Access,
    Conflict,
    Contract,
}

pub struct Manifest {
    root: VerifiedDirectory,
    parent: VerifiedDirectory,
    target: PathBuf,
}

pub struct Fingerprint {
    path: String,
    digest: String,
    _input: VerifiedReader<fs::File>,
}

impl Fingerprint {
    pub fn evidence(&self, rows: &Value) -> Value {
        json!({"path": self.path, "sha256": self.digest, "row_count": rows})
    }
}

pub fn evidence(path: Option<String>, raw: &[u8], rows: &Value) -> Value {
    json!({"path": path, "sha256": hash(raw), "row_count": rows})
}

pub fn hash_output(
    write: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
) -> std::io::Result<String> {
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = HashWriter(Sha256::new());
    write(&mut output)?;
    Ok(format!("{:x}", output.0.finalize()))
}

pub fn hash(raw: &[u8]) -> String {
    format!("{:x}", Sha256::digest(raw))
}

fn target_available(target: &Path) -> Result<(), ManifestError> {
    match fs::symlink_metadata(target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(item)
            if item.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !item.is_file() =>
        {
            Err(ManifestError::Access)
        }
        _ => Err(ManifestError::Conflict),
    }
}

fn contains_absolute(text: &str) -> bool {
    text.starts_with(['/', '\\'])
        || text
            .as_bytes()
            .windows(3)
            .enumerate()
            .any(|(index, bytes)| {
                bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && matches!(bytes[2], b'/' | b'\\')
                    && (index == 0 || !text.as_bytes()[index - 1].is_ascii_alphanumeric())
                    && !(bytes[2] == b'/' && text.as_bytes().get(index + 3) == Some(&b'/'))
            })
        || text.contains("\\\\")
}

fn sanitize(value: &Value) -> Value {
    match value {
        Value::String(value) if contains_absolute(value) => json!("[redacted-path]"),
        Value::Array(items) => Value::Array(items.iter().map(sanitize).collect()),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(key, _)| !contains_absolute(key))
                .map(|(key, value)| (key.clone(), sanitize(value)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

impl Manifest {
    pub fn prepare(root: Option<&OsStr>, output: &OsStr) -> Result<Self, ManifestError> {
        let root = VerifiedDirectory::open(root.ok_or(ManifestError::Access)?)
            .map_err(|_| ManifestError::Access)?;
        let (parent, name) = root
            .output_parent(output)
            .map_err(|_| ManifestError::Access)?;
        let name = name
            .to_str()
            .filter(|name| valid_filename(name))
            .ok_or(ManifestError::Access)?;
        if !Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return Err(ManifestError::Access);
        }
        let target = parent.path().join(name);
        target_available(&target)?;
        Ok(Self {
            root,
            parent,
            target,
        })
    }

    pub fn read(
        &self,
        source: &OsStr,
        limit: u64,
    ) -> Result<(Option<String>, Vec<u8>), InspectError> {
        if source == "-" {
            Ok((None, crate::access::read_bounded_stdin(limit)?))
        } else {
            let (path, raw) = self.root.read_relative(source, limit)?;
            Ok((Some(crate::dataset::relative_name(&path)?), raw))
        }
    }

    pub fn fingerprint(&self, source: &OsStr) -> Result<Fingerprint, InspectError> {
        let (path, mut file) = self.root.lock_relative(source, crate::access::MAX_BYTES)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 32 * 1024];
        loop {
            let count = file.read(&mut buffer).map_err(|_| InspectError::Access)?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
        }
        Ok(Fingerprint {
            path: crate::dataset::relative_name(&path)?,
            digest: format!("{:x}", digest.finalize()),
            _input: file,
        })
    }

    pub fn publish(
        &self,
        command: &str,
        lineage: Value,
        assumptions: Value,
        params: Value,
    ) -> Result<(), ManifestError> {
        let mut safe_params = sanitize(&params);
        if params.get("spec").is_some() && safe_params["spec"] != params["spec"] {
            safe_params["spec_redacted"] = json!(true);
        }
        let document = json!({
            "provenance_contract_version": "1.0.0", "command": command,
            "public_lineage": sanitize(&lineage), "analytical_assumptions": sanitize(&assumptions),
            "reproducibility_params": safe_params,
        });
        let mut bytes =
            canonical_v2::canonical_bytes(&document).map_err(|_| ManifestError::Contract)?;
        if bytes.len() >= MAX_MANIFEST {
            return Err(ManifestError::Contract);
        }
        bytes.push(b'\n');
        self.root.verify().map_err(|_| ManifestError::Access)?;
        self.parent.verify().map_err(|_| ManifestError::Access)?;
        target_available(&self.target)?;
        let mut output = Temporary::create(self.parent.path(), "manifest")
            .map_err(|_| ManifestError::Conflict)?;
        output
            .file
            .write_all(&bytes)
            .and_then(|_| output.file.flush())
            .and_then(|_| output.file.sync_all())
            .map_err(|_| ManifestError::Conflict)?;
        self.root.verify().map_err(|_| ManifestError::Access)?;
        self.parent.verify().map_err(|_| ManifestError::Access)?;
        target_available(&self.target)?;
        output
            .publish(&self.target, false)
            .map_err(|_| ManifestError::Conflict)
    }
}

pub fn assumption(category: &str, key: &str, summary: &str, value: Value) -> Value {
    json!({"category": category, "key": key, "summary": summary, "value": value})
}

pub fn reproducibility(
    versions: Map<String, Value>,
    options: Value,
    spec: Option<&Value>,
) -> Value {
    let mut result = json!({
        "binary_version": env!("CARGO_PKG_VERSION"),
        "contract_versions": versions,
        "options": options,
    });
    if let Some(spec) = spec {
        result["spec"] = spec.clone();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_redaction_leaves_urls_relative_paths_and_hashes_intact() {
        let drive = format!("{}:{}", 'X', r"\private\sample.csv");
        let document = json!({"value":drive,"https://example.test/item":"folder/sample.csv","hash":hash(b"a")});
        let safe = sanitize(&document);
        assert_eq!(safe["value"], "[redacted-path]");
        assert_eq!(safe["https://example.test/item"], "folder/sample.csv");
        assert_eq!(safe["hash"], document["hash"]);
        assert_eq!(
            hash_output(|writer| writer.write_all(b"abc")).unwrap(),
            hash(b"abc")
        );
    }
}
