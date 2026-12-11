use std::{ffi::OsStr, path::Path};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    InspectError, access,
    catalog::Catalog,
    csv_v2::{self, Projection},
    json_v2,
};

pub struct Dataset {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub byte_size: usize,
    pub encoding: &'static str,
    pub preamble: Option<String>,
    pub content_sha256: String,
}

impl Dataset {
    pub fn manifest(&self, v2: bool) -> Value {
        let mut output = manifest_to_public_dict(&DatasetManifestV2 {
            header: self.header.clone(),
            rows: self.rows.len(),
            byte_size: self.byte_size,
            encoding: self.encoding,
            preamble: self.preamble.as_deref(),
        });
        if !v2 {
            let object = output.as_object_mut().unwrap();
            object.swap_remove("preamble");
            object.insert("content_sha256".to_owned(), json!(self.content_sha256));
        }
        output
    }
}

#[derive(Default)]
struct Records {
    width: usize,
    reject_empty: bool,
    current: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Projection for Records {
    fn bind(&mut self, header: &[String]) -> Result<(), InspectError> {
        self.width = header.len();
        Ok(())
    }

    fn blank(&mut self) -> Result<(), InspectError> {
        if self.reject_empty {
            Err(InspectError::Format)
        } else {
            Ok(())
        }
    }

    fn capture(&self, column: usize) -> bool {
        column < self.width
    }

    fn cell(&mut self, _: usize, value: String) {
        self.current.push(value);
    }

    fn row(&mut self, _: usize) -> Result<(), InspectError> {
        self.rows.push(std::mem::take(&mut self.current));
        Ok(())
    }
}

pub fn is_json(source: &OsStr) -> bool {
    Path::new(source).extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("json")
            || ext
                .to_str()
                .is_some_and(|text| !text.is_ascii() && crate::unicode16::casefold(text) == "json")
    })
}

pub(crate) fn read_snapshot(
    source: &OsStr,
    root: &OsStr,
    catalog: Option<&Catalog>,
) -> Result<Dataset, InspectError> {
    let raw = access::read_verified_bytes(source, root, access::MAX_BYTES)?;
    csv_snapshot(&raw, catalog)
}

fn csv_snapshot(raw: &[u8], catalog: Option<&Catalog>) -> Result<Dataset, InspectError> {
    let mut records = Records::default();
    let metadata = csv_v2::scan_snapshot(raw, catalog, &mut records)?;
    Ok(Dataset {
        header: metadata.header,
        rows: records.rows,
        byte_size: raw.len(),
        encoding: metadata.encoding,
        preamble: metadata.preamble.map(str::to_owned),
        content_sha256: format!("{:x}", Sha256::digest(raw)),
    })
}

pub(crate) fn sidecar_rows(raw: &[u8]) -> Result<(Vec<String>, Vec<Vec<String>>), InspectError> {
    std::str::from_utf8(raw).map_err(|_| InspectError::Encoding)?;
    let mut records = Records {
        reject_empty: true,
        ..Records::default()
    };
    let metadata = csv_v2::scan_snapshot(raw, None, &mut records)?;
    Ok((metadata.header, records.rows))
}

pub fn read_v2(source: &OsStr, root: &OsStr) -> Result<Dataset, InspectError> {
    read_v2_with_arrays(source, root, &[])
}

pub(crate) fn read_v2_with_arrays(
    source: &OsStr,
    root: &OsStr,
    native_arrays: &[String],
) -> Result<Dataset, InspectError> {
    if !is_json(source) {
        let catalog = Catalog::load().ok_or(InspectError::Invalid)?;
        return read_snapshot(source, root, Some(&catalog));
    }
    let raw = access::read_verified_bytes(source, root, json_v2::MAX_BYTES)?;
    json_snapshot(&raw, native_arrays)
}

fn json_snapshot(raw: &[u8], native_arrays: &[String]) -> Result<Dataset, InspectError> {
    let (header, rows) = json_v2::parse(raw, native_arrays)?;
    Ok(Dataset {
        header,
        rows,
        byte_size: raw.len(),
        encoding: if raw.starts_with(b"\xef\xbb\xbf") {
            "utf-8-sig"
        } else {
            "utf-8"
        },
        preamble: None,
        content_sha256: format!("{:x}", Sha256::digest(raw)),
    })
}

pub(crate) fn relative_name(path: &Path) -> Result<String, InspectError> {
    Ok(path
        .to_str()
        .ok_or(InspectError::Access)?
        .replace('\\', "/"))
}

#[derive(Default)]
pub(crate) struct SnapshotLimit {
    bytes: u64,
    rows: usize,
    cells: usize,
}

impl SnapshotLimit {
    pub fn read(
        &mut self,
        source: &OsStr,
        root: &access::VerifiedDirectory,
    ) -> Result<(std::path::PathBuf, Dataset), InspectError> {
        if !is_json(source)
            && !Path::new(source)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
        {
            return Err(InspectError::Format);
        }
        let (name, data) = snapshot(source, root, access::MAX_BYTES - self.bytes)?;
        self.bytes += data.byte_size as u64;
        self.rows += data.rows.len();
        self.cells += (data.rows.len() + 1) * data.header.len();
        if self.rows > csv_v2::MAX_ROWS || self.cells > csv_v2::MAX_CELLS {
            return Err(InspectError::Cells);
        }
        Ok((name, data))
    }
}

fn snapshot(
    source: &OsStr,
    root: &access::VerifiedDirectory,
    remaining: u64,
) -> Result<(std::path::PathBuf, Dataset), InspectError> {
    if is_json(source) {
        let (name, raw) = root.read_relative(source, remaining.min(json_v2::MAX_BYTES))?;
        Ok((name, json_snapshot(&raw, &[])?))
    } else {
        let (name, raw) = root.read_relative(source, remaining)?;
        let catalog = Catalog::load().ok_or(InspectError::Invalid)?;
        Ok((name, csv_snapshot(&raw, Some(&catalog))?))
    }
}

pub fn inspect_v2(
    source: &OsStr,
    root: &OsStr,
    resolve_columns: bool,
) -> Result<(Value, Option<Value>), InspectError> {
    if is_json(source) {
        let dataset = read_v2(source, root)?;
        let resolution = if resolve_columns {
            Some(
                Catalog::load()
                    .ok_or(InspectError::Header)?
                    .candidates(&dataset.header),
            )
        } else {
            None
        };
        return Ok((dataset.manifest(true), resolution));
    }
    let raw = access::read_verified_bytes(source, root, access::MAX_BYTES)?;
    let catalog = Catalog::load().ok_or(InspectError::Header)?;
    let byte_size = raw.len();
    let view = csv_v2::inspect(&raw, &catalog)?;
    drop(raw);
    let resolution = resolve_columns.then(|| catalog.candidates(&view.header));
    let manifest = DatasetManifestV2 {
        header: view.header,
        rows: view.rows,
        byte_size,
        encoding: view.encoding,
        preamble: view.preamble,
    };
    Ok((manifest_to_public_dict(&manifest), resolution))
}

pub fn read_v1(source: &OsStr, root: &OsStr) -> Result<Dataset, InspectError> {
    crate::csv_v1::read(source, root)
}

pub struct DatasetManifestV2<'a> {
    pub header: Vec<String>,
    pub rows: usize,
    pub byte_size: usize,
    pub encoding: &'static str,
    pub preamble: Option<&'a str>,
}

pub fn manifest_to_public_dict(manifest: &DatasetManifestV2<'_>) -> Value {
    json!({
        "columns": manifest.header,
        "row_count": manifest.rows,
        "column_count": manifest.header.len(),
        "byte_size": manifest.byte_size,
        "encoding": manifest.encoding,
        "preamble": manifest.preamble,
    })
}
