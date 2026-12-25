//! The cache in which glibc finds libraries by their name, /etc/ld.so.cache.
//!
//! `ldconfig` writes it from the folders that the administrator listed and those of the system. A listed folder comes
//! first, and it can belong to a user. So the file that a name leads to is known only from the cache.
//!
//! Every number in it is checked. A cache that is not understood is an error, because then nobody knows what is loaded.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use super::libraries::FileState;

/// Largest cache that is read. Large systems have some hundred thousand bytes.
const MAX_CACHE: u64 = 32 << 20;
/// The start of the older form, which can lie before the current one.
const OLD: &[u8] = b"ld.so-1.7.0";
const CURRENT: &[u8] = b"glibc-ld.so.cache1.1";

/// Which files each name leads to, for all processors.
#[derive(Debug, Default)]
pub(super) struct Cached {
    names: HashMap<OsString, Vec<PathBuf>>,
    /// The folders of all those files.
    pub(super) folders: BTreeSet<PathBuf>,
}

impl Cached {
    pub(super) fn named(&self, name: &Path) -> &[PathBuf] {
        let found = self.names.get(name.as_os_str());
        found.map_or(&[], Vec::as_slice)
    }
}

/// The cache of a system, if it has one. It is read again when the file is another one.
#[derive(Debug, Default)]
pub(super) struct Cache {
    file: Option<PathBuf>,
    known: Mutex<Option<(FileState, Arc<Cached>)>>,
}

impl Cache {
    pub(super) fn at(file: impl Into<PathBuf>) -> Self {
        Self {
            file: Some(file.into()),
            known: Mutex::default(),
        }
    }

    pub(super) fn read(&self) -> io::Result<Arc<Cached>> {
        let Some(path) = &self.file else {
            return Ok(Arc::default());
        };
        let mut file = match std::fs::File::open(path) {
            Ok(file) => file,
            // As with musl.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Arc::default()),
            Err(error) => return Err(error),
        };
        let state = FileState::of(&file.metadata()?);
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let (Some(state), Some((of, cached))) = (state, &*known)
            && *of == state
        {
            return Ok(cached.clone());
        }
        let mut bytes = Vec::new();
        file.by_ref().take(MAX_CACHE + 1).read_to_end(&mut bytes)?;
        let cached = Arc::new(parse(&bytes).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "the cache is not understood")
        })?);
        // ldconfig puts a new file in its place.
        *known = (state.filter(FileState::is_settled)).map(|state| (state, cached.clone()));
        Ok(cached)
    }
}

/// None when it is cut off, too large or of an unknown form.
fn parse(bytes: &[u8]) -> Option<Cached> {
    const HEADER: usize = 48;
    const ENTRY: usize = 24;
    if bytes.len() as u64 > MAX_CACHE {
        return None;
    }
    let word = |bytes: &[u8], at: usize| -> Option<usize> {
        let word = bytes.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_le_bytes(word.try_into().ok()?)).ok()
    };
    let start = if bytes.starts_with(OLD) {
        let entries = word(bytes, 12)?.checked_mul(12)?;
        entries.checked_add(16)?.checked_next_multiple_of(8)?
    } else {
        0
    };
    // Its texts are named by their distance from here.
    let bytes = bytes.get(start..)?;
    if !bytes.starts_with(CURRENT) {
        return None;
    }
    let count = word(bytes, CURRENT.len())?;
    let entries = bytes.get(HEADER..HEADER.checked_add(count.checked_mul(ENTRY)?)?)?;
    let text = |at: usize| -> Option<PathBuf> {
        let rest = bytes.get(at..)?;
        let end = rest.iter().position(|byte| *byte == 0)?;
        Some(super::binary::path_of(&rest[..end]))
    };
    let mut out = Cached::default();
    for entry in entries.chunks_exact(ENTRY) {
        let (name, path) = (text(word(entry, 4)?)?, text(word(entry, 8)?)?);
        if let Some(folder) = path.parent()
            && !out.folders.contains(folder)
        {
            out.folders.insert(folder.to_path_buf());
        }
        let paths = out.names.entry(name.into_os_string()).or_default();
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    Some(out)
}

#[cfg(all(test, unix))]
#[path = "loader_cache_tests.rs"]
pub(super) mod tests;
