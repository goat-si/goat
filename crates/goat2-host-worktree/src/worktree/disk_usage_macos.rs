//! The macOS walk for [super::measure] (P0-1). One `getattrlistbulk` call returns a batch of a
//! folder's entries with each one's name, type, device, file id, link count, allocated size and
//! APFS private size, where the portable walk makes an lstat per entry and a getattrlist per file.
//! Links are never followed (the call describes each entry itself, and a folder is opened with
//! `O_NOFOLLOW`), a folder on another device is skipped whole, and a file with more than one name
//! counts once by (device, file id). Each entry is read through its returned-attributes bitmap, so
//! an attribute the volume leaves out shifts nothing. `None` when the volume does not support the
//! call: the caller then walks the portable way.

use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{Incomplete, Limits, Links, Pacer, Usage, Walk, past};

/// Bytes read per `getattrlistbulk` call.
const BUFFER: usize = 64 * 1024;
/// `enum vtype` (<sys/vnode.h>).
const VREG: u32 = 1;
const VDIR: u32 = 2;

/// The attributes asked for each entry, packed in this order: common (returned set first, then
/// ascending bits), folder, file, then the extended common ones (`FSOPT_ATTR_CMN_EXTENDED`).
const COMMON: libc::attrgroup_t = libc::ATTR_CMN_RETURNED_ATTRS
    | libc::ATTR_CMN_NAME
    | libc::ATTR_CMN_DEVID
    | libc::ATTR_CMN_OBJTYPE
    | libc::ATTR_CMN_FILEID;
const FOLDER: libc::attrgroup_t = libc::ATTR_DIR_ALLOCSIZE;
const FILE: libc::attrgroup_t = libc::ATTR_FILE_LINKCOUNT | libc::ATTR_FILE_ALLOCSIZE;
const EXTENDED: libc::attrgroup_t = libc::ATTR_CMNEXT_PRIVATESIZE;

/// Walks `root` (on `device`) the way [super::portable_walk] does, a batch of entries per call.
pub(super) fn walk(root: &Path, device: u64, limits: &Limits) -> Option<Walk> {
    let mut walker = Walker {
        root,
        device,
        limits,
        usage: Usage { bytes: 0, files: 0 },
        links: Links::default(),
        stack: vec![root.to_path_buf()],
        buffer: vec![0u8; BUFFER],
        pacer: Pacer::new(),
    };
    while let Some(dir) = walker.stack.pop() {
        match walker.folder(&dir) {
            Ok(()) => {}
            Err(Stop::Unsupported) => return None,
            Err(Stop::Incomplete(reason)) => {
                return Some(Walk {
                    result: Err(reason),
                    entries: walker.usage.files,
                });
            }
        }
    }
    Some(Walk {
        result: Ok(walker.usage),
        entries: walker.usage.files,
    })
}

enum Stop {
    /// The volume has no `getattrlistbulk` (or refuses this request).
    Unsupported,
    Incomplete(Incomplete),
}

struct Walker<'a> {
    root: &'a Path,
    device: u64,
    limits: &'a Limits,
    usage: Usage,
    links: Links,
    stack: Vec<PathBuf>,
    buffer: Vec<u8>,
    pacer: Pacer,
}

impl Walker<'_> {
    /// Counts the entries of `dir` and queues its folders.
    fn folder(&mut self, dir: &Path) -> Result<(), Stop> {
        let unreadable = || Stop::Incomplete(Incomplete::Unreadable);
        let folder = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(dir)
            .map_err(|_| unreadable())?;
        // A folder that became a mount point since it was listed is not part of the worktree.
        if folder.metadata().map_err(|_| unreadable())?.dev() != self.device {
            return Ok(());
        }
        // SAFETY: a plain C struct of integers; all-zero is a valid value.
        let mut request: libc::attrlist = unsafe { std::mem::zeroed() };
        request.bitmapcount = libc::ATTR_BIT_MAP_COUNT;
        request.commonattr = COMMON;
        request.dirattr = FOLDER;
        request.fileattr = FILE;
        request.forkattr = EXTENDED;
        loop {
            // SAFETY: an open folder, a valid request and a buffer of the length passed.
            let count = unsafe {
                libc::getattrlistbulk(
                    folder.as_raw_fd(),
                    (&mut request as *mut libc::attrlist).cast(),
                    self.buffer.as_mut_ptr().cast(),
                    self.buffer.len(),
                    u64::from(libc::FSOPT_ATTR_CMN_EXTENDED),
                )
            };
            if count < 0 {
                let code = std::io::Error::last_os_error().raw_os_error();
                return Err(if matches!(code, Some(libc::ENOTSUP | libc::EINVAL)) {
                    Stop::Unsupported
                } else {
                    unreadable()
                });
            }
            if count == 0 {
                return Ok(());
            }
            let buffer = std::mem::take(&mut self.buffer);
            let counted = self.batch(&buffer, count.unsigned_abs() as usize, dir);
            self.buffer = buffer;
            counted?;
        }
    }

    /// The `count` entries one call packed into `buffer`, each starting with its length.
    fn batch(&mut self, buffer: &[u8], count: usize, dir: &Path) -> Result<(), Stop> {
        let mut at = 0;
        for _ in 0..count {
            let entry = buffer
                .get(at..at + 4)
                .map(|length| {
                    u32::from_ne_bytes([length[0], length[1], length[2], length[3]]) as usize
                })
                .filter(|length| *length >= 4)
                .and_then(|length| {
                    let record = buffer.get(at..at + length)?;
                    at += length;
                    Entry::parse(record)
                })
                .ok_or(Stop::Incomplete(Incomplete::Unreadable))?;
            self.visit(dir, &entry).map_err(Stop::Incomplete)?;
        }
        Ok(())
    }

    fn visit(&mut self, dir: &Path, entry: &Entry<'_>) -> Result<(), Incomplete> {
        self.usage.files += 1;
        if self.usage.files > self.limits.max_entries {
            return Err(Incomplete::TooManyEntries);
        }
        if self.usage.files.is_multiple_of(512) && past(self.root, self.limits.deadline) {
            return Err(Incomplete::OutOfTime);
        }
        self.pacer
            .tick(self.root, self.usage.files, self.limits.deadline);
        let (Some(device), Some(kind)) = (entry.device, entry.kind) else {
            return Err(Incomplete::Unreadable);
        };
        // dev_t is an i32 here; std's MetadataExt::dev widens st_dev the same way.
        let device = device as u64;
        if device != self.device {
            // Another file system mounted inside the worktree: not part of it.
            return Ok(());
        }
        if kind == VDIR {
            let name = entry
                .name
                .filter(|name| !name.is_empty() && *name != b"." && *name != b"..")
                .ok_or(Incomplete::Unreadable)?;
            self.usage.bytes = self
                .usage
                .bytes
                .saturating_add(entry.folder_size.unwrap_or(0));
            self.stack.push(dir.join(OsStr::from_bytes(name)));
            return Ok(());
        }
        if let Some(names) = entry.links.filter(|names| *names > 1)
            && let Some(id) = entry.file_id
            && !self.links.complete((device, id), u64::from(names))
        {
            return Ok(());
        }
        let bytes = if kind == VREG {
            entry.private_size.or(entry.file_size)
        } else {
            entry.file_size
        };
        self.usage.bytes = self.usage.bytes.saturating_add(bytes.unwrap_or(0));
        Ok(())
    }
}

/// One entry as `getattrlistbulk` packed it; `None` fields were not returned.
#[derive(Default)]
struct Entry<'a> {
    name: Option<&'a [u8]>,
    device: Option<i32>,
    kind: Option<u32>,
    file_id: Option<u64>,
    folder_size: Option<u64>,
    links: Option<u32>,
    file_size: Option<u64>,
    private_size: Option<u64>,
}

impl<'a> Entry<'a> {
    /// Reads `record` (one entry, from its length field to the next entry): the returned set says
    /// which attributes are present; each takes its fixed size in the order asked.
    fn parse(record: &'a [u8]) -> Option<Self> {
        let mut reader = Reader { record, at: 4 };
        // attribute_set_t: common, volume, folder, file and extended-common groups.
        let common = reader.u32()?;
        let _volume = reader.u32()?;
        let folder = reader.u32()?;
        let file = reader.u32()?;
        let extended = reader.u32()?;
        let has = |group: libc::attrgroup_t, bit: libc::attrgroup_t| group & bit != 0;
        let mut entry = Entry::default();
        if has(common, libc::ATTR_CMN_NAME) {
            // An attrreference_t: the name's offset from this field, then its length with the NUL.
            let field = reader.at;
            let offset = reader.u32()? as i32;
            let length = reader.u32()? as usize;
            let start = field.checked_add_signed(offset as isize)?;
            let name = record.get(start..start.checked_add(length)?)?;
            entry.name = name.split(|byte| *byte == 0).next();
        }
        if has(common, libc::ATTR_CMN_DEVID) {
            entry.device = Some(reader.u32()? as i32);
        }
        if has(common, libc::ATTR_CMN_OBJTYPE) {
            entry.kind = Some(reader.u32()?);
        }
        if has(common, libc::ATTR_CMN_FILEID) {
            entry.file_id = Some(reader.u64()?);
        }
        if has(folder, libc::ATTR_DIR_ALLOCSIZE) {
            entry.folder_size = u64::try_from(reader.u64()? as i64).ok();
        }
        if has(file, libc::ATTR_FILE_LINKCOUNT) {
            entry.links = Some(reader.u32()?);
        }
        if has(file, libc::ATTR_FILE_ALLOCSIZE) {
            entry.file_size = u64::try_from(reader.u64()? as i64).ok();
        }
        if has(extended, libc::ATTR_CMNEXT_PRIVATESIZE) {
            entry.private_size = u64::try_from(reader.u64()? as i64).ok();
        }
        Some(entry)
    }
}

/// Native-endian fields read in order from one entry, bounds-checked.
struct Reader<'a> {
    record: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let field = self.record.get(self.at..self.at.checked_add(N)?)?;
        self.at += N;
        field.try_into().ok()
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes::<4>().map(u32::from_ne_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes::<8>().map(u64::from_ne_bytes)
    }
}
