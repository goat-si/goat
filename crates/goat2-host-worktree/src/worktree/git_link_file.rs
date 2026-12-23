//! Reading the small files that name a git folder: `.git` of a linked worktree and `commondir`.

use std::io::{Error, ErrorKind, Read, Result};
use std::path::Path;

/// Far above the longest path such a file can name.
const MAX_BYTES: u64 = 64 * 1024;

/// The text of a `.git` or `commondir` file. The repository's owner decides what is there, so only a
/// regular file of a sane size is read: opening a named pipe would wait for a writer.
pub(crate) fn read(path: &Path) -> Result<String> {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::new(ErrorKind::InvalidData, "not a regular file"));
    }
    let mut text = String::new();
    file.take(MAX_BYTES + 1).read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(Error::new(ErrorKind::InvalidData, "too large"));
    }
    Ok(text)
}
