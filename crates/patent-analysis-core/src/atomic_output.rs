use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{GENERIC_WRITE, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_DISPOSITION_INFO, FILE_RENAME_INFO, FILE_SHARE_READ, FileDispositionInfo,
    FileRenameInfo, SetFileInformationByHandle,
};

#[repr(C)]
struct Rename {
    flags: u32,
    directory: HANDLE,
    name_bytes: u32,
    name: [u16; 32_768],
}

const _: () =
    assert!(std::mem::offset_of!(Rename, name) == std::mem::offset_of!(FILE_RENAME_INFO, FileName));

pub(crate) struct Temporary {
    pub(crate) file: File,
    published: bool,
}

impl Temporary {
    pub(crate) fn create(directory: &Path, filename: &str) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_nanos();
        let pid = std::process::id();
        for _ in 0..16 {
            let counter = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(".{filename}.{pid:x}-{nanos:x}-{counter:x}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .access_mode(GENERIC_WRITE | DELETE)
                .share_mode(FILE_SHARE_READ)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Self {
                        file,
                        published: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary output exists",
        ))
    }

    pub(crate) fn publish(mut self, destination: &Path, overwrite: bool) -> io::Result<()> {
        let utf16: Vec<_> = destination.as_os_str().encode_wide().collect();
        let mut rename = Rename {
            flags: u32::from(overwrite),
            directory: std::ptr::null_mut(),
            name_bytes: (utf16.len() * size_of::<u16>()) as u32,
            name: [0; 32_768],
        };
        if utf16.len() >= rename.name.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "artifact name too long",
            ));
        }
        rename.name[..utf16.len()].copy_from_slice(&utf16);
        // Rename the synced file into the verified directory without following the target entry.
        let length = std::mem::offset_of!(Rename, name) + (utf16.len() + 1) * size_of::<u16>();
        let result = unsafe {
            SetFileInformationByHandle(
                self.file.as_raw_handle(),
                FileRenameInfo,
                std::ptr::from_ref(&rename).cast(),
                length as u32,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }
        self.published = true;
        Ok(())
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.published {
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            // Schedule removal of this open temporary file when its handle closes.
            unsafe {
                SetFileInformationByHandle(
                    self.file.as_raw_handle(),
                    FileDispositionInfo,
                    std::ptr::from_ref(&disposition).cast(),
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                )
            };
        }
    }
}

pub(crate) fn valid_filename(name: &str) -> bool {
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
