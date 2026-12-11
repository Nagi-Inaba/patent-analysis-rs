use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Globalization::{LCMAP_LOWERCASE, LCMapStringEx};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, FileIdInfo,
    GetDriveTypeW, GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileType,
    GetFinalPathNameByHandleW, QueryDosDeviceW,
};

use crate::InspectError::{self, Access};

pub const MAX_BYTES: u64 = 300 * 1024 * 1024;
const DRIVE_FIXED: u32 = 3;
const PATH_CAPACITY: usize = 32_768;
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn validate_path(raw: &OsStr) -> Result<(), InspectError> {
    let text = raw.to_string_lossy().replace('/', "\\");
    if text.trim().is_empty()
        || text.contains('\0')
        || ["\\\\", "\\??\\", "\\?\\", "\\.\\"]
            .iter()
            .any(|prefix| text.starts_with(prefix))
        || Path::new(raw)
            .components()
            .any(|part| part == Component::ParentDir)
    {
        return Err(Access);
    }
    if let Some((drive, tail)) = text.split_once(':')
        && (drive.len() != 1
            || !drive.as_bytes()[0].is_ascii_alphabetic()
            || !tail.starts_with('\\')
            || tail.contains(':'))
    {
        return Err(Access);
    }
    Ok(())
}

fn local_drive(path: &Path) -> Result<(), InspectError> {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(Access);
    };
    if !matches!(prefix.kind(), std::path::Prefix::Disk(_)) || !path.is_absolute() {
        return Err(Access);
    }
    let drive = wide(prefix.as_os_str());
    let root = [drive[0], drive[1], u16::from(b'\\'), 0];
    let mut mapping = vec![0; PATH_CAPACITY];
    // The pointers refer to NUL-terminated names and a writable buffer.
    let (kind, mapped) = unsafe {
        (
            GetDriveTypeW(root.as_ptr()),
            QueryDosDeviceW(drive.as_ptr(), mapping.as_mut_ptr(), PATH_CAPACITY as u32),
        )
    };
    let subst = "\\??\\".encode_utf16().collect::<Vec<_>>();
    if kind != DRIVE_FIXED || mapped == 0 || mapping.starts_with(&subst) {
        return Err(Access);
    }
    Ok(())
}

fn windows_lower(path: &Path) -> Result<PathBuf, InspectError> {
    let input: Vec<_> = path.as_os_str().encode_wide().collect();
    let length = i32::try_from(input.len()).map_err(|_| Access)?;
    let invariant_locale = [0];
    // First ask for the length, then map into an appropriately sized buffer.
    let map = |output, capacity| unsafe {
        LCMapStringEx(
            invariant_locale.as_ptr(),
            LCMAP_LOWERCASE,
            input.as_ptr(),
            length,
            output,
            capacity,
            null(),
            null_mut(),
            0,
        )
    };
    let needed = map(null_mut(), 0);
    if needed <= 0 {
        return Err(Access);
    }
    let mut lower = vec![0; needed as usize];
    if map(lower.as_mut_ptr(), needed) != needed {
        return Err(Access);
    }
    Ok(OsString::from_wide(&lower).into())
}

fn require_inside(root: &Path, candidate: &Path) -> Result<(), InspectError> {
    if !windows_lower(candidate)?.starts_with(windows_lower(root)?) {
        return Err(Access);
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
enum Identity {
    Full(u64, [u8; 16]),
    Legacy(u32, u64),
}

struct Information {
    identity: Identity,
    attributes: u32,
    size: u64,
}

impl Information {
    fn read(file: &File) -> Result<Self, InspectError> {
        let handle = file.as_raw_handle();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let mut full_id = FILE_ID_INFO::default();
        // Both outputs are valid, writable Win32 structures.
        let has_full_id = unsafe {
            if GetFileType(handle) != FILE_TYPE_DISK
                || GetFileInformationByHandle(handle, &mut info) == 0
                || info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
            {
                return Err(Access);
            }
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&mut full_id as *mut FILE_ID_INFO).cast(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            ) != 0
        };
        let combine = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
        let identity = if has_full_id {
            Identity::Full(full_id.VolumeSerialNumber, full_id.FileId.Identifier)
        } else {
            Identity::Legacy(
                info.dwVolumeSerialNumber,
                combine(info.nFileIndexHigh, info.nFileIndexLow),
            )
        };
        Ok(Self {
            identity,
            attributes: info.dwFileAttributes,
            size: combine(info.nFileSizeHigh, info.nFileSizeLow),
        })
    }

    fn is_directory(&self) -> bool {
        self.attributes & FILE_ATTRIBUTE_DIRECTORY != 0
    }
}

fn open_attributes(path: &Path) -> Result<File, InspectError> {
    OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|_| Access)
}

/// Check each component, opening its metadata without following its final link.
fn checked_components(path: &Path) -> Result<File, InspectError> {
    let mut partial = PathBuf::new();
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        partial.push(component);
        if matches!(component, Component::Prefix(_)) {
            continue;
        }
        let file = open_attributes(&partial)?;
        Information::read(&file)?;
        if components.peek().is_none() {
            return Ok(file);
        }
    }
    Err(Access)
}

fn final_path(file: &File) -> Result<PathBuf, InspectError> {
    let mut buffer = vec![0; PATH_CAPACITY];
    // The opened handle remains live while Win32 writes the normalized name.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            PATH_CAPACITY as u32,
            0,
        )
    } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(Access);
    }
    let value = OsString::from_wide(&buffer[..len]);
    let text = value.to_str().ok_or(Access)?;
    let dos_path = text.strip_prefix("\\\\?\\").unwrap_or(text);
    validate_path(OsStr::new(dos_path))?;
    let path = Path::new(dos_path);
    local_drive(path)?;
    Ok(path.to_path_buf())
}

fn same_identity(left: &Information, right: &Information) -> Result<(), InspectError> {
    if left.identity != right.identity {
        return Err(Access);
    }
    Ok(())
}

fn read_bounded(file: impl Read, known_size: u64, limit: u64) -> Result<Vec<u8>, InspectError> {
    if known_size > limit {
        return Err(Access);
    }
    let mut raw = Vec::with_capacity(known_size as usize + 1);
    file.take(limit + 1)
        .read_to_end(&mut raw)
        .map_err(|_| Access)?;
    if raw.len() as u64 > limit {
        return Err(Access);
    }
    Ok(raw)
}

fn approved_root(allowed_root: &OsStr) -> Result<(PathBuf, PathBuf), InspectError> {
    validate_path(allowed_root)?;
    let root = Path::new(allowed_root);
    if !root.is_absolute() {
        return Err(Access);
    }
    let root = std::path::absolute(root).map_err(|_| Access)?;
    local_drive(&root)?;
    let root_handle = checked_components(&root)?;
    let root_info = Information::read(&root_handle)?;
    if !root_info.is_directory() {
        return Err(Access);
    }
    let final_root = final_path(&root_handle)?;
    let final_root_handle = checked_components(&final_root)?;
    same_identity(&root_info, &Information::read(&final_root_handle)?)?;

    Ok((root, final_root))
}

pub fn validate_allowed_root(allowed_root: &OsStr) -> Result<(), InspectError> {
    approved_root(allowed_root).map(|_| ())
}

fn open_verified(
    source: &OsStr,
    allowed_root: &OsStr,
    limit: u64,
) -> Result<(File, u64), InspectError> {
    validate_path(source)?;
    let (root, final_root) = approved_root(allowed_root)?;
    // The reference applies ntpath.normpath before opening a path, which
    // removes a trailing separator on a regular-file candidate.
    let candidate: PathBuf = std::path::absolute(root.join(source))
        .map_err(|_| Access)?
        .components()
        .collect();
    require_inside(&root, &candidate)?;
    let preopen = checked_components(&candidate)?;
    let before = Information::read(&preopen)?;
    if before.is_directory() || before.size > limit {
        return Err(Access);
    }

    let file = OpenOptions::new()
        .read(true)
        .share_mode(SHARE_ALL)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&candidate)
        .map_err(|_| Access)?;
    let opened = Information::read(&file)?;
    same_identity(&before, &opened)?;
    let resolved = final_path(&file)?;
    require_inside(&final_root, &resolved)?;
    let checked_final = checked_components(&resolved)?;
    same_identity(&opened, &Information::read(&checked_final)?)?;
    Ok((file, opened.size))
}

pub(crate) fn locked_local_file(path: &OsStr) -> Result<(PathBuf, File), InspectError> {
    validate_path(path)?;
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(Access);
    }
    let path: PathBuf = std::path::absolute(path)
        .map_err(|_| Access)?
        .components()
        .collect();
    approved_root(path.parent().ok_or(Access)?.as_os_str())?;
    let checked = checked_components(&path)?;
    let before = Information::read(&checked)?;
    if before.is_directory() {
        return Err(Access);
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(|_| Access)?;
    same_identity(&before, &Information::read(&file)?)?;
    let resolved = final_path(&file)?;
    local_drive(&resolved)?;
    if windows_lower(&path)? != windows_lower(&resolved)? {
        return Err(Access);
    }
    Ok((path, file))
}

pub(crate) fn lock_local_directory(path: &OsStr) -> Result<(PathBuf, File), InspectError> {
    let (path, final_root) = approved_root(path)?;
    let before = Information::read(&checked_components(&path)?)?;
    let open = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(&path)
        .map_err(|_| Access)?;
    same_identity(&before, &Information::read(&open)?)?;
    if windows_lower(&final_path(&open)?)? != windows_lower(&final_root)? {
        return Err(Access);
    }
    Ok((path, open))
}

pub(crate) fn verify_local_directory(path: &Path, handle: &File) -> Result<(), InspectError> {
    same_identity(
        &Information::read(handle)?,
        &Information::read(&checked_components(path)?)?,
    )
}

pub struct VerifiedDirectory {
    path: PathBuf,
    comparison_path: PathBuf,
    handle: File,
}

impl VerifiedDirectory {
    pub fn open(path: &OsStr) -> Result<Self, InspectError> {
        let (_, handle) = lock_local_directory(path)?;
        let path = final_path(&handle)?;
        let comparison_path = windows_lower(&path)?;
        let directory = Self {
            path,
            comparison_path,
            handle,
        };
        directory.verify()?;
        Ok(directory)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.comparison_path.starts_with(&other.comparison_path)
            || other.comparison_path.starts_with(&self.comparison_path)
    }

    pub fn verify(&self) -> Result<(), InspectError> {
        verify_local_directory(&self.path, &self.handle)
    }

    pub(crate) fn read_relative(
        &self,
        source: &OsStr,
        limit: u64,
    ) -> Result<(PathBuf, Vec<u8>), InspectError> {
        self.verify()?;
        let (file, size) = open_verified(source, self.path.as_os_str(), limit)?;
        let resolved = final_path(&file)?;
        self.verify()?;
        require_inside(&self.path, &resolved)?;
        let relative = resolved
            .components()
            .skip(self.path.components().count())
            .collect();
        Ok((relative, read_bounded(file, size, limit)?))
    }

    pub(crate) fn lock_relative(
        &self,
        source: &OsStr,
        limit: u64,
    ) -> Result<(PathBuf, VerifiedReader<File>), InspectError> {
        self.verify()?;
        let (checked, _) = open_verified(source, self.path.as_os_str(), limit)?;
        let resolved = final_path(&checked)?;
        require_inside(&self.path, &resolved)?;
        let (_, input) = locked_local_file(resolved.as_os_str())?;
        let opened = Information::read(&input)?;
        same_identity(&Information::read(&checked)?, &opened)?;
        if opened.size > limit {
            return Err(Access);
        }
        self.verify()?;
        let relative = resolved
            .components()
            .skip(self.path.components().count())
            .collect();
        Ok((
            relative,
            VerifiedReader {
                file: input,
                remaining: limit,
            },
        ))
    }

    pub(crate) fn output_parent(&self, output: &OsStr) -> Result<(Self, OsString), InspectError> {
        validate_path(output)?;
        self.verify()?;
        let target: PathBuf = std::path::absolute(self.path.join(output))
            .map_err(|_| Access)?
            .components()
            .collect();
        require_inside(&self.path, &target)?;
        let filename = target.file_name().ok_or(Access)?.to_owned();
        let parent = Self::open(target.parent().ok_or(Access)?.as_os_str())?;
        require_inside(&self.path, parent.path())?;
        self.verify()?;
        Ok((parent, filename))
    }

    pub(crate) fn create_directories(
        path: &OsStr,
        allowed_root: Option<&Self>,
    ) -> Result<Vec<Self>, InspectError> {
        use crate::atomic_output::valid_filename;

        validate_path(path)?;
        let path = Path::new(path);
        if !path.is_absolute()
            && path
                .components()
                .any(|part| matches!(part, Component::RootDir | Component::Prefix(_)))
        {
            return Err(Access);
        }
        let target = match allowed_root {
            Some(root) => {
                root.verify()?;
                root.path.join(path)
            }
            None => std::path::absolute(path).map_err(|_| Access)?,
        };
        local_drive(&target)?;
        if let Some(root) = allowed_root {
            require_inside(&root.path, &target)?;
        }

        let mut components = target.components();
        let mut drive = PathBuf::new();
        drive.push(components.next().ok_or(Access)?.as_os_str());
        drive.push(components.next().ok_or(Access)?.as_os_str());
        let segments: Vec<_> = components
            .map(|part| match part {
                Component::Normal(name) => name
                    .to_str()
                    .filter(|value| !value.ends_with(['.', ' ']) && valid_filename(value))
                    .ok_or(Access),
                _ => Err(Access),
            })
            .collect::<Result<_, _>>()?;
        let mut locked = vec![Self::open(drive.as_os_str())?];
        for segment in segments {
            let parent = locked.last().unwrap();
            parent.verify()?;
            let candidate = parent.path.join(segment);
            match std::fs::symlink_metadata(&candidate) {
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if let Some(root) = allowed_root {
                        require_inside(&root.path, &candidate)?;
                    }
                    match std::fs::create_dir(&candidate) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(_) => return Err(Access),
                    }
                }
                Err(_) => return Err(Access),
            }
            let child = Self::open(candidate.as_os_str())?;
            if windows_lower(&candidate)? != child.comparison_path {
                return Err(Access);
            }
            locked.push(child);
        }
        if let Some(root) = allowed_root {
            require_inside(&root.path, locked.last().unwrap().path())?;
        }
        Ok(locked)
    }

    pub fn open_file(&self, relative: &Path) -> Result<(PathBuf, File), InspectError> {
        self.verify()?;
        let (file, _) = open_verified(relative.as_os_str(), self.path.as_os_str(), u64::MAX)?;
        let resolved = final_path(&file)?;
        let relative = resolved
            .components()
            .skip(self.path.components().count())
            .collect();
        Ok((relative, file))
    }
}

pub fn read_verified_bytes(
    source: &OsStr,
    allowed_root: &OsStr,
    limit: u64,
) -> Result<Vec<u8>, InspectError> {
    let (file, size) = open_verified(source, allowed_root, limit)?;
    read_bounded(file, size, limit)
}

pub fn open_verified_reader(
    source: &OsStr,
    allowed_root: &OsStr,
    limit: u64,
) -> Result<VerifiedReader<File>, InspectError> {
    let (file, _) = open_verified(source, allowed_root, limit)?;
    Ok(VerifiedReader {
        file,
        remaining: limit,
    })
}

pub fn read_bounded_stdin(limit: u64) -> Result<Vec<u8>, InspectError> {
    read_bounded(std::io::stdin().lock(), 0, limit)
}

pub struct VerifiedReader<R> {
    file: R,
    remaining: u64,
}

impl<R: Read> Read for VerifiedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let count = buf.len().min((self.remaining + 1) as usize);
        let read = self.file.read(&mut buf[..count])?;
        if read as u64 > self.remaining {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "input exceeds the byte limit",
            ));
        }
        self.remaining -= read as u64;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_snapshot_is_rejected_even_if_initial_size_was_smaller() {
        assert_eq!(read_bounded(&b"1234"[..], 2, 4).unwrap(), b"1234");
        assert_eq!(read_bounded(&b"12345"[..], 2, 4), Err(Access));
    }

    #[test]
    fn object_identity_checks_the_volume_and_full_file_id() {
        let info = |volume, byte| Information {
            identity: Identity::Full(volume, [byte; 16]),
            attributes: 0,
            size: 0,
        };
        assert_eq!(same_identity(&info(1, 1), &info(1, 1)), Ok(()));
        assert_eq!(same_identity(&info(1, 1), &info(1, 9)), Err(Access));
        assert_eq!(same_identity(&info(1, 1), &info(2, 1)), Err(Access));
    }
}
