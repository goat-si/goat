//! Antigravity's offloaded tool media shown as tool images (lane AGY-IMG, owner 2026-12-08).
//!
//! agy writes the image a tool returned (an MCP tool image, a `view_file` image, a screenshot) to
//! `<profile>/antigravity-acp/brain/<conversation>/.system_generated/steps/<n>/media_<k>.<ext>` and
//! leaves only its location in the tool result, as a plain path or a `file://` link
//! (`[Resource offloaded to file:///.../media_0.png]`); generated images and other artifacts are
//! saved in the same folder. [tool_result_images] turns each such location in a finished tool's
//! result into the image block a Codex `view_image` row carries (`{"type": "image", "mimeType",
//! "data"}`, goat2-engine-codex `detail::load_raster_image_block`); the host keeps it as a thread
//! blob (goat2-host-core `core/tool_images.rs`) and web and mobile draw it in the tool row.
//!
//! GOAT 1 had no counterpart for this folder: its ACP read rows named a workspace image as
//! `viewedImagePath` (packages/provider-acp/src/server/subagentTranscript.ts:183-198), shown only
//! for workspace files.
//!
//! Only this session's own folder is read, whatever the result names:
//! - the location must start with this profile's `antigravity-acp/brain/<session>/` (as written or
//!   canonical, `/` or `\`, plain or `file://` with percent-encoding); only the part after it
//!   is used, and it is opened under GOAT's own path to that folder, never the text's prefix;
//! - that part is plain names only (no `.`, `..`, drive or stream), ends in an image extension, and
//!   is refused under `.git` and `.system_generated/{logs,subagents}` (the host's thread media
//!   rule, goat2-host-assets `assets/thread_media.rs`);
//! - every folder is opened from `/` one name at a time with `O_NOFOLLOW` along the canonical
//!   profile, the file is checked with `fstatat(AT_SYMLINK_NOFOLLOW)`, opened `O_NOFOLLOW |
//!   O_NONBLOCK` and checked again (same device and inode, a regular file with one link, at most
//!   [MAX_IMAGE_BYTES]);
//! - the bytes must sniff as the PNG, JPEG, GIF or WebP their extension names; at most [MAX_IMAGES]
//!   images and [MAX_TOTAL_BYTES] are kept per tool row.
//!
//! The scan is linear in the result text: at most [MAX_SCAN_BYTES] of it, [MAX_ATTEMPTS] prefix
//! matches and [MAX_LOCATION_BYTES] after each. The reads run where the row is written, in update
//! order; a file past the row's bytes left is not read, so one row reads at most [MAX_TOTAL_BYTES].
//!
//! Windows has no `openat`, so nothing is read there (as the host's thread media, which refuses
//! these files on Windows for the same reason).

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Largest image read (the Codex `view_image` and host tool image bound).
pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// Most images one tool row carries (the host's `MAX_TOOL_OUTPUT_IMAGES_PER_ITEM`).
pub const MAX_IMAGES: usize = 8;
/// Most image bytes one tool row carries (the host's `MAX_TOOL_OUTPUT_IMAGES_TOTAL_BYTES`).
pub const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// Most result text scanned for locations, and the most strings and locations considered.
const MAX_SCAN_BYTES: usize = 512 * 1024;
const MAX_SCAN_STRINGS: usize = 256;
const MAX_LOCATIONS: usize = 16;
/// Most folder prefixes looked at per tool row, found or not, so text repeating the prefix costs
/// linear work (review R1 P1).
const MAX_ATTEMPTS: usize = 64;
/// Most names in a location below the brain folder, and the longest name.
const MAX_PARTS: usize = 16;
const MAX_NAME_BYTES: usize = 255;
/// Longest location below the brain folder looked at.
const MAX_LOCATION_BYTES: usize = MAX_PARTS * (MAX_NAME_BYTES + 1);
const MAX_DEPTH: usize = 12;

/// Image blocks for the media files this session's agent saved in its own brain folder and named
/// in a finished tool's result (`sources`: the result's `rawOutput` and `content`).
pub fn tool_result_images(
    profile: &Path,
    session_id: &str,
    sources: &[Option<&Value>],
) -> Vec<Value> {
    let Some(brain) = BrainFolder::new(profile, session_id) else {
        return Vec::new();
    };
    let mut texts = Vec::new();
    let mut left = MAX_SCAN_BYTES;
    for source in sources.iter().flatten() {
        collect_strings(source, 0, &mut texts, &mut left);
    }
    let mut images = Vec::new();
    let mut total = 0u64;
    for location in brain.locations(&texts) {
        if images.len() >= MAX_IMAGES {
            break;
        }
        // A file past the bytes left is not read at all.
        let Some((mime, bytes)) = brain.read_image(&location, MAX_TOTAL_BYTES - total) else {
            continue;
        };
        let len = bytes.len() as u64;
        if total.saturating_add(len) > MAX_TOTAL_BYTES {
            continue;
        }
        total += len;
        images.push(json!({
            "type": "image",
            "mimeType": mime,
            "data": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes),
        }));
    }
    images
}

fn collect_strings<'a>(value: &'a Value, depth: usize, out: &mut Vec<&'a str>, left: &mut usize) {
    if depth > MAX_DEPTH || *left == 0 || out.len() >= MAX_SCAN_STRINGS {
        return;
    }
    match value {
        Value::String(text) => {
            let mut end = text.len().min(*left);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            *left -= end;
            out.push(&text[..end]);
        }
        Value::Array(entries) => {
            for entry in entries {
                collect_strings(entry, depth + 1, out, left);
            }
        }
        Value::Object(map) => {
            for entry in map.values() {
                collect_strings(entry, depth + 1, out, left);
            }
        }
        _ => {}
    }
}

/// One location below the brain folder: its names and the image type its extension names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Location {
    parts: Vec<String>,
    mime: &'static str,
}

struct BrainFolder {
    /// The canonical (link-free) profile every read walks from.
    #[cfg_attr(not(unix), allow(dead_code))]
    profile: PathBuf,
    /// The session id as the folder is named (lowercase UUID).
    session: String,
    /// `<profile>/antigravity-acp/brain/<session>/` as a result may write it: normalized
    /// ([normalize]) and lowercase, for the written and the canonical profile.
    prefixes: Vec<String>,
}

impl BrainFolder {
    fn new(profile: &Path, session_id: &str) -> Option<Self> {
        if profile.as_os_str().is_empty()
            || !profile.is_absolute()
            || !super::antigravity_transcript::is_valid_session_id(session_id)
        {
            return None;
        }
        let session = session_id.to_ascii_lowercase();
        let canonical = profile.canonicalize().ok()?;
        let mut prefixes = Vec::new();
        for form in [profile, canonical.as_path()] {
            let Some(text) = form.to_str() else {
                continue;
            };
            let text = normalize(text);
            let text = text.strip_suffix('/').unwrap_or(&text);
            let prefix = format!("{text}/antigravity-acp/brain/{session}/").to_ascii_lowercase();
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
        Some(Self {
            profile: canonical,
            session,
            prefixes,
        })
    }

    /// The locations in this folder the texts name, first seen first, each once.
    fn locations(&self, texts: &[&str]) -> Vec<Location> {
        let mut found: Vec<Location> = Vec::new();
        let mut attempts = 0;
        for text in texts {
            for (candidate, whole) in candidates(text) {
                let lower = candidate.to_ascii_lowercase();
                for prefix in &self.prefixes {
                    let mut from = 0;
                    while let Some(at) = lower[from..].find(prefix.as_str()) {
                        let start = from + at + prefix.len();
                        from = start;
                        attempts += 1;
                        if found.len() >= MAX_LOCATIONS || attempts > MAX_ATTEMPTS {
                            return found;
                        }
                        if let Some(location) = location(&candidate[start..], whole)
                            && !found.contains(&location)
                        {
                            found.push(location);
                        }
                    }
                }
            }
        }
        found
    }

    #[cfg(not(unix))]
    fn read_image(&self, _location: &Location, _left: u64) -> Option<(&'static str, Vec<u8>)> {
        None
    }

    #[cfg(unix)]
    fn read_image(&self, location: &Location, left: u64) -> Option<(&'static str, Vec<u8>)> {
        use std::io::Read as _;
        use std::os::unix::fs::MetadataExt as _;

        let limit = left.min(MAX_IMAGE_BYTES);
        let (name, folders) = location.parts.split_last()?;
        let mut dir = anchored::open_root(&self.profile).ok()?;
        for segment in ["antigravity-acp", "brain", self.session.as_str()]
            .into_iter()
            .chain(folders.iter().map(String::as_str))
        {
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
        (sniff_image(&bytes)? == location.mime).then_some((location.mime, bytes))
    }
}

/// `\` as `/`, runs of `/` as one, and a Windows verbatim prefix (`\\?\`) dropped.
fn normalize(text: &str) -> String {
    let slashed = text.replace('\\', "/");
    let slashed = if let Some(rest) = slashed.strip_prefix("//?/UNC/") {
        format!("//{rest}")
    } else if let Some(rest) = slashed.strip_prefix("//?/") {
        rest.to_owned()
    } else {
        slashed
    };
    let mut out = String::with_capacity(slashed.len());
    for c in slashed.chars() {
        if c == '/' && out.ends_with('/') {
            continue;
        }
        out.push(c);
    }
    out
}

/// Where a written location ends.
fn is_terminator(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '"' | '\'' | '\u{60}' | '<' | '>' | '[' | ']' | '(' | ')' | '{' | '}' | '|' | ',' | ';'
        )
}

/// The forms of `text` to look for locations in: the text itself, then each `file://` link in it
/// as the path it names (percent-decoded; `localhost` and a Windows drive's leading `/` dropped).
/// The flag is true for a link: it was cut where the link ends, so a decoded space belongs to it.
fn candidates(text: &str) -> Vec<(String, bool)> {
    let mut out = vec![(normalize(text), false)];
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("file://") {
        let start = from + at + "file://".len();
        let end = text[start..]
            .find(is_terminator)
            .map_or(text.len(), |n| start + n);
        from = end.max(start);
        let mut link = &text[start..end];
        if let Some(cut) = link.find(['?', '#']) {
            link = &link[..cut];
        }
        let link = match link.get(..10) {
            Some(head) if head.eq_ignore_ascii_case("localhost/") => &link[9..],
            _ => link,
        };
        let Some(decoded) = decode_link_path(link) else {
            continue;
        };
        let path = if let Some(rest) = decoded.strip_prefix('/') {
            let bytes = rest.as_bytes();
            if bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && bytes[1] == b':'
                && matches!(bytes[2], b'/' | b'\\')
            {
                rest.to_owned()
            } else {
                decoded
            }
        } else {
            // `file://server/share/...`: a UNC path.
            format!("//{decoded}")
        };
        out.push((normalize(&path), true));
        if out.len() > MAX_LOCATIONS {
            break;
        }
    }
    out
}

/// A link's path with each `/`-separated name percent-decoded; None when a name decodes to a
/// separator (`%2F`, `%5C` name no folder) or the result is not UTF-8.
fn decode_link_path(link: &str) -> Option<String> {
    let mut names = Vec::new();
    for name in link.split('/') {
        let lower = name.to_ascii_lowercase();
        if lower.contains("%2f") || lower.contains("%5c") {
            return None;
        }
        names.push(percent_decode(name)?);
    }
    Some(names.join("/"))
}

/// `%XX` decoded; None when the result is not UTF-8. A `%` not followed by two hex digits stays.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// The location `rest` (the text after the brain folder) names, when it is one this module reads;
/// `whole`: `rest` is the end of a decoded link and ends where the link ends.
fn location(rest: &str, whole: bool) -> Option<Location> {
    // Only the first MAX_LOCATION_BYTES (+1, to tell a longer one) are looked at.
    let mut window = rest.len().min(MAX_LOCATION_BYTES + 1);
    while !rest.is_char_boundary(window) {
        window -= 1;
    }
    let rest = &rest[..window];
    let end = if whole {
        rest.len()
    } else {
        rest.find(is_terminator).unwrap_or(rest.len())
    };
    if end > MAX_LOCATION_BYTES {
        return None;
    }
    let written = rest[..end].trim_end_matches(['.', ':', '!', '?']);
    let parts: Vec<&str> = written.splitn(MAX_PARTS + 1, '/').collect();
    if parts.is_empty() || parts.len() > MAX_PARTS {
        return None;
    }
    for part in &parts {
        if part.is_empty()
            || *part == "."
            || *part == ".."
            || part.len() > MAX_NAME_BYTES
            || part.contains([':', '\0', '%'])
            || part.chars().any(char::is_control)
            || part.eq_ignore_ascii_case(".git")
        {
            return None;
        }
    }
    if parts.len() >= 2
        && parts[0].eq_ignore_ascii_case(".system_generated")
        && (parts[1].eq_ignore_ascii_case("logs") || parts[1].eq_ignore_ascii_case("subagents"))
    {
        return None;
    }
    let name = parts.last()?;
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let mime = match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    };
    Some(Location {
        parts: parts.into_iter().map(str::to_owned).collect(),
        mime,
    })
}

/// The four raster types tool images may be, by their first bytes.
fn sniff_image(bytes: &[u8]) -> Option<&'static str> {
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

/// Link-free opens below the canonical profile (the walk goat2-host-assets `files/anchored.rs`
/// does for workspace files; this crate sits below it).
#[cfg(unix)]
mod anchored {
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
    pub(super) fn open_root(root: &Path) -> io::Result<OwnedFd> {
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
    pub(super) fn open_dir_at(dir: &OwnedFd, segment: &str) -> io::Result<OwnedFd> {
        open_dir(dir, &name(segment)?)
    }

    /// `lstat` of `segment` in `dir`.
    pub(super) fn stat_at(dir: &OwnedFd, segment: &str) -> io::Result<libc::stat> {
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

    /// The file `segment` in `dir` for reading, never through a link; non-blocking so a FIFO
    /// swapped in cannot hang the reader (the caller checks the kind).
    pub(super) fn open_file_at(dir: &OwnedFd, segment: &str) -> io::Result<File> {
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

    const SESSION: &str = "6bd56ad6-8454-440f-8cd8-e7a90e0bc654";
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n0000IHDR";

    fn folder(prefix: &str) -> BrainFolder {
        BrainFolder {
            profile: PathBuf::from("/unused"),
            session: SESSION.into(),
            prefixes: vec![
                format!("{}/antigravity-acp/brain/{SESSION}/", normalize(prefix))
                    .to_ascii_lowercase(),
            ],
        }
    }

    fn names(folder: &BrainFolder, text: &str) -> Vec<String> {
        folder
            .locations(&[text])
            .into_iter()
            .map(|l| l.parts.join("/"))
            .collect()
    }

    #[test]
    fn finds_plain_file_link_windows_and_percent_encoded_locations() {
        let unix = folder("/Users/me/.goat2/providers/antigravity/abc");
        let base =
            format!("/Users/me/.goat2/providers/antigravity/abc/antigravity-acp/brain/{SESSION}");
        assert_eq!(
            names(
                &unix,
                &format!(
                    "[Resource offloaded to file://{base}/.system_generated/steps/3/media_0.png]"
                )
            ),
            [".system_generated/steps/3/media_0.png"]
        );
        assert_eq!(
            names(
                &unix,
                &format!(
                    "Saved {base}/chart.webp. Then {base}/b%20c.jpg and file://localhost{base}/sub/b%20c.JPEG"
                )
            ),
            ["chart.webp", "sub/b c.JPEG"],
            "plain text is not percent-decoded; a file link is"
        );
        // Case differences (APFS) and doubled slashes still name the same folder.
        assert_eq!(
            names(&unix, &format!("\"{}//x.gif\"", base.to_uppercase())),
            ["x.gif"]
        );

        let windows = folder(r"C:\Users\me\.goat2\providers\antigravity\abc");
        let win_base = format!(
            r"C:\Users\me\.goat2\providers\antigravity\abc\antigravity-acp\brain\{SESSION}"
        );
        assert_eq!(
            names(
                &windows,
                &format!(
                    r"[Resource offloaded to {win_base}\.system_generated\steps\2\media_1.jpg]"
                )
            ),
            [".system_generated/steps/2/media_1.jpg"]
        );
        assert_eq!(
            names(
                &windows,
                &format!(
                    "[Resource offloaded to file:///C:/Users/me/.goat2/providers/antigravity/abc/antigravity-acp/brain/{SESSION}/.system_generated/steps/2/media_0.png]"
                )
            ),
            [".system_generated/steps/2/media_0.png"]
        );
        // A JSON-escaped Windows path inside a text.
        assert_eq!(
            names(
                &windows,
                &format!(
                    r#"{{"path":"{}\\shot.png"}}"#,
                    win_base.replace('\\', r"\\")
                )
            ),
            ["shot.png"]
        );
        let verbatim = folder(r"\\?\C:\Users\me\.goat2\providers\antigravity\abc");
        assert_eq!(names(&verbatim, &format!(r"{win_base}\a.png")), ["a.png"]);
    }

    #[test]
    fn refuses_locations_outside_the_readable_part_of_the_folder() {
        let unix = folder("/p");
        let base = format!("/p/antigravity-acp/brain/{SESSION}");
        for text in [
            // The bare filename form names no folder: it stays text.
            "[image: media_0.png]".to_owned(),
            format!("{base}/../{SESSION}/x.png"),
            format!("{base}/./x.png"),
            format!("{base}/.system_generated/logs/x.png"),
            format!("{base}/.SYSTEM_GENERATED/Subagents/x.png"),
            format!("{base}/.git/x.png"),
            format!("{base}/x.svg"),
            format!("{base}/x.html"),
            format!("{base}/.png"),
            format!("{base}/C:x.png"),
            format!("{base}/a:stream.png"),
            format!("{base}/"),
            "/p/antigravity-acp/brain/7bd56ad6-8454-440f-8cd8-e7a90e0bc654/x.png".to_owned(),
            format!("/other/antigravity-acp/brain/{SESSION}/x.png"),
            format!("file://{}", base.replace('/', "%2F") + "%2Fx.png"),
        ] {
            assert!(names(&unix, &text).is_empty(), "{text}");
        }
    }

    /// Review R1 P1: text repeating the folder prefix with no end costs bounded work, and a
    /// location past the attempt bound is not looked for.
    #[test]
    fn repeated_prefixes_cost_bounded_work() {
        let unix = folder("/p");
        let base = format!("/p/antigravity-acp/brain/{SESSION}/");
        let flood = base.repeat(MAX_SCAN_BYTES / base.len());
        let started = std::time::Instant::now();
        assert!(names(&unix, &flood).is_empty());
        let link = format!("file://{flood}");
        assert!(names(&unix, &link).is_empty());
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        let late = format!("{} {base}x.png", format!("{base}a ").repeat(MAX_ATTEMPTS));
        assert!(names(&unix, &late).is_empty());
        let early = format!(
            "{} {base}x.png",
            format!("{base}a ").repeat(MAX_ATTEMPTS - 1)
        );
        assert_eq!(names(&unix, &early), ["x.png"]);
    }

    #[test]
    fn locations_are_bounded_and_unique() {
        let unix = folder("/p");
        let base = format!("/p/antigravity-acp/brain/{SESSION}");
        let text = (0..40)
            .map(|n| format!("{base}/m{}.png {base}/m{}.png", n % 20, n % 20))
            .collect::<Vec<_>>()
            .join("\n");
        let found = names(&unix, &text);
        assert_eq!(found.len(), MAX_LOCATIONS);
        assert_eq!(found[0], "m0.png");
        assert_eq!(found[1], "m1.png");
    }

    #[cfg(unix)]
    fn profile_with(files: &[(&str, &[u8])]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let brain = profile.join("antigravity-acp/brain").join(SESSION);
        for (name, bytes) in files {
            let path = brain.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        std::fs::create_dir_all(&brain).unwrap();
        (dir, profile, brain)
    }

    #[cfg(unix)]
    fn images(profile: &Path, text: &str) -> Vec<Value> {
        tool_result_images(
            profile,
            SESSION,
            &[Some(&json!({"content": [{"type": "text", "text": text}]}))],
        )
    }

    #[cfg(unix)]
    #[test]
    fn reads_only_regular_unlinked_images_of_the_named_type() {
        let webp = b"RIFF\x10\x00\x00\x00WEBPVP8 ";
        let (dir, profile, brain) = profile_with(&[
            ("ok.png", PNG),
            ("shot.webp", webp),
            ("wrong.jpg", PNG),
            ("empty.png", b""),
        ]);
        let b = brain.to_str().unwrap();
        let got = images(
            &profile,
            &format!("{b}/ok.png {b}/shot.webp {b}/wrong.jpg {b}/empty.png {b}/missing.png"),
        );
        let mimes: Vec<_> = got
            .iter()
            .map(|i| i["mimeType"].as_str().unwrap())
            .collect();
        assert_eq!(mimes, ["image/png", "image/webp"]);

        // A folder on the way that is a link out of the brain folder.
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("x.png"), PNG).unwrap();
        std::os::unix::fs::symlink(&outside, brain.join("linked")).unwrap();
        assert!(images(&profile, &format!("{b}/linked/x.png")).is_empty());

        // A FIFO under an image name is refused without blocking.
        let fifo = brain.join("pipe.png");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(images(&profile, &format!("{b}/pipe.png")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_profile_reached_through_a_link_matches_its_written_and_canonical_forms() {
        let (dir, profile, _) = profile_with(&[("ok.png", PNG)]);
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(&profile, &alias).unwrap();
        let canonical = profile.canonicalize().unwrap();
        for written in [&alias, &canonical] {
            let text = format!(
                "{}/antigravity-acp/brain/{SESSION}/ok.png",
                written.to_str().unwrap()
            );
            assert_eq!(images(&alias, &text).len(), 1, "{text}");
        }
        assert!(tool_result_images(&alias, "not-a-uuid", &[Some(&json!("x"))]).is_empty());
        assert!(
            tool_result_images(Path::new("relative"), SESSION, &[Some(&json!("x"))]).is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn keeps_at_most_the_image_count_and_total_size() {
        let files: Vec<(String, Vec<u8>)> = (0..10)
            .map(|n| (format!("m{n}.png"), PNG.to_vec()))
            .collect();
        let borrowed: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let (_dir, profile, brain) = profile_with(&borrowed);
        let b = brain.to_str().unwrap();
        let text = (0..10)
            .map(|n| format!("{b}/m{n}.png"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(images(&profile, &text).len(), MAX_IMAGES);

        // Four images of 9 MiB: the fourth would pass the 32 MiB total.
        let mut big = PNG.to_vec();
        big.resize(9 * 1024 * 1024, 0);
        let names: Vec<String> = (0..4).map(|n| format!("big{n}.png")).collect();
        for name in &names {
            std::fs::write(brain.join(name), &big).unwrap();
        }
        let text = names
            .iter()
            .map(|n| format!("{b}/{n}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(images(&profile, &text).len(), 3);
    }
}
