//! Which files a message carries, and opening one that lies under the thread's folder.

use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::ChatAttachment;

use super::{DocumentFormat, MAX_INPUT_BYTES};

/// Most files one message's text names.
const MAX_NAMED: usize = 16;
/// Longest path taken from a message.
const MAX_PATH_BYTES: usize = 1024;

/// A file a message carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::search) struct DocumentRef {
    /// Where the bytes are: `blob:<size>:<path in the thread folder>` or `file:<path as written>`.
    pub(in crate::search) source: String,
    /// The name search results show.
    pub(in crate::search) name: String,
    pub(in crate::search) format: DocumentFormat,
}

pub(super) const BLOB: &str = "blob:";
pub(super) const FILE: &str = "file:";

/// The attached documents whose bytes the thread holds.
pub(in crate::search) fn attached(attachments: &[ChatAttachment]) -> Vec<DocumentRef> {
    attachments
        .iter()
        .filter_map(|attachment| {
            let format = DocumentFormat::of(&attachment.name, &attachment.mime_type)?;
            let blob = attachment.blob.as_ref()?;
            Some(DocumentRef {
                source: format!("{BLOB}{}:{}", blob.size_bytes, blob.path),
                name: shown_name(&attachment.name),
                format,
            })
        })
        .collect()
}

/// The documents a message's text names: `[label](path)`, ``path``, quoted, `@path` or bare.
pub(in crate::search) fn named(text: &str) -> Vec<DocumentRef> {
    let mut found: Vec<DocumentRef> = Vec::new();
    for line in text.lines() {
        let mut from = 0;
        while let Some((end, format)) = next_extension(line, from) {
            from = end;
            if let Some(path) = path_ending_at(line, end) {
                let source = format!("{FILE}{path}");
                if !found.iter().any(|d| d.source == source) {
                    found.push(DocumentRef {
                        source,
                        name: shown_name(&path),
                        format,
                    });
                }
            }
            if found.len() >= MAX_NAMED {
                return found;
            }
        }
    }
    found
}

/// The end of the next `.pdf` / `.docx` / `.xlsx` / `.pptx` that ends a word.
fn next_extension(line: &str, mut from: usize) -> Option<(usize, DocumentFormat)> {
    loop {
        let dot = from + line[from..].find('.')?;
        from = dot + 1;
        let rest = &line[from..];
        let len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        // `a.docx.bak` is not a document.
        let mut after = rest[len..].chars();
        let goes_on =
            after.next() == Some('.') && after.next().is_some_and(|c| c.is_ascii_alphanumeric());
        if let Some(format) = DocumentFormat::parse(&rest[..len])
            && !goes_on
        {
            return Some((from + len, format));
        }
    }
}

/// The path that ends at byte `end` of `line`: from the opening mark when a closing one follows (such
/// a path may hold spaces), else from the last space or opening mark before it.
fn path_ending_at(line: &str, end: usize) -> Option<String> {
    // No further back than the longest path: a long line can end many paths.
    let floor = line.floor_char_boundary(end.saturating_sub(MAX_PATH_BYTES));
    let before = &line[floor..end];
    let link = line[end..].starts_with(')');
    let open = match line[end..].chars().next() {
        Some(')') => before.rfind("](").map(|at| at + 2),
        Some(c @ ('`' | '"' | '\'')) => before.rfind(c).map(|at| at + 1),
        Some('>') => before.rfind('<').map(|at| at + 1),
        _ => None,
    };
    let start = open.or_else(|| {
        before
            .char_indices()
            .rev()
            .find(|(_, c)| {
                c.is_whitespace() || matches!(c, '(' | '[' | '<' | '`' | '"' | '\'' | '=')
            })
            .map(|(at, c)| at + c.len_utf8())
            // The start of the line, unless the path goes on before the part looked at.
            .or((floor == 0).then_some(0))
    })?;
    let raw = before[start..].trim().trim_start_matches(['@', '<']);
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    if raw.is_empty() || raw.len() > MAX_PATH_BYTES || raw.contains("://") {
        return None;
    }
    let path = if link {
        percent_decoded(raw)
    } else {
        raw.to_owned()
    };
    // A name of nothing but the extension is no file.
    (!shown_name(&path).starts_with('.') && !path.contains('\0')).then_some(path)
}

fn percent_decoded(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        let mut ahead = bytes.clone();
        let code = (b == b'%')
            .then(|| {
                let high = char::from(ahead.next()?).to_digit(16)?;
                let low = char::from(ahead.next()?).to_digit(16)?;
                u8::try_from(high * 16 + low).ok()
            })
            .flatten();
        match code {
            Some(code) => {
                out.push(code);
                bytes = ahead;
            }
            None => out.push(b),
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The last part of a path, without control characters, at most 120 characters.
fn shown_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .chars()
        .filter(|c| !c.is_control())
        .take(120)
        .collect()
}

/// Opens the file `named` in a message under `root` for reading.
///
/// The real path of the file must lie inside the real path of `root`, so a link that leads out of
/// the project is refused. The real path is then opened so that no link is followed on the way:
/// one put there after the check is refused too. A path that by its own text leads elsewhere, such as
/// a network path, is refused before the file system sees it. A thread that runs in the `home` folder, or in one
/// that holds it, has no project: a message there could name any private file.
pub(super) fn open_inside(root: &Path, named: &str, home: Option<&Path>) -> io::Result<File> {
    let refused = |why: &str| io::Error::new(io::ErrorKind::PermissionDenied, why.to_owned());
    if root.as_os_str().is_empty() || !root.is_absolute() {
        return Err(refused("the thread has no folder"));
    }
    let written = root;
    let root = root.canonicalize()?;
    let home = home.and_then(|home| home.canonicalize().ok());
    if root.parent().is_none() || home.is_some_and(|home| home.starts_with(&root)) {
        return Err(refused("the thread's folder is no project folder"));
    }
    let named = Path::new(named);
    let relative = if named.is_absolute() {
        named
            .strip_prefix(written)
            .or_else(|_| named.strip_prefix(&root))
            .map_err(|_| refused("the path is outside the thread's folder"))?
    } else {
        named
    };
    if !stays_inside(relative) {
        return Err(refused("the path leads out of the thread's folder"));
    }
    let real = root.join(relative).canonicalize()?;
    let inside: PathBuf = real
        .strip_prefix(&root)
        .map_err(|_| refused("the file is outside the thread's folder"))?
        .to_owned();
    if !inside
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(refused("not a path inside the thread's folder"));
    }
    let file = open_without_links(&root, &inside)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(refused("not a regular file"));
    }
    if meta.len() > MAX_INPUT_BYTES as u64 {
        return Err(refused("the file is too large"));
    }
    Ok(file)
}

/// Whether a relative path never climbs above its start. A path with a drive, a server or a root of its
/// own does not start there at all.
fn stays_inside(relative: &Path) -> bool {
    let mut depth = 0usize;
    relative.components().all(|part| match part {
        Component::Normal(_) => {
            depth += 1;
            true
        }
        Component::CurDir => true,
        Component::ParentDir => {
            let inside = depth > 0;
            depth = depth.saturating_sub(1);
            inside
        }
        Component::RootDir | Component::Prefix(_) => false,
    })
}

/// Opens each folder on the way from its parent's descriptor, following no link.
#[cfg(unix)]
fn open_without_links(root: &Path, inside: &Path) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;

    let mut at = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    let mut parts = inside.iter().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_bytes())?;
        // Non-blocking, so a named pipe is opened (and then refused) without waiting for a writer.
        let kind = if parts.peek().is_some() {
            libc::O_DIRECTORY
        } else {
            libc::O_NONBLOCK
        };
        // SAFETY: a live descriptor and a NUL-terminated name.
        let fd = unsafe {
            libc::openat(
                at.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | kind,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat answered a new descriptor that nothing else owns.
        at = unsafe { File::from_raw_fd(fd) };
    }
    Ok(at)
}

/// Opens the real path itself (a link in its last part is not followed), then checks that the opened
/// file is the one at that path, so a folder swapped for a link meanwhile is refused.
#[cfg(windows)]
fn open_without_links(root: &Path, inside: &Path) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

    let path = root.join(inside);
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)?;
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || opened_path(&file)? != path
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the path became a link",
        ));
    }
    Ok(file)
}

/// The real path of an open file, in the form `canonicalize` answers.
#[cfg(windows)]
fn opened_path(file: &File) -> io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }
    let handle = file.as_raw_handle();
    // SAFETY: the file handle is held throughout both calls; a null buffer asks for the length.
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
    if needed == 0 || needed > 32_768 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: `buffer` holds the reported number of UTF-16 units.
    let written = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), needed, 0) };
    if written == 0 || written >= needed {
        return Err(io::Error::last_os_error());
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..written as usize]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(text: &str) -> Vec<String> {
        named(text)
            .into_iter()
            .map(|d| d.source[FILE.len()..].to_owned())
            .collect()
    }

    #[test]
    fn paths_are_taken_from_links_marks_mentions_and_words() {
        assert_eq!(
            paths("See [the plan](docs/Q3%20plan.docx) and `out/my deck.pptx`, @a/b.xlsx."),
            ["docs/Q3 plan.docx", "out/my deck.pptx", "a/b.xlsx"]
        );
        assert_eq!(paths("보고서.PDF 를 읽어줘"), ["보고서.PDF"]);
        assert_eq!(paths("a.pdf a.pdf (b.pdf)"), ["a.pdf", "b.pdf"]);
        assert!(paths("https://x.test/a.pdf file.pdfx .docx a.docx.bak").is_empty());
        let many: String = (0..40).map(|i| format!("f{i}.pdf ")).collect();
        assert_eq!(paths(&many).len(), MAX_NAMED);
    }

    #[test]
    fn a_file_inside_the_folder_opens() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/a.pdf"), b"x").unwrap();
        assert!(open_inside(dir.path(), "docs/a.pdf", None).is_ok());
        assert!(open_inside(dir.path(), "docs/../docs/a.pdf", None).is_ok());
        let absolute = dir.path().join("docs/a.pdf");
        assert!(open_inside(dir.path(), absolute.to_str().unwrap(), None).is_ok());
        assert!(open_inside(dir.path(), "docs", None).is_err());
        let project = dir.path().join("docs");
        assert!(open_inside(&project, "a.pdf", Some(dir.path())).is_ok());
        assert!(open_inside(dir.path(), "docs/a.pdf", Some(dir.path())).is_err());
        assert!(open_inside(dir.path(), "docs/a.pdf", Some(&project)).is_err());
        assert!(open_inside(Path::new(""), "docs/a.pdf", None).is_err());
    }

    #[test]
    fn a_path_is_judged_by_its_text_first() {
        for inside in ["a.pdf", "./docs/a.pdf", "docs/../a.pdf"] {
            assert!(stays_inside(Path::new(inside)), "{inside}");
        }
        for outside in ["../a.pdf", "docs/../../root/a.pdf", "/etc/a.pdf"] {
            assert!(!stays_inside(Path::new(outside)), "{outside}");
        }
        #[cfg(windows)]
        for outside in [
            r"\\server\share\a.pdf",
            "//server/share/a.pdf",
            r"\\?\C:\a.pdf",
            r"C:a.pdf",
            r"\a.pdf",
        ] {
            assert!(!stays_inside(Path::new(outside)), "{outside}");
        }
    }

    #[test]
    fn a_long_line_of_names_is_read_quickly() {
        // Each end is looked at and none is a file, so the limit on names does not end the scan.
        let line = format!("http://{}", "x.pdf)".repeat(50_000));
        let started = std::time::Instant::now();
        assert!(named(&line).is_empty());
        // discipline-allow: test-wall-clock a bound far above linear time and far below quadratic
        assert!(started.elapsed() < std::time::Duration::from_secs(20));
    }

    #[cfg(unix)]
    #[test]
    fn nothing_outside_the_folder_opens() {
        use std::os::unix::fs::symlink;
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("s.pdf"), b"secret").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        symlink(outside.path().join("s.pdf"), root.join("file.pdf")).unwrap();
        symlink(outside.path(), root.join("folder")).unwrap();
        std::fs::write(root.join("real.pdf"), b"x").unwrap();
        symlink("real.pdf", root.join("inner.pdf")).unwrap();

        for bad in [
            "file.pdf",
            "folder/s.pdf",
            "../project/real.pdf",
            "../s.pdf",
        ] {
            assert!(open_inside(&root, bad, None).is_err(), "{bad}");
        }
        let absolute = outside.path().join("s.pdf");
        assert!(open_inside(&root, absolute.to_str().unwrap(), None).is_err());
        assert!(
            open_inside(&root, "inner.pdf", None).is_ok(),
            "a link inside stays usable"
        );

        // A link swapped in after the check: the walk itself refuses it.
        let root = root.canonicalize().unwrap();
        assert!(open_without_links(&root, Path::new("file.pdf")).is_err());
        assert!(open_without_links(&root, Path::new("folder/s.pdf")).is_err());
        assert!(open_without_links(&root, Path::new("real.pdf")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_named_pipe_is_refused_without_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("p.pdf");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(open_inside(dir.path(), "p.pdf", None).is_err());
    }
}
