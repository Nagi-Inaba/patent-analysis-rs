use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, GENERIC_WRITE, HANDLE,
};
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_RENAME_INFO, FILE_SHARE_READ,
    FileDispositionInfo, FileRenameInfo, SetFileInformationByHandle,
};

use super::{MAX_SVG_BYTES, RenderError};

fn temporarily_locked(error: &io::Error) -> bool {
    error.raw_os_error().is_some_and(|code| {
        code == ERROR_SHARING_VIOLATION as i32 || code == ERROR_ACCESS_DENIED as i32
    })
}

pub(super) struct Directory {
    path: PathBuf,
    handle: File,
}

impl Directory {
    pub(super) fn open(raw: &OsStr) -> Result<Self, RenderError> {
        let (path, handle) =
            crate::access::lock_local_directory(raw).map_err(|_| RenderError::Conflict)?;
        Ok(Self { path, handle })
    }

    fn existing(&self, path: &Path, svg: &[u8]) -> Result<Option<bool>, RenderError> {
        let deadline = Instant::now() + Duration::from_millis(100);
        loop {
            match fs::symlink_metadata(path) {
                Ok(metadata)
                    if metadata.is_file()
                        && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 =>
                {
                    if let Ok((_, file)) = crate::access::locked_local_file(path.as_os_str()) {
                        let mut bytes = Vec::new();
                        file.take((MAX_SVG_BYTES + 1) as u64)
                            .read_to_end(&mut bytes)
                            .map_err(|_| RenderError::Conflict)?;
                        return Ok(Some(bytes == svg));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) if temporarily_locked(&error) => {}
                _ => return Err(RenderError::Conflict),
            }
            if Instant::now() >= deadline {
                return Err(RenderError::Conflict);
            }
            // A concurrent publisher still holds its exclusive write handle
            // for a short interval after the file becomes visible.
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    pub(super) fn publish(&self, filename: &str, svg: &[u8]) -> Result<&'static str, RenderError> {
        let destination = self.path.join(filename);
        match self.existing(&destination, svg)? {
            Some(true) => return Ok("reused"),
            Some(false) => return Err(RenderError::Conflict),
            None => {}
        }

        let mut temporary =
            Temporary::create(&self.path, filename).map_err(|_| RenderError::Conflict)?;
        temporary
            .file
            .write_all(svg)
            .and_then(|_| temporary.file.flush())
            .and_then(|_| temporary.file.sync_all())
            .map_err(|_| RenderError::Conflict)?;
        crate::access::verify_local_directory(&self.path, &self.handle)
            .map_err(|_| RenderError::Conflict)?;
        match temporary.publish(&destination) {
            Ok(()) => Ok("created"),
            Err(error) => {
                // NTFS can report a sharing or access error while the winner
                // still holds the newly published file. Confirm the winner's
                // verified bytes before treating this as idempotent.
                let winner =
                    error.kind() == io::ErrorKind::AlreadyExists || temporarily_locked(&error);
                if winner && self.existing(&destination, svg)? == Some(true) {
                    Ok("reused")
                } else {
                    Err(RenderError::Conflict)
                }
            }
        }
    }
}

#[repr(C)]
struct Rename {
    flags: u32,
    directory: HANDLE,
    name_bytes: u32,
    name: [u16; 32_768],
}

const _: () =
    assert!(std::mem::offset_of!(Rename, name) == std::mem::offset_of!(FILE_RENAME_INFO, FileName));

struct Temporary {
    file: File,
    published: bool,
}

impl Temporary {
    fn create(directory: &Path, filename: &str) -> io::Result<Self> {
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

    fn publish(mut self, destination: &Path) -> io::Result<()> {
        let utf16: Vec<_> = destination.as_os_str().encode_wide().collect();
        let mut rename = Rename {
            flags: 0,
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
        // Rename the open file into the verified directory. Flags zero disallow replacement.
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

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    #[test]
    fn concurrent_writers_publish_once_and_preserve_the_artifact() {
        let root =
            std::env::temp_dir().join(format!("patent-analysis-output-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        {
            let directory = Directory::open(root.as_os_str()).unwrap();
            for index in 0..32 {
                let name = format!("same-{index}.svg");
                let data = b"fixture SVG";
                let barrier = Barrier::new(2);
                let publish = || {
                    barrier.wait();
                    directory.publish(&name, data)
                };
                let (first, second) = std::thread::scope(|scope| {
                    let other = scope.spawn(publish);
                    (publish(), other.join().unwrap())
                });
                assert!(
                    matches!(
                        (first, second),
                        (Ok("created"), Ok("reused")) | (Ok("reused"), Ok("created"))
                    ),
                    "race at {index}: {first:?}, {second:?}"
                );
                assert_eq!(
                    directory.publish(&name, b"different"),
                    Err(RenderError::Conflict)
                );
                assert_eq!(fs::read(root.join(&name)).unwrap(), data);
                fs::remove_file(root.join(&name)).unwrap();
            }
            assert!(root.read_dir().unwrap().next().is_none());
        }
        fs::remove_dir(root).unwrap();
    }
}
