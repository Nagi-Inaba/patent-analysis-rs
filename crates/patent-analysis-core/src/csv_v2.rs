use std::borrow::Cow;
use std::collections::HashSet;

use memchr::{memchr, memchr2, memchr3};

use crate::InspectError::{self, Cells, Encoding, Format, Header, Rows};
use crate::catalog::{Catalog, is_space};

const READ_SIZE: usize = 8192;
pub(crate) const MAX_COLUMNS: usize = 1_000;
pub(crate) const MAX_ROWS: usize = 100_000;
pub(crate) const MAX_CELLS: usize = 2_000_000;
const MAX_FIELD: usize = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codec {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl Codec {
    fn detect(raw: &[u8]) -> (Self, usize) {
        if raw.starts_with(b"\xef\xbb\xbf") {
            (Self::Utf8Bom, 3)
        } else if raw.starts_with(b"\xff\xfe") {
            (Self::Utf16Le, 2)
        } else if raw.starts_with(b"\xfe\xff") {
            (Self::Utf16Be, 2)
        } else {
            (Self::Utf8, 0)
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "utf-8",
            Self::Utf8Bom => "utf-8-sig",
            Self::Utf16Le | Self::Utf16Be => "utf-16",
        }
    }

    // A failed decode discards the whole newly read block. Keep incomplete
    // sequences for the next block just as the incremental codecs do.
    fn decode(self, raw: &[u8], final_block: bool) -> Result<(Cow<'_, str>, usize), InspectError> {
        if matches!(self, Self::Utf8 | Self::Utf8Bom) {
            return match std::str::from_utf8(raw) {
                Ok(text) => Ok((Cow::Borrowed(text), raw.len())),
                Err(error) if error.error_len().is_none() && !final_block => {
                    let offset = error.valid_up_to();
                    Ok((
                        Cow::Borrowed(std::str::from_utf8(&raw[..offset]).unwrap()),
                        offset,
                    ))
                }
                Err(_) => Err(Encoding),
            };
        }

        let unit = |pair: &[u8; 2]| {
            let bytes = *pair;
            match self {
                Self::Utf16Le => u16::from_le_bytes(bytes),
                _ => u16::from_be_bytes(bytes),
            }
        };
        let mut consumed = raw.len() & !1;
        if !final_block
            && consumed >= 2
            && (0xd800..=0xdbff).contains(&unit(raw[consumed - 2..consumed].try_into().unwrap()))
        {
            consumed -= 2;
        }
        if final_block && consumed != raw.len() {
            return Err(Encoding);
        }
        let mut text = String::with_capacity(consumed);
        for character in char::decode_utf16(raw[..consumed].as_chunks::<2>().0.iter().map(unit)) {
            text.push(character.map_err(|_| Encoding)?);
        }
        Ok((Cow::Owned(text), consumed))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Start,
    Bare,
    Quoted,
    AfterQuote,
}

struct Record {
    values: Vec<String>,
    width: usize,
    blank: bool,
}

/// Receives only the selected physical columns after the header is resolved.
pub trait Projection {
    fn bind(&mut self, _header: &[String]) -> Result<(), InspectError> {
        Ok(())
    }
    fn capture(&self, _column: usize) -> bool {
        false
    }
    fn cell(&mut self, _column: usize, _value: String) {}
    fn blank(&mut self) -> Result<(), InspectError> {
        Ok(())
    }
    fn row(&mut self, _ordinal: usize) -> Result<(), InspectError> {
        Ok(())
    }
}

fn invalid_header(record: &Record, space: impl Fn(char) -> bool) -> bool {
    record.width > MAX_COLUMNS
        || record
            .values
            .iter()
            .any(|name| name.trim_matches(&space).is_empty())
        || record.values.iter().collect::<HashSet<_>>().len() != record.width
}

struct MetadataOnly;
impl Projection for MetadataOnly {}

struct Scan<'a, P> {
    projection: P,
    catalog: Option<&'a Catalog>,
    field: Field,
    field_value: String,
    field_length: usize,
    record: Record,
    started: bool,
    after_cr: bool,
    total_cells: usize,
    preamble: Option<&'a str>,
    header: Option<Vec<String>>,
    rows: usize,
}

impl<'a, P: Projection> Scan<'a, P> {
    fn new(catalog: Option<&'a Catalog>, projection: P) -> Self {
        Self {
            catalog,
            projection,
            field: Field::Start,
            field_value: String::new(),
            field_length: 0,
            record: Record {
                values: Vec::new(),
                width: 0,
                blank: true,
            },
            started: false,
            after_cr: false,
            total_cells: 0,
            preamble: None,
            header: None,
            rows: 0,
        }
    }

    fn append(&mut self, text: &str) -> Result<(), InspectError> {
        self.field_length += if text.is_ascii() {
            text.len()
        } else {
            text.chars().count()
        };
        if self.field_length > MAX_FIELD {
            return Err(Format);
        }
        if self.catalog.is_some()
            && self.record.blank
            && text.chars().any(|character| !is_space(character))
        {
            self.record.blank = false;
        }
        if (self.header.is_none() && self.record.width < MAX_CELLS)
            || self.projection.capture(self.record.width)
        {
            self.field_value.push_str(text);
        }
        Ok(())
    }

    fn finish_field(&mut self) {
        if self.header.is_none() && self.record.width < MAX_CELLS {
            self.record
                .values
                .push(std::mem::take(&mut self.field_value));
        }

        if self.projection.capture(self.record.width) {
            self.projection
                .cell(self.record.width, std::mem::take(&mut self.field_value));
        }
        self.record.width += 1;
        self.field_length = 0;
        self.field = Field::Start;
    }

    fn finish_record(&mut self) -> Result<(), InspectError> {
        if self.started {
            self.finish_field();
        }
        self.started = false;
        if self.catalog.is_some() {
            self.total_cells += self.record.width;
            if self.total_cells > MAX_CELLS {
                return Err(Cells);
            }
        }
        let record = std::mem::replace(
            &mut self.record,
            Record {
                values: Vec::new(),
                width: 0,
                blank: true,
            },
        );
        if if self.catalog.is_some() {
            record.blank
        } else {
            record.width == 0
        } {
            return self.projection.blank();
        }
        if let Some(header) = &self.header {
            if self.rows == MAX_ROWS {
                return Err(Rows);
            }
            if record.width != header.len() {
                return Err(if self.catalog.is_some() {
                    Header
                } else {
                    Cells
                });
            }
            if self.catalog.is_none() {
                self.total_cells += record.width;
                if self.total_cells > MAX_CELLS {
                    return Err(Cells);
                }
            }
            self.rows += 1;
            self.projection.row(self.rows)?;
        } else if self.preamble.is_none()
            && let Some(policy) = self
                .catalog
                .and_then(|catalog| catalog.preamble(&record.values[0]))
        {
            if !policy.matches_url(&record.values[1..].join(",")) {
                return Err(Header);
            }
            self.preamble = Some(&policy.source_id);
        } else {
            if let Some(catalog) = self.catalog {
                if !catalog.matches_signature(self.preamble, &record.values)
                    || invalid_header(&record, is_space)
                {
                    return Err(Header);
                }
            } else {
                if invalid_header(&record, crate::unicode16::py_isspace) {
                    return Err(Cells);
                }
                self.total_cells = record.width;
            }
            self.projection.bind(&record.values)?;
            self.header = Some(record.values);
        }
        Ok(())
    }

    // TextIOWrapper yields a whole physical line to _csv. Hold an error
    // found in a partial line until that line has decoded successfully.
    fn feed(
        &mut self,
        mut text: &str,
        pending: &mut Option<InspectError>,
    ) -> Result<(), InspectError> {
        while let Some(end) = memchr2(b'\r', b'\n', text.as_bytes()) {
            if let Some(error) = pending.take() {
                return Err(error);
            }
            self.scan(&text[..=end])?;
            text = &text[end + 1..];
        }
        if pending.is_none() && !text.is_empty() {
            *pending = self.scan(text).err();
        }
        Ok(())
    }

    fn scan(&mut self, mut text: &str) -> Result<(), InspectError> {
        while let Some(&byte) = text.as_bytes().first() {
            if self.after_cr {
                self.after_cr = false;
                if byte == b'\n' {
                    text = &text[1..];
                    continue;
                }
            }
            match self.field {
                Field::Quoted => {
                    let Some(end) = memchr(b'"', text.as_bytes()) else {
                        return self.append(text);
                    };
                    self.append(&text[..end])?;
                    self.field = Field::AfterQuote;
                    text = &text[end + 1..];
                }
                Field::AfterQuote if byte == b'"' => {
                    self.append("\"")?;
                    self.field = Field::Quoted;
                    text = &text[1..];
                }
                Field::Start if byte == b'"' => {
                    self.started = true;
                    self.field = Field::Quoted;
                    text = &text[1..];
                }
                _ if byte == b',' => {
                    self.started = true;
                    self.finish_field();
                    text = &text[1..];
                }
                _ if byte == b'\r' || byte == b'\n' => {
                    self.finish_record()?;
                    self.after_cr = byte == b'\r';
                    text = &text[1..];
                }
                Field::AfterQuote => return Err(Format),
                Field::Start | Field::Bare => {
                    self.started = true;
                    self.field = Field::Bare;
                    let end = memchr3(b',', b'\r', b'\n', text.as_bytes()).unwrap_or(text.len());
                    self.append(&text[..end])?;
                    text = &text[end..];
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct Metadata<'a> {
    pub header: Vec<String>,
    pub rows: usize,
    pub encoding: &'static str,
    pub preamble: Option<&'a str>,
}

pub fn inspect<'a>(raw: &[u8], catalog: &'a Catalog) -> Result<Metadata<'a>, InspectError> {
    scan_snapshot(raw, Some(catalog), &mut MetadataOnly)
}

pub(crate) fn scan_snapshot<'a>(
    raw: &[u8],
    catalog: Option<&'a Catalog>,
    projection: &mut impl Projection,
) -> Result<Metadata<'a>, InspectError> {
    let (codec, mut offset) = Codec::detect(raw);
    let mut scan = Scan::new(catalog, projection);
    let mut hold_cr = false;
    let mut pending = None;
    for read_end in (READ_SIZE..raw.len())
        .step_by(READ_SIZE)
        .chain(std::iter::once(raw.len()))
    {
        let (decoded, consumed) = codec.decode(&raw[offset..read_end], false)?;
        offset += consumed;
        if decoded.is_empty() {
            continue;
        }
        if hold_cr {
            scan.feed("\r", &mut pending)?;
        }
        let text = decoded.as_ref();
        // TextIOWrapper's newline decoder keeps a trailing CR until lookahead.
        // Only expose it to the parser after the next block decodes successfully.
        hold_cr = text.ends_with('\r');
        let text = if hold_cr {
            &text[..text.len() - 1]
        } else {
            text
        };
        scan.feed(text, &mut pending)?;
    }
    codec.decode(&raw[offset..], true)?;
    if hold_cr {
        scan.feed("\r", &mut pending)?;
    }
    if let Some(error) = pending {
        return Err(error);
    }
    if scan.field == Field::Quoted {
        return Err(Format);
    }
    if scan.started {
        scan.finish_record()?;
    }
    Ok(Metadata {
        header: scan.header.ok_or(Header)?,
        rows: scan.rows,
        encoding: codec.label(),
        preamble: scan.preamble,
    })
}

/// Read 8 KiB blocks from a single verified stream, keeping only codec carry
/// bytes at block boundaries. Header and CSV validation share the inspect scanner.
pub fn scan_projected(
    mut reader: impl std::io::Read,
    catalog: &Catalog,
    projection: &mut impl Projection,
) -> Result<usize, InspectError> {
    let mut buffer = [0; READ_SIZE + 4];
    let mut carry = 0;
    let mut codec = None;
    let mut hold_cr = false;
    let mut pending = None;
    let mut scan = Scan::new(Some(catalog), projection);
    loop {
        let mut count = 0;
        while count < READ_SIZE {
            match reader.read(&mut buffer[carry + count..carry + READ_SIZE]) {
                Ok(0) => break,
                Ok(size) => count += size,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(InspectError::Access),
            }
        }
        let end = carry + count;
        if count == 0 {
            codec
                .unwrap_or(Codec::Utf8)
                .decode(&buffer[..carry], true)?;
            if hold_cr {
                scan.feed("\r", &mut pending)?;
            }
            if let Some(error) = pending {
                return Err(error);
            }
            if scan.field == Field::Quoted {
                return Err(Format);
            }
            if scan.started {
                scan.finish_record()?;
            }
            return scan.header.is_some().then_some(scan.rows).ok_or(Header);
        }
        let (encoding, bom) =
            codec.map_or_else(|| Codec::detect(&buffer[..end]), |encoding| (encoding, 0));
        codec = Some(encoding);
        let (decoded, consumed) = encoding.decode(&buffer[bom..end], false)?;
        if !decoded.is_empty() {
            if hold_cr {
                scan.feed("\r", &mut pending)?;
            }
            let text = decoded.as_ref();
            hold_cr = text.ends_with('\r');
            scan.feed(
                if hold_cr {
                    &text[..text.len() - 1]
                } else {
                    text
                },
                &mut pending,
            )?;
        }
        let offset = bom + consumed;
        buffer.copy_within(offset..end, 0);
        carry = end - offset;
    }
}

impl<P: Projection + ?Sized> Projection for &mut P {
    fn bind(&mut self, header: &[String]) -> Result<(), InspectError> {
        (**self).bind(header)
    }
    fn capture(&self, column: usize) -> bool {
        (**self).capture(column)
    }
    fn cell(&mut self, column: usize, value: String) {
        (**self).cell(column, value);
    }
    fn blank(&mut self) -> Result<(), InspectError> {
        (**self).blank()
    }
    fn row(&mut self, ordinal: usize) -> Result<(), InspectError> {
        (**self).row(ordinal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_csv_precedence_and_metadata_match_fixed_examples() {
        let catalog = Catalog::load().unwrap();
        let view = inspect(b"a,b\r\n1,\"x\r\ny\"\r\n,\r\n", &catalog).unwrap();
        assert_eq!(view.header, ["a", "b"]);
        assert_eq!(view.rows, 1);
        assert_eq!(inspect(b"a,b\n\"x\" ,2\n", &catalog).unwrap_err(), Format);
        assert_eq!(
            inspect(b"a,b\n\"x\" ,2\n\xff", &catalog).unwrap_err(),
            Encoding
        );
        assert_eq!(inspect(b"a,b\nbad\n", &catalog).unwrap_err(), Header);
    }

    #[test]
    fn projected_reader_carries_utf16_surrogates_and_discards_unused_columns() {
        struct Selected {
            value: String,
            slots: Vec<(usize, String)>,
        }
        impl Projection for Selected {
            fn bind(&mut self, header: &[String]) -> Result<(), InspectError> {
                assert_eq!(header, ["x", "y"]);
                Ok(())
            }
            fn capture(&self, column: usize) -> bool {
                column == 1
            }
            fn cell(&mut self, column: usize, value: String) {
                assert_eq!(column, 1);
                self.value = value;
            }
            fn row(&mut self, ordinal: usize) -> Result<(), InspectError> {
                self.slots.push((ordinal, std::mem::take(&mut self.value)));
                Ok(())
            }
        }
        // Place the high surrogate of an unused cell at the very end of an
        // 8 KiB input block. Its low surrogate and quoted CRLF follow it.
        let data = format!("x,y\r\n\"{}😀\r\nignored\",wanted\r\n", "大".repeat(4088));
        let mut bytes = Vec::from(b"\xff\xfe");
        for unit in data.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(&bytes[8190..8192], &0xd83d_u16.to_le_bytes());
        let catalog = Catalog::load().unwrap();
        let mut selected = Selected {
            value: String::new(),
            slots: Vec::new(),
        };
        assert_eq!(
            scan_projected(bytes.as_slice(), &catalog, &mut selected),
            Ok(1)
        );
        assert_eq!(selected.slots, [(1, "wanted".to_owned())]);
        bytes.push(0);
        assert_eq!(
            scan_projected(bytes.as_slice(), &catalog, &mut selected),
            Err(Encoding)
        );
    }
}
