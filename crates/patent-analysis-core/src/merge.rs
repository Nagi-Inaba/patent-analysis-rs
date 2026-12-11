use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs,
    io::{BufWriter, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::{
    InspectError,
    access::{MAX_BYTES, VerifiedDirectory},
    atomic_output::Temporary,
    csv_v2, dataset,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedupePolicy {
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeError {
    Input(InspectError),
    OutputPath,
    Conflict,
}

struct Rows {
    header: Vec<String>,
    columns: HashMap<String, usize>,
    layouts: Vec<Vec<usize>>,
    rows: Vec<Option<(usize, Vec<String>)>>,
    keys: HashMap<String, usize>,
    input_rows: usize,
    input_cells: usize,
    input_bytes: usize,
    duplicated: usize,
}

impl Rows {
    fn add(
        &mut self,
        data: dataset::Dataset,
        dedupe: Option<(&str, DedupePolicy)>,
    ) -> Result<(), MergeError> {
        self.input_bytes += data.byte_size;
        self.input_rows += data.rows.len();
        self.input_cells += (data.rows.len() + 1) * data.header.len();
        if self.input_bytes as u64 > MAX_BYTES
            || self.input_rows > csv_v2::MAX_ROWS
            || self.input_cells > csv_v2::MAX_CELLS
        {
            return Err(MergeError::Input(InspectError::Cells));
        }
        let key = dedupe.and_then(|(name, policy)| {
            data.header
                .iter()
                .position(|column| column == name)
                .map(|index| (index, policy))
        });
        let layout = data
            .header
            .into_iter()
            .map(|column| {
                *self.columns.entry(column.clone()).or_insert_with(|| {
                    let index = self.header.len();
                    self.header.push(column);
                    index
                })
            })
            .collect();
        if self.header.len() > csv_v2::MAX_COLUMNS {
            return Err(MergeError::Input(InspectError::Header));
        }
        let current = self.layouts.len();
        self.layouts.push(layout);
        for row in data.rows {
            if let Some((column, policy)) = key
                && !crate::unicode16::trim(&row[column]).is_empty()
            {
                let slot = self.rows.len();
                if let Some(previous) = self.keys.get_mut(&row[column]) {
                    self.duplicated += 1;
                    if policy == DedupePolicy::First {
                        continue;
                    }
                    self.rows[*previous] = None;
                    *previous = slot;
                } else {
                    self.keys.insert(row[column].clone(), slot);
                }
            }
            self.rows.push(Some((current, row)));
        }
        Ok(())
    }
}

struct Csv<W> {
    writer: W,
    hash: Sha256,
    bytes: u64,
}

impl<W: Write> Csv<W> {
    fn part(&mut self, text: &str) -> Result<(), MergeError> {
        self.bytes += text.len() as u64;
        if self.bytes > MAX_BYTES {
            return Err(MergeError::Input(InspectError::DatasetBytes));
        }
        self.writer
            .write_all(text.as_bytes())
            .map_err(|_| MergeError::Conflict)?;
        self.hash.update(text.as_bytes());
        Ok(())
    }

    fn row(&mut self, fields: impl IntoIterator<Item = impl AsRef<str>>) -> Result<(), MergeError> {
        for (index, field) in fields.into_iter().enumerate() {
            if index > 0 {
                self.part(",")?;
            }
            let field = field.as_ref();
            if !field.contains([',', '"', '\r', '\n']) {
                self.part(field)?;
                continue;
            }
            self.part("\"")?;
            let mut chunks = field.split('"');
            self.part(chunks.next().unwrap())?;
            for chunk in chunks {
                self.part("\"\"")?;
                self.part(chunk)?;
            }
            self.part("\"")?;
        }
        self.part("\n")
    }
}

fn valid_filename(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let device = stem.to_ascii_uppercase();
    let numbered = device
        .strip_prefix("COM")
        .or_else(|| device.strip_prefix("LPT"));
    !(matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered.is_some_and(|suffix| {
        matches!(
            suffix,
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
    }) || name.contains(['<', '>', '"', ':', '|', '?', '*'])
        || name.chars().any(char::is_control))
}

fn check_target(target: &Path, overwrite: bool) -> Result<(), MergeError> {
    match fs::symlink_metadata(target) {
        Ok(info)
            if !info.is_file() || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
        {
            Err(MergeError::OutputPath)
        }
        Ok(_) if !overwrite => Err(MergeError::Conflict),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(MergeError::Conflict),
    }
}

pub fn merge(
    sources: &[OsString],
    root: &OsStr,
    output: &OsStr,
    dedupe_key: Option<&str>,
    policy: DedupePolicy,
    overwrite: bool,
) -> Result<Value, MergeError> {
    if !(2..=1000).contains(&sources.len())
        || dedupe_key.is_some_and(|key| crate::unicode16::trim(key).is_empty())
    {
        return Err(MergeError::Input(InspectError::Invalid));
    }
    let root = VerifiedDirectory::open(root).map_err(MergeError::Input)?;
    let (parent, filename) = root
        .output_parent(output)
        .map_err(|_| MergeError::OutputPath)?;
    let filename = filename
        .to_str()
        .filter(|name| valid_filename(name))
        .ok_or(MergeError::OutputPath)?;
    if !Path::new(filename)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
    {
        return Err(MergeError::OutputPath);
    }
    let target = parent.path().join(filename);
    check_target(&target, overwrite)?;
    let mut inputs = Vec::with_capacity(sources.len());
    let mut rows = Rows {
        header: Vec::new(),
        columns: HashMap::new(),
        layouts: Vec::new(),
        rows: Vec::new(),
        keys: HashMap::new(),
        input_rows: 0,
        input_cells: 0,
        input_bytes: 0,
        duplicated: 0,
    };
    for source in sources {
        if !dataset::is_json(source)
            && !Path::new(source)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
        {
            return Err(MergeError::Input(InspectError::Format));
        }
        let (relative, data) =
            dataset::merge_input(source, &root, MAX_BYTES - rows.input_bytes as u64)
                .map_err(MergeError::Input)?;
        inputs.push(json!({
            "path": relative.to_str().ok_or(MergeError::Input(InspectError::Access))?.replace('\\', "/"),
            "sha256": data.content_sha256,
            "row_count": data.rows.len(),
        }));
        rows.add(data, dedupe_key.map(|key| (key, policy)))?;
    }
    if dedupe_key.is_some_and(|key| !rows.columns.contains_key(key)) {
        return Err(MergeError::Input(InspectError::Header));
    }
    let count = rows.rows.iter().flatten().count();
    if (count + 1) * rows.header.len() > csv_v2::MAX_CELLS {
        return Err(MergeError::Input(InspectError::Cells));
    }

    parent.verify().map_err(|_| MergeError::OutputPath)?;
    root.verify().map_err(|_| MergeError::OutputPath)?;
    let mut temporary =
        Temporary::create(parent.path(), "merge").map_err(|_| MergeError::Conflict)?;
    let hash = {
        let mut csv = Csv {
            writer: BufWriter::new(&mut temporary.file),
            hash: Sha256::new(),
            bytes: 0,
        };
        csv.row(&rows.header)?;
        let mut fields = vec![""; rows.header.len()];
        for (layout, row) in rows.rows.iter().flatten() {
            fields.fill("");
            for (&column, cell) in rows.layouts[*layout].iter().zip(row) {
                fields[column] = cell;
            }
            csv.row(&fields)?;
        }
        csv.writer.flush().map_err(|_| MergeError::Conflict)?;
        format!("{:x}", csv.hash.finalize())
    };
    temporary
        .file
        .sync_all()
        .map_err(|_| MergeError::Conflict)?;
    root.verify().map_err(|_| MergeError::OutputPath)?;
    parent.verify().map_err(|_| MergeError::OutputPath)?;
    check_target(&target, overwrite)?;
    temporary
        .publish(&target, overwrite)
        .map_err(|_| MergeError::Conflict)?;
    Ok(json!({
        "inputs": inputs,
        "duplicate_rows_removed": rows.duplicated,
        "output": {"row_count": count, "sha256": hash},
    }))
}
