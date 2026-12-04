//! Write fake executables without leaving a writable destination fd in a forked test process.
use std::{io, path::Path};

pub fn write_script(path: impl AsRef<Path>, body: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    let source = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    std::fs::write(source.path(), body)?;
    let permissions = std::fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    match std::fs::remove_file(path) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let status = std::process::Command::new("cp")
        .arg(source.path())
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("copying test executable failed"));
    }
    if let Some(permissions) = permissions {
        std::fs::set_permissions(path, permissions)?;
    }
    Ok(())
}
