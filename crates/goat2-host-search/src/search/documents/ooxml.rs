//! Text of DOCX, XLSX and PPTX files: the zip container and the few parts that hold text.

use std::io::{self, BufReader, Cursor, Read};

use zip::ZipArchive;

use super::xml::{self, Event};
use super::{DocumentFormat, Extracted, ReadError, TextSink};

/// Entries in the zip directory.
pub(super) const MAX_ENTRIES: usize = 10_000;
/// Unpacked bytes of one part, and of all parts read from one file.
pub(super) const MAX_PART_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const MAX_UNPACKED_BYTES: u64 = 64 * 1024 * 1024;
/// A part past this size may unpack to at most [MAX_RATIO] times its packed size.
pub(super) const RATIO_FREE_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_RATIO: u64 = 200;
pub(super) const MAX_SHEETS: usize = 256;
pub(super) const MAX_CELLS: usize = 200_000;
pub(super) const MAX_SLIDES: usize = 1_000;
const MAX_SHARED_STRINGS: usize = 1_000_000;

/// The header of every entry in a zip's central directory.
const DIRECTORY_ENTRY: &[u8] = b"PK\x01\x02";
/// An Office file with a password is a compound file that wraps the encrypted zip.
const COMPOUND_FILE: &[u8] = &[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

pub(super) fn extract(bytes: &[u8], format: DocumentFormat) -> Result<Extracted, ReadError> {
    if bytes.starts_with(COMPOUND_FILE) {
        return Err(ReadError::Encrypted);
    }
    // The zip reader builds a record per directory entry before it answers a count, so the
    // headers are counted first.
    let mut entries = 0usize;
    let mut at = 0usize;
    while let Some(next) = find(&bytes[at..], DIRECTORY_ENTRY) {
        entries += 1;
        if entries > MAX_ENTRIES {
            return Err(ReadError::Limit("too many zip entries"));
        }
        at += next + DIRECTORY_ENTRY.len();
    }
    let archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| ReadError::Malformed("not a readable zip file"))?;
    let mut package = Package {
        archive,
        unpacked: 0,
    };
    let mut sink = TextSink::default();
    match format {
        DocumentFormat::Docx => docx(&mut package, &mut sink)?,
        DocumentFormat::Xlsx => xlsx(&mut package, &mut sink)?,
        DocumentFormat::Pptx => pptx(&mut package, &mut sink)?,
        DocumentFormat::Pdf => return Err(ReadError::Malformed("not an Office file")),
    }
    Ok(sink.finish())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    unpacked: u64,
}

impl Package<'_> {
    /// Part names that start with `prefix`, hold only digits, then end with `.xml`, in number order.
    fn numbered(&self, prefix: &str) -> Vec<String> {
        let mut parts: Vec<(u64, String)> = self
            .archive
            .file_names()
            .filter_map(|name| {
                let name = name.ok()?;
                let digits = name.strip_prefix(prefix)?.strip_suffix(".xml")?;
                let number = if digits.is_empty() {
                    0
                } else {
                    digits.parse().ok()?
                };
                Some((number, name.into_owned()))
            })
            .collect();
        parts.sort();
        parts.into_iter().map(|(_, name)| name).collect()
    }

    /// Reads the events of one part; a part that is not there is skipped. `each` answers false to
    /// stop early.
    fn read(
        &mut self,
        name: &str,
        mut each: impl FnMut(Event) -> Result<bool, ReadError>,
    ) -> Result<(), ReadError> {
        let part = match self.archive.by_name(name) {
            Ok(part) => part,
            Err(zip::result::ZipError::FileNotFound) => return Ok(()),
            Err(zip::result::ZipError::UnsupportedArchive(why))
                if why == zip::result::ZipError::PASSWORD_REQUIRED =>
            {
                return Err(ReadError::Encrypted);
            }
            Err(_) => return Err(ReadError::Malformed("a zip entry cannot be read")),
        };
        let packed = part.compressed_size();
        let mut reader = xml::Reader::new(BufReader::with_capacity(
            32 * 1024,
            Metered {
                inner: part,
                packed,
                read: 0,
                total: &mut self.unpacked,
            },
        ));
        while let Some(event) = reader.next()? {
            if !each(event)? {
                break;
            }
        }
        Ok(())
    }
}

/// Counts unpacked bytes as they come out and stops at the limits, whatever sizes the zip states.
struct Metered<'a, R> {
    inner: R,
    packed: u64,
    read: u64,
    total: &'a mut u64,
}

impl<R: Read> Read for Metered<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        *self.total += n as u64;
        let refused = if self.read > MAX_PART_BYTES {
            Some("a part is too large unpacked")
        } else if *self.total > MAX_UNPACKED_BYTES {
            Some("the file is too large unpacked")
        } else if self.read > RATIO_FREE_BYTES && self.read / self.packed.max(1) >= MAX_RATIO {
            Some("a part unpacks to too many times its size")
        } else {
            None
        };
        match refused {
            Some(why) => Err(io::Error::other(ReadError::Limit(why))),
            None => Ok(n),
        }
    }
}

/// Paragraph text of a DOCX or PPTX part: `t` elements, tabs, breaks and paragraph ends.
fn paragraphs(package: &mut Package<'_>, part: &str, sink: &mut TextSink) -> Result<(), ReadError> {
    let mut in_text = false;
    let mut skip = Skip::new("Fallback");
    package.read(part, |event| {
        if skip.skips(&event) {
            return Ok(true);
        }
        match event {
            Event::Start { name, empty, .. } => match name.as_str() {
                "t" => in_text = !empty,
                "tab" => sink.push("\t"),
                "br" | "cr" => sink.push("\n"),
                _ => {}
            },
            Event::End(name) => match name.as_str() {
                "t" => in_text = false,
                "p" => sink.push("\n"),
                _ => {}
            },
            Event::Text(text) => {
                if in_text {
                    sink.push(&text);
                }
            }
        }
        Ok(!sink.full())
    })
}

/// Leaves out everything inside an element: the older copy of a drawing, or reading aids that
/// repeat a cell.
struct Skip {
    name: &'static str,
    depth: usize,
}

impl Skip {
    fn new(name: &'static str) -> Self {
        Self { name, depth: 0 }
    }

    fn skips(&mut self, event: &Event) -> bool {
        match event {
            Event::Start { name, empty, .. } if name == self.name => {
                if !empty {
                    self.depth += 1;
                }
                true
            }
            Event::End(name) if name == self.name => {
                self.depth = self.depth.saturating_sub(1);
                true
            }
            _ => self.depth > 0,
        }
    }
}

fn docx(package: &mut Package<'_>, sink: &mut TextSink) -> Result<(), ReadError> {
    let mut parts = vec!["word/document.xml".to_owned()];
    parts.extend(package.numbered("word/header"));
    parts.extend(package.numbered("word/footer"));
    for part in ["footnotes", "endnotes", "comments"] {
        parts.push(format!("word/{part}.xml"));
    }
    for part in parts {
        if sink.full() {
            break;
        }
        paragraphs(package, &part, sink)?;
        sink.push("\n");
    }
    Ok(())
}

fn pptx(package: &mut Package<'_>, sink: &mut TextSink) -> Result<(), ReadError> {
    let mut parts = package.numbered("ppt/slides/slide");
    parts.extend(package.numbered("ppt/notesSlides/notesSlide"));
    if parts.len() > MAX_SLIDES {
        parts.truncate(MAX_SLIDES);
        sink.cut();
    }
    for part in parts {
        if sink.full() {
            break;
        }
        paragraphs(package, &part, sink)?;
        sink.push("\n");
    }
    Ok(())
}

/// The shared strings of a workbook, in one buffer.
#[derive(Default)]
struct SharedStrings {
    text: String,
    ends: Vec<u32>,
}

impl SharedStrings {
    fn get(&self, index: usize) -> Option<&str> {
        let end = *self.ends.get(index)? as usize;
        let start = match index.checked_sub(1) {
            Some(before) => *self.ends.get(before)? as usize,
            None => 0,
        };
        self.text.get(start..end)
    }
}

fn shared_strings(package: &mut Package<'_>) -> Result<SharedStrings, ReadError> {
    let mut strings = SharedStrings::default();
    let mut in_text = false;
    let mut skip = Skip::new("rPh");
    package.read("xl/sharedStrings.xml", |event| {
        if skip.skips(&event) {
            return Ok(true);
        }
        let ended = match event {
            Event::Start { name, empty, .. } => {
                in_text = name == "t" && !empty;
                name == "si" && empty
            }
            Event::End(name) => {
                in_text = false;
                name == "si"
            }
            Event::Text(text) => {
                if in_text {
                    strings.text.push_str(&text);
                }
                false
            }
        };
        if ended {
            if strings.ends.len() >= MAX_SHARED_STRINGS {
                return Err(ReadError::Limit("too many shared strings"));
            }
            // A part is at most 32 MiB, and unescaping only shortens it.
            strings.ends.push(strings.text.len() as u32);
        }
        Ok(true)
    })?;
    Ok(strings)
}

fn xlsx(package: &mut Package<'_>, sink: &mut TextSink) -> Result<(), ReadError> {
    let mut names: Vec<String> = Vec::new();
    package.read("xl/workbook.xml", |event| {
        if let Event::Start {
            name, attributes, ..
        } = event
            && name == "sheet"
            && let Some(sheet) = xml::attribute(&attributes, "name")
        {
            names.push(sheet);
        }
        Ok(names.len() < MAX_SHEETS)
    })?;
    for name in &names {
        sink.push(name);
        sink.push("\n");
    }
    let strings = shared_strings(package)?;
    let mut sheets = package.numbered("xl/worksheets/sheet");
    if sheets.len() > MAX_SHEETS {
        sheets.truncate(MAX_SHEETS);
        sink.cut();
    }
    let mut cells = 0usize;
    for sheet in sheets {
        if sink.full() || cells >= MAX_CELLS {
            break;
        }
        read_sheet(package, &sheet, &strings, &mut cells, sink)?;
        sink.push("\n");
    }
    Ok(())
}

fn read_sheet(
    package: &mut Package<'_>,
    part: &str,
    strings: &SharedStrings,
    cells: &mut usize,
    sink: &mut TextSink,
) -> Result<(), ReadError> {
    let mut shared = false;
    let mut in_value = false;
    let mut value = String::new();
    let mut skip = Skip::new("rPh");
    package.read(part, |event| {
        if skip.skips(&event) {
            return Ok(true);
        }
        match event {
            Event::Start {
                name,
                attributes,
                empty,
            } => match name.as_str() {
                "c" if !empty => {
                    *cells += 1;
                    if *cells > MAX_CELLS {
                        sink.cut();
                        return Ok(false);
                    }
                    shared = xml::attribute(&attributes, "t").as_deref() == Some("s");
                    value.clear();
                }
                // The shown value, or text kept in the cell itself; a formula (`f`) is neither.
                "v" | "t" => in_value = !empty,
                _ => {}
            },
            Event::End(name) => match name.as_str() {
                "v" | "t" => in_value = false,
                "c" => {
                    let text = if shared {
                        value.trim().parse().ok().and_then(|i| strings.get(i))
                    } else {
                        Some(value.as_str())
                    };
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        sink.push(text);
                        sink.push("\t");
                    }
                }
                "row" => sink.push("\n"),
                _ => {}
            },
            Event::Text(text) => {
                if in_value {
                    value.push_str(&text);
                    if value.len() > super::MAX_TEXT_BYTES {
                        return Err(ReadError::Limit("a cell is too long"));
                    }
                }
            }
        }
        Ok(!sink.full())
    })
}
