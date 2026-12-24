//! Which libraries a program or library names, read from the file itself: the load commands of Mach-O and the dynamic
//! section of ELF. Nothing here opens another file.
//!
//! Every size in a file is checked and bounded, and a file that is broken gives an error. One of another format names
//! nothing, because no loader takes it.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::PathBuf;

/// Most bytes of load commands or of a dynamic section. Those of large programs have some ten thousand.
const MAX_TABLE: u64 = 4 << 20;
const MAX_NAME: u64 = 4096;
/// The kernel takes more, but no real file has them. A compiled Java class starts with the same bytes and counts higher.
const MAX_PARTS: u32 = 30;
/// The processors whose programs macOS runs.
const PROCESSORS: [u32; 2] = [0x0100_0007, 0x0100_000c];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Format {
    MachO,
    Elf,
}

/// What one program or library names. A universal file holds several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Image {
    pub(super) format: Format,
    /// Libraries, and for Mach-O also the loader itself.
    pub(super) needed: Vec<PathBuf>,
    /// LC_RPATH or DT_RPATH.
    pub(super) rpaths: Vec<PathBuf>,
    /// DT_RUNPATH. None when there is none, because an empty one counts too.
    pub(super) runpaths: Option<Vec<PathBuf>>,
    /// The loader of an ELF program.
    pub(super) interpreter: Option<PathBuf>,
    /// The system can start it.
    pub(super) is_program: bool,
    /// Another program can load it. On Linux one file can be both: a library with a loader of its own, such as libcap.
    pub(super) is_library: bool,
    /// Class and processor of an ELF file. Its loader passes over a library for another one and looks further.
    pub(super) processor: (u8, u16),
    /// Folders in which dyld looks for every library of a program first, from its LC_DYLD_ENVIRONMENT.
    pub(super) first: Vec<PathBuf>,
}

impl Image {
    fn new(format: Format) -> Self {
        Self {
            format,
            needed: Vec::new(),
            rpaths: Vec::new(),
            runpaths: None,
            interpreter: None,
            is_program: false,
            is_library: true,
            processor: (0, 0),
            first: Vec::new(),
        }
    }
}

/// Everything in `file` that this system could load. Empty when it is of no format that is known here.
pub(super) fn read(file: &mut (impl Read + Seek)) -> io::Result<Vec<Image>> {
    file.seek(SeekFrom::Start(0))?;
    let mut magic = Vec::new();
    file.by_ref().take(4).read_to_end(&mut magic)?;
    match magic.as_slice() {
        [0xcf, 0xfa, 0xed, 0xfe] => Ok(macho(file, 0)?.into_iter().collect()),
        [0xca, 0xfe, 0xba, 0xbe] => universal(file, false),
        [0xca, 0xfe, 0xba, 0xbf] => universal(file, true),
        [0x7f, b'E', b'L', b'F'] => Ok(elf(file)?.into_iter().collect()),
        _ => Ok(Vec::new()),
    }
}

fn broken(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn bytes_at(file: &mut (impl Read + Seek), offset: u64, size: u64) -> io::Result<Vec<u8>> {
    if size > MAX_TABLE {
        return Err(broken("a table in the file is too large"));
    }
    let mut out = Vec::new();
    file.seek(SeekFrom::Start(offset))?;
    file.by_ref().take(size).read_to_end(&mut out)?;
    if out.len() as u64 != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(out)
}

/// Numbers in a table, by their place.
struct Table<'a>(&'a [u8]);

impl Table<'_> {
    fn part<const N: usize>(&self, at: usize) -> io::Result<[u8; N]> {
        (at.checked_add(N).and_then(|end| self.0.get(at..end)))
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| broken("a table in the file is too short"))
    }

    fn half(&self, at: usize) -> io::Result<u16> {
        self.part(at).map(u16::from_le_bytes)
    }

    fn word(&self, at: usize) -> io::Result<u32> {
        self.part(at).map(u32::from_le_bytes)
    }

    fn long(&self, at: usize) -> io::Result<u64> {
        self.part(at).map(u64::from_le_bytes)
    }

    /// The headers of universal files are written the other way round.
    fn big_word(&self, at: usize) -> io::Result<u32> {
        self.part(at).map(u32::from_be_bytes)
    }

    fn big_long(&self, at: usize) -> io::Result<u64> {
        self.part(at).map(u64::from_be_bytes)
    }
}

/// The text at the start of `bytes`, which must end in it.
fn text(bytes: &[u8]) -> io::Result<PathBuf> {
    let end = (bytes.iter().position(|byte| *byte == 0))
        .ok_or_else(|| broken("a name in the file has no end"))?;
    Ok(path_of(&bytes[..end]))
}

pub(super) fn path_of(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(bytes).into()
    }
    #[cfg(not(unix))]
    String::from_utf8_lossy(bytes).into_owned().into()
}

fn universal(file: &mut (impl Read + Seek), is_wide: bool) -> io::Result<Vec<Image>> {
    let count = Table(&bytes_at(file, 4, 4)?).big_word(0)?;
    if count > MAX_PARTS {
        return Err(broken("the file has too many parts"));
    }
    let size = if is_wide { 32 } else { 20 };
    let list = bytes_at(file, 8, u64::from(count) * size as u64)?;
    let list = Table(&list);
    let mut out = Vec::new();
    for at in (0..count as usize).map(|i| i * size) {
        if !PROCESSORS.contains(&list.big_word(at)?) {
            continue;
        }
        let offset = if is_wide {
            list.big_long(at + 8)?
        } else {
            u64::from(list.big_word(at + 8)?)
        };
        if bytes_at(file, offset, 4)? != [0xcf, 0xfa, 0xed, 0xfe] {
            return Err(broken("a part of the file is no program"));
        }
        out.extend(macho(file, offset)?);
    }
    Ok(out)
}

/// None for a processor whose programs macOS does not run.
fn macho(file: &mut (impl Read + Seek), start: u64) -> io::Result<Option<Image>> {
    const HEADER: u64 = 32;
    let header = bytes_at(file, start, HEADER)?;
    let header = Table(&header);
    if !PROCESSORS.contains(&header.word(4)?) {
        return Ok(None);
    }
    let (count, size) = (header.word(16)?, header.word(20)?);
    let after = (start.checked_add(HEADER)).ok_or_else(|| broken("a part starts too late"))?;
    let commands = bytes_at(file, after, size.into())?;
    let mut image = Image::new(Format::MachO);
    image.is_program = header.word(12)? == 2;
    image.is_library = !image.is_program;
    let mut at = 0usize;
    for _ in 0..count {
        let table = Table(&commands);
        let (kind, size) = (table.word(at)?, table.word(at + 4)? as usize);
        let end = at.checked_add(size).filter(|_| size >= 8);
        let command = (end.and_then(|end| commands.get(at..end)))
            .ok_or_else(|| broken("a load command has a wrong size"))?;
        let name = || {
            let start = Table(command).word(8)? as usize;
            let bytes = command.get(start..).filter(|_| start >= 12);
            text(bytes.ok_or_else(|| broken("a name is outside its load command"))?)
        };
        match kind {
            // LC_LOAD_DYLIB, LC_LOAD_DYLINKER, LC_LAZY_LOAD_DYLIB, and the weak, re-exported and upward ones.
            0xc | 0xe | 0x20 | 0x8000_0018 | 0x8000_001f | 0x8000_0023 => {
                image.needed.push(name()?);
            }
            0x8000_001c => image.rpaths.push(name()?),
            0x27 => {
                // A variable such as DYLD_FRAMEWORK_PATH. Those that name files do not count here for dyld.
                let variable = name()?;
                let variable = variable.as_os_str().as_encoded_bytes();
                let value = variable
                    .splitn(2, |byte| *byte == b'=')
                    .nth(1)
                    .unwrap_or_default();
                image
                    .first
                    .extend(value.split(|byte| *byte == b':').map(path_of));
            }
            _ => {}
        }
        at += size;
    }
    Ok(Some(image))
}

/// None when its numbers are written the other way round than on the systems GOAT runs on.
fn elf(file: &mut (impl Read + Seek)) -> io::Result<Option<Image>> {
    let kind = bytes_at(file, 4, 2)?;
    let is_wide = match kind[0] {
        1 => false,
        2 => true,
        _ => return Err(broken("the file is of no known class")),
    };
    if kind[1] != 1 {
        return Ok(None);
    }
    let header = bytes_at(file, 0, if is_wide { 64 } else { 52 })?;
    let header = Table(&header);
    let (segments, size, count) = if is_wide {
        (header.long(32)?, header.half(54)?, header.half(56)?)
    } else {
        (header.word(28)?.into(), header.half(42)?, header.half(44)?)
    };
    let mut image = Image::new(Format::Elf);
    image.processor = (kind[0], header.half(18)?);
    if count == 0 {
        return Ok(Some(image));
    }
    if count == u16::MAX || size != if is_wide { 56 } else { 32 } {
        return Err(broken("the list of segments is not understood"));
    }
    let list = bytes_at(file, segments, u64::from(count) * u64::from(size))?;
    let list = Table(&list);
    // Offset in the file, address and size.
    let mut loaded: Vec<[u64; 3]> = Vec::new();
    let mut dynamic = None;
    for at in (0..usize::from(count)).map(|i| i * usize::from(size)) {
        let place = if is_wide {
            [list.long(at + 8)?, list.long(at + 16)?, list.long(at + 32)?]
        } else {
            let of = |field: usize| list.word(at + field).map(u64::from);
            [of(4)?, of(8)?, of(16)?]
        };
        match list.word(at)? {
            1 => loaded.push(place),
            2 => dynamic = Some(place),
            3 => {
                let name = bytes_at(file, place[0], place[2].min(MAX_NAME))?;
                image.interpreter = Some(text(&name)?);
                image.is_program = true;
            }
            _ => {}
        }
    }
    // Only a file with a loader counts as a program and no library: one of type ET_EXEC, or one with the flag below.
    let has_loader = image.interpreter.is_some();
    image.is_library = !has_loader || header.half(16)? != 2;
    let Some([offset, _, size]) = dynamic else {
        return Ok(Some(image));
    };
    let entries = bytes_at(file, offset, size)?;
    let width = if is_wide { 8 } else { 4 };
    let mut names: Vec<(u64, u64)> = Vec::new();
    let (mut strings, mut strings_size) = (None, 0);
    for entry in entries.chunks_exact(2 * width) {
        let entry = Table(entry);
        let (tag, value) = if is_wide {
            (entry.long(0)?, entry.long(8)?)
        } else {
            (entry.word(0)?.into(), entry.word(4)?.into())
        };
        match tag {
            0 => break,
            5 => strings = Some(value),
            10 => strings_size = value,
            // DT_FLAGS_1 with DF_1_PIE. glibc does not load such a file as a library.
            0x6fff_fffb if has_loader && value & 0x0800_0000 != 0 => image.is_library = false,
            // DT_NEEDED, DT_RPATH, DT_RUNPATH, DT_DEPAUDIT, DT_AUDIT, DT_AUXILIARY and DT_FILTER.
            1 | 15 | 29 | 0x6fff_fefb | 0x6fff_fefc | 0x7fff_fffd | 0x7fff_ffff => {
                names.push((tag, value));
            }
            _ => {}
        }
    }
    if names.is_empty() {
        return Ok(Some(image));
    }
    let strings = strings.ok_or_else(|| broken("the names are missing"))?;
    let strings = (loaded.iter())
        .find_map(|[offset, address, size]| {
            let inside = strings.checked_sub(*address)?;
            (inside < *size).then(|| offset.checked_add(inside))?
        })
        .ok_or_else(|| broken("the names are not in the file"))?;
    for (tag, value) in names {
        let left = strings_size.checked_sub(value).filter(|left| *left > 0);
        let place = strings.checked_add(value);
        let (Some(left), Some(place)) = (left, place) else {
            return Err(broken("a name is outside the names"));
        };
        let name = text(&bytes_at(file, place, left.min(MAX_NAME))?)?;
        let all = || {
            name.as_os_str()
                .as_encoded_bytes()
                .split(|byte| *byte == b':')
        };
        // An empty list is no list, and an empty name in one is the working folder.
        let folders = || match name.as_os_str().is_empty() {
            true => Vec::new(),
            false => all().map(path_of).collect::<Vec<_>>(),
        };
        match tag {
            15 => image.rpaths = folders(),
            29 => image.runpaths = Some(folders()),
            // The lists of audit libraries.
            0x6fff_fefb | 0x6fff_fefc => {
                let names = all().filter(|name| !name.is_empty());
                image.needed.extend(names.map(path_of));
            }
            _ => image.needed.push(name),
        }
    }
    Ok(Some(image))
}
