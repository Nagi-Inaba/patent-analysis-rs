use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};

use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

use crate::{access::VerifiedDirectory, atomic_output::Temporary};

#[derive(Debug)]
pub enum InstallError {
    Access,
    Conflict,
}

fn check_file(path: &Path, overwrite: bool) -> Result<(), InstallError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if !metadata.is_file()
                || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 =>
        {
            Err(InstallError::Access)
        }
        Ok(_) if !overwrite => Err(InstallError::Conflict),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(InstallError::Access),
    }
}

pub fn install(
    allowed_root: Option<&OsStr>,
    destination: &OsStr,
    skill: &[u8],
    commands: &[u8],
    overwrite: bool,
) -> Result<(), InstallError> {
    let root = allowed_root
        .map(VerifiedDirectory::open)
        .transpose()
        .map_err(|_| InstallError::Access)?;
    let directories = VerifiedDirectory::create_directories(destination, root.as_ref())
        .map_err(|_| InstallError::Access)?;
    let base = directories.last().unwrap();
    let skill_path = base.path().join("SKILL.md");
    check_file(&skill_path, overwrite)?;

    let references = VerifiedDirectory::create_directories(OsStr::new("references"), Some(base))
        .map_err(|_| InstallError::Access)?;
    let reference_dir = references.last().unwrap();
    let commands_path = reference_dir.path().join("commands.md");
    check_file(&commands_path, overwrite)?;

    let mut staged = Vec::new();
    for (directory, path, filename, bytes) in [
        (base, skill_path, "SKILL.md", skill),
        (reference_dir, commands_path, "commands.md", commands),
    ] {
        let mut temporary =
            Temporary::create(directory.path(), filename).map_err(|_| InstallError::Access)?;
        temporary
            .file
            .write_all(bytes)
            .and_then(|()| temporary.file.flush())
            .and_then(|()| temporary.file.sync_all())
            .map_err(|_| InstallError::Access)?;
        staged.push((directory, path, temporary));
    }
    for (directory, path, temporary) in staged {
        directory.verify().map_err(|_| InstallError::Access)?;
        check_file(&path, overwrite)?;
        if let Err(error) = temporary.publish(&path, overwrite) {
            check_file(&path, overwrite)?;
            return Err(if error.kind() == io::ErrorKind::AlreadyExists {
                InstallError::Conflict
            } else {
                InstallError::Access
            });
        }
    }
    Ok(())
}
