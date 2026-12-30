//! Images a tool row carries from files an engine names (lane ENG-MEDIA, owner 2026-12-08).
//!
//! Some agents leave only a file's location in a tool result: a read of a workspace image, an
//! image saved in the agent's own folder (Antigravity's brain folder, goat2-engine-acp
//! `agents/antigravity_media.rs`). A driver reads such a file with [read_image_below] and appends
//! the image block a Codex `view_image` row carries (`{"type": "image", "mimeType", "data"}`,
//! goat2-engine-codex `detail::load_raster_image_block`) with [append_tool_images]; the host keeps it
//! as a thread blob (goat2-host-core `core/tool_images.rs`) and web and mobile draw it in the row.
//!
//! The read follows the host's thread media rules (goat2-host-assets `assets/thread_media.rs`):
//! - only names below a root the driver chose (the thread's workspace or the session's own engine
//!   folder), each a plain name ([is_plain_name]: no `.`, `..`, separator, drive, stream, `%`,
//!   control character or `.git`), the last one ending in an image extension;
//! - every folder opened from `/` one name at a time with `O_NOFOLLOW` along the canonical root,
//!   the file checked with `fstatat(AT_SYMLINK_NOFOLLOW)`, opened `O_NOFOLLOW | O_NONBLOCK` and
//!   checked again (same device and inode, a regular file with one link, at most the limit);
//! - the bytes must sniff as the PNG, JPEG, GIF or WebP the extension names.
//!
//! Windows has no `openat`, so nothing is read there (as the host's thread media).

use std::io;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::TurnItemBody;
use serde_json::{Value, json};

/// Largest image read (the Codex `view_image` and host tool image bound).
pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// Most images one tool row carries (the host's `MAX_TOOL_OUTPUT_IMAGES_PER_ITEM`).
pub const MAX_IMAGES: usize = 8;
/// Most image bytes one tool row carries (the host's `MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES`).
pub const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// Longest base64 text kept for one inline image (the host's bound, a little whitespace allowed).
pub const MAX_BASE64_CHARS: usize = (MAX_IMAGE_BYTES as usize).div_ceil(3) * 4;
/// Longest name below a root, and the most names.
const MAX_NAME_BYTES: usize = 255;
const MAX_PARTS: usize = 32;

/// The four raster types tool images may be, by their first bytes.
pub fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// The raster type a file name's extension names, if it is one of the four.
pub fn image_mime_for_name(name: &str) -> Option<&'static str> {
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    match extension.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// One of the four raster types, written any case (`image/jpg` as `image/jpeg`).
pub fn raster_mime(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("image/png"),
        "image/jpeg" | "image/jpg" => Some("image/jpeg"),
        "image/gif" => Some("image/gif"),
        "image/webp" => Some("image/webp"),
        _ => None,
    }
}

/// Standard base64 with padding (RFC 4648).
pub fn encode_base64_standard(bytes: &[u8]) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)
}

/// The bytes of the regular file at `path`, at most `max_bytes` of them. A link at the last name, a
/// folder, a FIFO, a socket or a device is refused before it is opened, and the opened file is
/// checked again, so one swapped in meanwhile is neither followed nor waited for. A larger file is
/// [io::ErrorKind::FileTooLarge] and is never read whole.
pub fn read_regular_capped_no_follow(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    use std::io::Read as _;
    let check = |meta: &std::fs::Metadata| {
        if !meta.is_file() || crate::private_fs::is_link_or_reparse_point(meta) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        if meta.len() > max_bytes {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(())
    };
    let named = std::fs::symlink_metadata(path)?;
    check(&named)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY,
    );
    // FILE_FLAG_OPEN_REPARSE_POINT: a link is opened itself, and refused below.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0020_0000);
    let file = options.open(path)?;
    let opened = file.metadata()?;
    check(&opened)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if (named.dev(), named.ino()) != (opened.dev(), opened.ino()) {
            return Err(io::Error::other("the file changed while it was opened"));
        }
    }
    let mut bytes = Vec::with_capacity(usize::try_from(opened.len()).unwrap_or_default());
    // It can grow while it is read.
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// The Codex `view_image` block for `bytes` of type `mime`.
pub fn image_block(mime: &str, bytes: &[u8]) -> Value {
    json!({
        "type": "image",
        "mimeType": mime,
        "data": encode_base64_standard(bytes),
    })
}

/// An inline image a tool result already carries, as the Codex block: an MCP block
/// (`{"type": "image", "mimeType", "data"}`) or an Anthropic one (`{"type": "image", "source":
/// {"type": "base64", "media_type", "data"}}`) of a raster type, its base64 within
/// [MAX_BASE64_CHARS]. The host decodes, sniffs and bounds it again.
pub fn inline_image_block(block: &Value) -> Option<Value> {
    if block.get("type").and_then(Value::as_str) != Some("image") {
        return None;
    }
    let (mime, data) = match block.get("source") {
        Some(source) => {
            if source.get("type").and_then(Value::as_str) != Some("base64") {
                return None;
            }
            (
                source.get("media_type").and_then(Value::as_str)?,
                source.get("data").and_then(Value::as_str)?,
            )
        }
        None => (
            block.get("mimeType").and_then(Value::as_str)?,
            block.get("data").and_then(Value::as_str)?,
        ),
    };
    let mime = raster_mime(mime)?;
    if data.is_empty() || data.len() > MAX_BASE64_CHARS {
        return None;
    }
    Some(json!({"type": "image", "mimeType": mime, "data": data}))
}

/// Whether `value` (a tool output: a block list, an MCP result with a `content` list, or one
/// block) already holds an inline image block.
pub fn has_inline_images(value: &Value) -> bool {
    match value {
        Value::Array(blocks) => blocks.iter().any(|b| inline_image_block(b).is_some()),
        Value::Object(map) => match map.get("content") {
            Some(Value::Array(blocks)) => blocks.iter().any(|b| inline_image_block(b).is_some()),
            _ => inline_image_block(value).is_some(),
        },
        _ => false,
    }
}

/// A name a read may walk: not empty, `.` or `..`, at most [MAX_NAME_BYTES], without a separator,
/// drive or stream mark (`:`), `%`, NUL or control character, and not `.git`.
pub fn is_plain_name(name: &str) -> bool {
    !(name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > MAX_NAME_BYTES
        || name.contains(['/', '\\', ':', '\0', '%'])
        || name.chars().any(char::is_control)
        || name.eq_ignore_ascii_case(".git"))
}

/// The names below a root that `path` (absolute, or relative to the root) names, when every one
/// is a plain name ([is_plain_name]) and the last names an image. An absolute path must start with
/// the root as `written` or as its pinned `canonical` form; nothing is resolved on disk here.
pub fn image_parts_below(written: &Path, canonical: &Path, path: &str) -> Option<Vec<String>> {
    let path = path.trim();
    if path.is_empty() || path.len() > MAX_PARTS * (MAX_NAME_BYTES + 1) || path.contains('\0') {
        return None;
    }
    let requested = Path::new(path);
    let relative = if requested.is_absolute() {
        [written, canonical]
            .into_iter()
            .filter(|root| root.is_absolute())
            .find_map(|root| requested.strip_prefix(root).ok())?
    } else {
        requested
    };
    let mut parts = Vec::new();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        let name = name.to_str()?;
        if !is_plain_name(name) {
            return None;
        }
        parts.push(name.to_owned());
    }
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return None;
    }
    image_mime_for_name(parts.last()?)?;
    Some(parts)
}

/// A folder pinned once (lane ENG-MEDIA review): its canonical path and, on Unix, the device and
/// inode it had then. A read below it walks that path without following a link and checks the
/// folder it reached is still the same one, so a root later replaced by a link or by another
/// folder renamed into its place reads nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedRoot {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

impl PinnedRoot {
    /// `path` resolved and pinned now; None when it is not an absolute, existing folder.
    pub fn pin(path: &Path) -> Option<Self> {
        if !path.is_absolute() {
            return None;
        }
        let canonical = path.canonicalize().ok()?;
        let meta = std::fs::metadata(&canonical).ok()?;
        if !meta.is_dir() {
            return None;
        }
        #[cfg(unix)]
        let (dev, ino) = {
            use std::os::unix::fs::MetadataExt as _;
            (meta.dev(), meta.ino())
        };
        #[cfg(not(unix))]
        let (dev, ino) = (0, 0);
        Some(Self {
            path: canonical,
            dev,
            ino,
        })
    }

    /// The canonical path pinned.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The image `path` names below a root (`written`, or its pinned form [image_parts_below]),
/// read under the pinned `root` with [read_image_below] and given as the Codex block, at most
/// `limit` bytes.
pub fn image_block_below(
    written: &Path,
    root: &PinnedRoot,
    path: &str,
    limit: u64,
) -> Option<(Value, u64)> {
    let parts = image_parts_below(written, root.path(), path)?;
    let names: Vec<&str> = parts.iter().map(String::as_str).collect();
    let (mime, bytes) = read_image_below(root, &names, limit)?;
    Some((image_block(mime, &bytes), bytes.len() as u64))
}

/// The image at `root`/`parts`: every name plain ([is_plain_name]), the last with an image
/// extension; read without following a link anywhere below `/` (the pinned path is walked as
/// given and the folder reached must be the pinned one, so a root since replaced reads nothing), a
/// regular file with one link of at most `limit` (and [MAX_IMAGE_BYTES]) bytes, whose bytes sniff
/// as the type its extension names. None on Windows.
#[cfg(not(unix))]
pub fn read_image_below(
    _root: &PinnedRoot,
    _parts: &[&str],
    _limit: u64,
) -> Option<(&'static str, Vec<u8>)> {
    None
}

/// The image at `root`/`parts`: every name plain ([is_plain_name]), the last with an image
/// extension; read without following a link anywhere below `/` (the pinned path is walked as
/// given and the folder reached must be the pinned one, so a root since replaced reads nothing), a
/// regular file with one link of at most `limit` (and [MAX_IMAGE_BYTES]) bytes, whose bytes sniff
/// as the type its extension names. None on Windows.
#[cfg(unix)]
pub fn read_image_below(
    root: &PinnedRoot,
    parts: &[&str],
    limit: u64,
) -> Option<(&'static str, Vec<u8>)> {
    use std::io::Read as _;
    use std::os::unix::fs::MetadataExt as _;

    let limit = limit.min(MAX_IMAGE_BYTES);
    let (name, folders) = parts.split_last()?;
    if parts.len() > MAX_PARTS || !parts.iter().all(|p| is_plain_name(p)) {
        return None;
    }
    let mime = image_mime_for_name(name)?;
    let mut dir = anchored::open_root(root.path()).ok()?;
    let reached = anchored::stat_fd(&dir).ok()?;
    if reached.st_dev as u64 != root.dev || reached.st_ino as u64 != root.ino {
        return None;
    }
    for segment in folders {
        dir = anchored::open_dir_at(&dir, segment).ok()?;
    }
    let before = anchored::stat_at(&dir, name).ok()?;
    if (before.st_mode & libc::S_IFMT) != libc::S_IFREG
        || before.st_nlink != 1
        || before.st_size <= 0
        || before.st_size as u64 > limit
    {
        return None;
    }
    let file = anchored::open_file_at(&dir, name).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.len() == 0
        || meta.len() > limit
        || meta.dev() != before.st_dev as u64
        || meta.ino() != before.st_ino as u64
    {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > limit {
        return None;
    }
    (sniff_image(&bytes)? == mime).then_some((mime, bytes))
}

/// A finished DynamicTool row's output with `images` (Codex image blocks) after what it already
/// shows, in the shapes the host's tool image intake and the clients read: a text output becomes a
/// text block followed by the images, a block list or an MCP `content` list gets them appended,
/// any other value stays as `structuredContent` beside them. At most [MAX_IMAGES] images in all;
/// an omitted output stays omitted, and other rows are left as they are.
pub fn append_tool_images(body: &mut TurnItemBody, images: Vec<Value>) {
    let TurnItemBody::DynamicTool {
        output,
        output_omitted,
        ..
    } = body
    else {
        return;
    };
    if images.is_empty() || *output_omitted == Some(true) {
        return;
    }
    let is_image = |block: &Value| block.get("type").and_then(Value::as_str) == Some("image");
    let append = |blocks: &mut Vec<Value>, images: Vec<Value>| {
        let room = MAX_IMAGES.saturating_sub(blocks.iter().filter(|b| is_image(b)).count());
        blocks.extend(images.into_iter().take(room));
    };
    match output.take() {
        None => *output = Some(Value::Array(images.into_iter().take(MAX_IMAGES).collect())),
        Some(Value::String(text)) => {
            let mut blocks = vec![json!({"type": "text", "text": text})];
            append(&mut blocks, images);
            *output = Some(Value::Array(blocks));
        }
        Some(Value::Array(mut blocks)) => {
            append(&mut blocks, images);
            *output = Some(Value::Array(blocks));
        }
        Some(Value::Object(mut map)) if map.get("content").is_some_and(Value::is_array) => {
            if let Some(Value::Array(blocks)) = map.get_mut("content") {
                append(blocks, images);
            }
            *output = Some(Value::Object(map));
        }
        Some(Value::Object(map)) => {
            *output = Some(json!({
                "content": images.into_iter().take(MAX_IMAGES).collect::<Vec<_>>(),
                "structuredContent": Value::Object(map),
            }));
        }
        Some(other) => {
            let mut blocks = vec![json!({"type": "text", "text": other.to_string()})];
            append(&mut blocks, images);
            *output = Some(Value::Array(blocks));
        }
    }
}

/// Link-free opens below a canonical root (the walk goat2-host-assets `files/anchored.rs` does
/// for workspace files; this crate sits below it).
#[cfg(unix)]
pub mod anchored {
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path};

    fn name(segment: &str) -> io::Result<CString> {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains('/') {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        CString::new(segment).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn os_name(segment: &OsStr) -> io::Result<CString> {
        if segment.is_empty() || segment.as_bytes().contains(&b'/') {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        CString::new(segment.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
    }

    fn owned(fd: libc::c_int) -> io::Result<OwnedFd> {
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just returned by a successful open and nothing else owns it.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn open_dir(dir: &OwnedFd, segment: &CString) -> io::Result<OwnedFd> {
        // SAFETY: valid descriptor and NUL-terminated name.
        owned(unsafe {
            libc::openat(
                dir.as_raw_fd(),
                segment.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })
    }

    /// `root` (canonical, absolute) walked from `/` one name at a time without following a link.
    pub fn open_root(root: &Path) -> io::Result<OwnedFd> {
        if !root.is_absolute() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        // SAFETY: a valid NUL-terminated string.
        let mut dir = owned(unsafe {
            libc::open(
                c"/".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        })?;
        for component in root.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(segment) => dir = open_dir(&dir, &os_name(segment)?)?,
                _ => return Err(io::Error::from(io::ErrorKind::InvalidInput)),
            }
        }
        Ok(dir)
    }

    /// The folder `segment` in `dir`, refused when it is a link.
    pub fn open_dir_at(dir: &OwnedFd, segment: &str) -> io::Result<OwnedFd> {
        open_dir(dir, &name(segment)?)
    }

    /// `lstat` of `segment` in `dir`.
    pub fn stat_at(dir: &OwnedFd, segment: &str) -> io::Result<libc::stat> {
        let segment = name(segment)?;
        // SAFETY: zeroed `stat` is a valid out-parameter; valid descriptor and NUL-terminated name.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        let code = unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                segment.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if code < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stat)
    }

    /// `fstat` of the open folder `dir`.
    pub fn stat_fd(dir: &OwnedFd) -> io::Result<libc::stat> {
        // SAFETY: zeroed `stat` is a valid out-parameter; `dir` is a valid open descriptor.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(dir.as_raw_fd(), &mut stat) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stat)
    }

    /// The file `segment` in `dir` for reading, never through a link; non-blocking so a FIFO
    /// swapped in cannot hang the reader (the caller checks the kind).
    pub fn open_file_at(dir: &OwnedFd, segment: &str) -> io::Result<File> {
        let segment = name(segment)?;
        // SAFETY: valid descriptor and NUL-terminated name.
        let fd = owned(unsafe {
            libc::openat(
                dir.as_raw_fd(),
                segment.as_ptr(),
                libc::O_RDONLY
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_NOCTTY
                    | libc::O_CLOEXEC,
            )
        })?;
        Ok(File::from(fd))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000IHDR";

    #[test]
    fn plain_names_and_parts_below_a_root() {
        for bad in [
            "", ".", "..", ".git", ".GIT", "a:b", "a%2f", "a\\b", "a\u{7}",
        ] {
            assert!(!is_plain_name(bad), "{bad:?}");
        }
        assert!(is_plain_name("shot 1.png"));
        let drive = if cfg!(windows) { "C:" } else { "" };
        let root = format!("{drive}/w/s");
        let canonical = format!("{drive}/private/w/s");
        let parts = |path: &str| image_parts_below(Path::new(&root), Path::new(&canonical), path);
        assert_eq!(
            parts(&format!("{root}/a/b.png")),
            Some(vec!["a".to_owned(), "b.png".to_owned()])
        );
        assert_eq!(
            parts("img/b.JPG"),
            Some(vec!["img".to_owned(), "b.JPG".to_owned()])
        );
        assert_eq!(
            parts(&format!("{canonical}/b.gif")),
            Some(vec!["b.gif".to_owned()])
        );
        for bad in [
            format!("{drive}/w/other/b.png"),
            format!("{root}/../s/b.png"),
            "../b.png".to_owned(),
            format!("{root}/b.txt"),
            format!("{root}/.git/b.png"),
            format!("{root}/.png"),
            root.clone(),
        ] {
            assert_eq!(parts(&bad), None, "{bad}");
        }
    }

    #[test]
    fn inline_blocks_in_both_shapes_become_the_codex_block() {
        let mcp = json!({"type": "image", "mimeType": "image/PNG", "data": "AAAA"});
        let anthropic = json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpg", "data": "BBBB"}});
        assert_eq!(
            inline_image_block(&mcp),
            Some(json!({"type": "image", "mimeType": "image/png", "data": "AAAA"}))
        );
        assert_eq!(
            inline_image_block(&anthropic),
            Some(json!({"type": "image", "mimeType": "image/jpeg", "data": "BBBB"}))
        );
        assert_eq!(
            inline_image_block(&json!({"type": "image", "mimeType": "image/svg+xml", "data": "A"})),
            None
        );
        assert!(has_inline_images(&json!({"content": [mcp]})));
        assert!(!has_inline_images(&json!("text")));
    }

    #[cfg(unix)]
    #[test]
    fn reads_only_plain_unlinked_images_below_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/ok.png"), PNG).unwrap();
        std::fs::write(root.join("wrong.jpg"), PNG).unwrap();
        let outside = dir.path().join("outside.png");
        std::fs::write(&outside, PNG).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link.png")).unwrap();
        std::fs::hard_link(&outside, root.join("hard.png")).unwrap();
        std::os::unix::fs::symlink(&base, root.join("up")).unwrap();
        let pinned = PinnedRoot::pin(&root).unwrap();
        let read = |parts: &[&str]| read_image_below(&pinned, parts, MAX_IMAGE_BYTES);
        assert_eq!(read(&["sub", "ok.png"]).unwrap().0, "image/png");
        for parts in [
            &["wrong.jpg"][..],
            &["link.png"],
            &["hard.png"],
            &["up", "outside.png"],
            &["sub", "..", "sub", "ok.png"],
            &["missing.png"],
        ] {
            assert!(read(parts).is_none(), "{parts:?}");
        }
        assert!(read_image_below(&pinned, &["sub", "ok.png"], 4).is_none());
        // A root written through a link is matched in both forms and read under the pinned one.
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let via_alias = PinnedRoot::pin(&alias).unwrap();
        assert_eq!(via_alias, pinned);
        for written in [alias.join("sub/ok.png"), root.join("sub/ok.png")] {
            let path = written.to_str().unwrap();
            assert!(
                image_block_below(&alias, &via_alias, path, MAX_IMAGE_BYTES).is_some(),
                "{path}"
            );
        }
        // The pinned root replaced by another real folder renamed into its place reads nothing
        // (review R2), and so does one replaced by a link (review R1).
        let victim = base.join("victim");
        std::fs::create_dir_all(victim.join("sub")).unwrap();
        std::fs::write(victim.join("sub/ok.png"), PNG).unwrap();
        std::fs::rename(&root, base.join("moved")).unwrap();
        std::fs::rename(&victim, &root).unwrap();
        assert!(image_block_below(&root, &pinned, "sub/ok.png", MAX_IMAGE_BYTES).is_none());
        std::fs::rename(&root, &victim).unwrap();
        std::os::unix::fs::symlink(&victim, &root).unwrap();
        assert!(image_block_below(&root, &pinned, "sub/ok.png", MAX_IMAGE_BYTES).is_none());
        // Pinned again, the replacement is the root now and reads (the pin is what is checked).
        std::fs::remove_file(&root).unwrap();
        std::fs::rename(&victim, &root).unwrap();
        let repinned = PinnedRoot::pin(&root).unwrap();
        assert!(image_block_below(&root, &repinned, "sub/ok.png", MAX_IMAGE_BYTES).is_some());
    }

    #[test]
    fn base64_matches_the_rfc_4648_vectors() {
        for (bytes, text) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xff], "+/8="),
        ] {
            assert_eq!(encode_base64_standard(bytes), text);
        }
    }

    #[test]
    fn only_a_regular_file_within_the_cap_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("real.png");
        std::fs::write(&file, b"12345").unwrap();
        assert_eq!(read_regular_capped_no_follow(&file, 5).unwrap(), b"12345");
        let kind = |path: &Path, max| read_regular_capped_no_follow(path, max).unwrap_err().kind();
        assert_eq!(kind(&file, 4), io::ErrorKind::FileTooLarge);
        assert_eq!(kind(dir.path(), 5), io::ErrorKind::InvalidInput);
        assert_eq!(kind(&dir.path().join("none"), 5), io::ErrorKind::NotFound);
        std::fs::write(&file, b"").unwrap();
        assert!(read_regular_capped_no_follow(&file, 0).unwrap().is_empty());
    }

    /// A FIFO without a writer would hold a plain open for ever; a link could name any file.
    #[cfg(unix)]
    #[test]
    fn links_and_fifos_are_refused_without_waiting() {
        use std::os::unix::ffi::OsStrExt as _;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("real"), b"x").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path().join("real"), &link).unwrap();
        let fifo = dir.path().join("fifo");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for path in [&link, &fifo] {
            let error = read_regular_capped_no_follow(path, 10).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{path:?}");
        }
    }
}
