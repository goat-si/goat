//! Symlink-safe anchored input reader for reference images, masks, keyframes, and source videos.
//!
//! Walks every path component with `O_NOFOLLOW` on Unix (using `openat` + `O_DIRECTORY` for
//! intermediate folders) and canonical-root containment on Windows. Under `<data_dir>`, a thread
//! caller reads only its own thread's `blobs/`; the thread-less studio caller (no
//! `thread_blobs_dir`, owner scope) may also read library blobs and previews, uploaded media inputs
//! and any thread's blobs. Secret dotfiles and `.git/` remain blocked.
//! Computes SHA-256 on the original bytes BEFORE any vendor compression.

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use goat2_host_kit::fenced_files::FencedCaller;
use sha2::{Digest, Sha256};

use crate::error::MediaGenError;
use crate::save_path::{fence_error, is_forbidden_segment};

/// One admitted input media file with its pre-compression SHA-256 digest and detected MIME type.
#[derive(Debug, Clone)]
pub struct AdmittedMediaInput {
    pub display_name: String,
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
    pub sha256: String,
}

/// Allowed root directories for resolving media input paths.
#[derive(Debug, Clone)]
pub struct InputRoots {
    pub workspace_root: Option<PathBuf>,
    pub thread_blobs_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    /// The caller, when it is an agent behind the Vault fence.
    pub fenced: Option<FencedCaller>,
}

/// Read an input image file (PNG/JPEG/WebP/GIF) safely under `roots`, bounded by `max_bytes`.
pub fn read_image_input(
    raw_path: &str,
    roots: &InputRoots,
    max_bytes: usize,
) -> Result<AdmittedMediaInput, MediaGenError> {
    let (display_name, bytes) = read_bounded_file(raw_path, roots, max_bytes)?;
    let mime_type = sniff_image_mime(&bytes).ok_or_else(|| {
        MediaGenError::InvalidRequest(format!(
            "Input '{display_name}' is not a supported raster image (PNG, JPEG, WebP, or GIF)."
        ))
    })?;
    let sha256 = sha256_hex(&bytes);
    Ok(AdmittedMediaInput {
        display_name,
        mime_type,
        bytes,
        sha256,
    })
}

/// Read an input video file (MP4/WebM/QuickTime) safely under `roots`, bounded by `max_bytes`.
pub fn read_video_input(
    raw_path: &str,
    roots: &InputRoots,
    max_bytes: usize,
) -> Result<AdmittedMediaInput, MediaGenError> {
    let (display_name, bytes) = read_bounded_file(raw_path, roots, max_bytes)?;
    let mime_type = sniff_video_mime(&bytes).ok_or_else(|| {
        MediaGenError::InvalidRequest(format!(
            "Input '{display_name}' is not a supported video container (MP4, WebM, or MOV)."
        ))
    })?;
    let sha256 = sha256_hex(&bytes);
    Ok(AdmittedMediaInput {
        display_name,
        mime_type,
        bytes,
        sha256,
    })
}

pub fn sniff_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

pub fn sniff_video_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        if &bytes[8..12] == b"qt  " {
            return Some("video/quicktime");
        }
        return Some("video/mp4");
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("video/webm");
    }
    None
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_bounded_file(
    raw_path: &str,
    roots: &InputRoots,
    max_bytes: usize,
) -> Result<(String, Vec<u8>), MediaGenError> {
    let (display_name, mut file, len) = open_bounded_file(raw_path, roots, max_bytes)?;
    let mut buf = Vec::with_capacity(len as usize);
    let mut handle = file.by_ref().take(max_bytes as u64 + 1);
    handle
        .read_to_end(&mut buf)
        .map_err(|_| MediaGenError::Storage("Failed to read media input file.".into()))?;
    if buf.len() > max_bytes {
        return Err(MediaGenError::InvalidRequest(format!(
            "Media input exceeds maximum size of {} MiB.",
            max_bytes / (1024 * 1024)
        )));
    }
    Ok((display_name, buf))
}

/// Open a media file under `roots` with the same anchored, link-refusing walk and size bound as
/// the readers above, without reading it: returns its display name, the open file at offset 0 and
/// its length.
pub fn open_bounded_file(
    raw_path: &str,
    roots: &InputRoots,
    max_bytes: usize,
) -> Result<(String, File, u64), MediaGenError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || trimmed.len() > 1024
    {
        return Err(MediaGenError::PathDenied(
            "Invalid media input path.".into(),
        ));
    }
    let candidate = Path::new(trimmed);

    // Determine anchored (root, relative_segments).
    let (root, segments) = resolve_anchored(candidate, roots)?;
    for seg in &segments {
        if is_forbidden_segment(seg) {
            return Err(MediaGenError::PathDenied(format!(
                "Media input path segment '{seg}' is forbidden."
            )));
        }
    }

    let file = match &roots.fenced {
        Some(caller) if !is_own_blobs(&root, roots) => open_fenced(caller, &root, &segments)?,
        _ => open_anchored_nofollow(&root, &segments)?,
    };
    let meta = file
        .metadata()
        .map_err(|_| MediaGenError::PathDenied("Could not inspect media input file.".into()))?;
    if !meta.is_file() {
        return Err(MediaGenError::PathDenied(
            "Media input path is not a regular file.".into(),
        ));
    }
    if meta.len() == 0 {
        return Err(MediaGenError::InvalidRequest(
            "Media input file is empty.".into(),
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(MediaGenError::InvalidRequest(format!(
            "Media input exceeds maximum size of {} MiB.",
            max_bytes / (1024 * 1024)
        )));
    }
    let display_name = segments
        .last()
        .cloned()
        .unwrap_or_else(|| "input".to_owned());
    Ok((display_name, file, meta.len()))
}

/// Whether [resolve_anchored] chose the thread's own blobs. They lie in the data folder, and a fenced agent can read them
/// itself.
fn is_own_blobs(root: &Path, roots: &InputRoots) -> bool {
    let own = [&roots.data_dir, &roots.thread_blobs_dir];
    (own.into_iter().flatten()).any(|dir| {
        dir == root || std::fs::canonicalize(dir).is_ok_and(|canonical| canonical == root)
    })
}

/// [open_anchored_nofollow] by the guard of the Vault fence.
fn open_fenced(
    caller: &FencedCaller,
    root: &Path,
    segments: &[String],
) -> Result<File, MediaGenError> {
    let files = caller.files();
    let files = files.map_err(|rule| MediaGenError::PathDenied(rule.to_string()))?;
    let relative: PathBuf = segments.iter().collect();
    let opened = files.work_folder(root).and_then(|work| {
        // Resolved only to refuse a hidden folder before anything is said about a name in it. Links stay refused.
        work.resolve(&relative)?;
        work.read(&relative)
    });
    opened.map_err(|refusal| {
        fence_error(
            &refusal,
            "Media input file is missing or is not a regular file.",
        )
    })
}

fn resolve_anchored(
    candidate: &Path,
    roots: &InputRoots,
) -> Result<(PathBuf, Vec<String>), MediaGenError> {
    if !candidate.is_absolute() {
        let segments = collect_relative_segments(candidate)?;
        let root = roots.workspace_root.as_ref().ok_or_else(|| {
            MediaGenError::PathDenied(
                "Relative media input requires an active workspace directory.".into(),
            )
        })?;
        return Ok((root.clone(), segments));
    }

    // Data-directory paths are anchored at the data root, with only media blobs and uploads admitted.
    if let Some(data_dir) = &roots.data_dir {
        let canonical = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.clone());
        if let Ok(rel) = candidate
            .strip_prefix(data_dir)
            .or_else(|_| candidate.strip_prefix(&canonical))
        {
            let segments = collect_relative_segments(rel)?;
            // A thread caller is confined to its own thread's blobs; only the studio caller (no
            // thread) reaches the library, uploads and other threads' blobs.
            let studio_scope = roots.thread_blobs_dir.is_none();
            let own_blobs = |id: &str| {
                roots
                    .thread_blobs_dir
                    .as_ref()
                    .is_some_and(|dir| dir == &data_dir.join("threads").join(id).join("blobs"))
            };
            let allowed = match segments.as_slice() {
                [media, library, blobs, _]
                    if media == "media-gen"
                        && library == "library"
                        && (blobs == "blobs" || blobs == "thumbs") =>
                {
                    studio_scope
                }
                [media, inputs, _] => studio_scope && media == "media-gen" && inputs == "inputs",
                [threads, id, blobs, _] => {
                    threads == "threads"
                        && blobs == "blobs"
                        && crate::service::validate_thread_id(&goat2_contracts::ThreadId::new(
                            id.clone(),
                        ))
                        .is_ok()
                        && (studio_scope || own_blobs(id))
                }
                _ => false,
            };
            if allowed {
                return Ok((canonical, segments));
            }
            return Err(MediaGenError::PathDenied(
                "Media inputs may not read host state under the data directory.".into(),
            ));
        }
    }
    let mut allowed: Vec<PathBuf> = Vec::new();
    if let Some(blobs) = &roots.thread_blobs_dir {
        allowed.push(blobs.clone());
    }
    if let Some(ws) = &roots.workspace_root {
        allowed.push(ws.clone());
    }
    for root in allowed {
        let canon_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        if let Ok(rel) = candidate.strip_prefix(&root) {
            return Ok((canon_root, collect_relative_segments(rel)?));
        }
        if let Ok(rel) = candidate.strip_prefix(&canon_root) {
            return Ok((canon_root, collect_relative_segments(rel)?));
        }
    }
    Err(MediaGenError::PathDenied(
        "Media input path is outside this thread's workspace and blobs directory.".into(),
    ))
}

fn collect_relative_segments(rel: &Path) -> Result<Vec<String>, MediaGenError> {
    let mut out = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| {
                    MediaGenError::PathDenied("Media input path must be valid UTF-8.".into())
                })?;
                if s.is_empty() {
                    return Err(MediaGenError::PathDenied("Empty path segment.".into()));
                }
                out.push(s.to_owned());
            }
            _ => {
                return Err(MediaGenError::PathDenied(
                    "Media input path may not contain traversal segments.".into(),
                ));
            }
        }
    }
    if out.is_empty() {
        return Err(MediaGenError::PathDenied(
            "Media input path must name a file.".into(),
        ));
    }
    Ok(out)
}

/// Open a regular file strictly confined under `root` via anchored component walk (`openat` +
/// `O_DIRECTORY | O_NOFOLLOW` on Unix; canonical containment + reparse-point check on Windows)
/// and `fstat` regular-file/size checks on the opened descriptor.
pub(crate) fn open_confined_file_under_root(
    root: &Path,
    segments: &[String],
    max_bytes: usize,
) -> Result<(File, std::fs::Metadata), MediaGenError> {
    if segments.is_empty() {
        return Err(MediaGenError::PathDenied(
            "Confined file path must name a file.".into(),
        ));
    }
    for seg in segments {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || seg.contains('/')
            || seg.contains('\\')
            || seg.contains('\0')
            || seg.chars().any(char::is_control)
        {
            return Err(MediaGenError::PathDenied(
                "Confined file path contains an invalid segment.".into(),
            ));
        }
    }
    let file = open_anchored_nofollow(root, segments)?;
    let meta = file
        .metadata()
        .map_err(|_| MediaGenError::PathDenied("Could not inspect confined file.".into()))?;
    if !meta.is_file() {
        return Err(MediaGenError::PathDenied(
            "Confined path is not a regular file.".into(),
        ));
    }
    if meta.len() == 0 {
        return Err(MediaGenError::InvalidRequest(
            "Confined file is empty.".into(),
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(MediaGenError::InvalidRequest(format!(
            "Confined file exceeds maximum size of {} bytes.",
            max_bytes
        )));
    }
    Ok((file, meta))
}

/// Read a bounded regular file strictly confined under `root`.
pub(crate) fn read_confined_file_under_root(
    root: &Path,
    segments: &[String],
    max_bytes: usize,
) -> Result<Vec<u8>, MediaGenError> {
    let (mut file, meta) = open_confined_file_under_root(root, segments, max_bytes)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    let mut handle = file.by_ref().take(max_bytes as u64 + 1);
    handle
        .read_to_end(&mut buf)
        .map_err(|_| MediaGenError::Storage("Failed to read confined file.".into()))?;
    if buf.len() > max_bytes {
        return Err(MediaGenError::InvalidRequest(format!(
            "Confined file exceeds maximum size of {} bytes.",
            max_bytes
        )));
    }
    Ok(buf)
}

#[cfg(unix)]
pub(crate) fn open_anchored_nofollow(
    root: &Path,
    segments: &[String],
) -> Result<File, MediaGenError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let canon_root = std::fs::canonicalize(root)
        .map_err(|_| MediaGenError::PathDenied("Workspace or blobs root does not exist.".into()))?;
    let root_c = CString::new(canon_root.as_os_str().as_encoded_bytes())
        .map_err(|_| MediaGenError::PathDenied("Invalid root path.".into()))?;
    // SAFETY: valid NUL-terminated path with read-only directory flags.
    let root_fd = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_fd < 0 {
        return Err(MediaGenError::PathDenied(
            "Could not open anchored media root.".into(),
        ));
    }
    // SAFETY: root_fd was freshly opened and checked >= 0.
    let mut dir_fd = unsafe { OwnedFd::from_raw_fd(root_fd) };

    let (dirs, file_part) = segments.split_at(segments.len() - 1);
    for seg in dirs {
        let seg_c = CString::new(seg.as_bytes())
            .map_err(|_| MediaGenError::PathDenied("Invalid directory segment.".into()))?;
        // SAFETY: dir_fd is open and seg_c is NUL-terminated.
        let next = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                seg_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next < 0 {
            return Err(MediaGenError::PathDenied(
                "Media input directory is missing or traverses a symlink.".into(),
            ));
        }
        // SAFETY: next was freshly opened and checked >= 0.
        dir_fd = unsafe { OwnedFd::from_raw_fd(next) };
    }

    let file_c = CString::new(file_part[0].as_bytes())
        .map_err(|_| MediaGenError::PathDenied("Invalid file segment.".into()))?;
    // SAFETY: dir_fd is open and file_c is NUL-terminated; O_NOFOLLOW blocks symlink targets and
    // O_NONBLOCK prevents hanging on FIFOs.
    let fd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            file_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(MediaGenError::PathDenied(
            "Media input file is missing or is a symbolic link.".into(),
        ));
    }
    // SAFETY: fd was freshly opened and checked >= 0.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(not(unix))]
pub(crate) fn open_anchored_nofollow(
    root: &Path,
    segments: &[String],
) -> Result<File, MediaGenError> {
    let canon_root = std::fs::canonicalize(root)
        .map_err(|_| MediaGenError::PathDenied("Workspace or blobs root does not exist.".into()))?;
    let mut target = canon_root.clone();
    for seg in segments {
        target.push(seg);
        let meta = std::fs::symlink_metadata(&target)
            .map_err(|_| MediaGenError::PathDenied("Media input file not found.".into()))?;
        #[cfg(windows)]
        let is_reparse = {
            use std::os::windows::fs::MetadataExt as _;
            (meta.file_attributes() & 0x0400) != 0
        };
        #[cfg(not(windows))]
        let is_reparse = false;
        if meta.file_type().is_symlink() || is_reparse {
            return Err(MediaGenError::PathDenied(
                "Media input may not traverse a symlink or reparse point.".into(),
            ));
        }
    }
    let canon_target = std::fs::canonicalize(&target)
        .map_err(|_| MediaGenError::PathDenied("Media input file not found.".into()))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(MediaGenError::PathDenied(
            "Media input resolves outside its anchored root.".into(),
        ));
    }
    File::open(&canon_target)
        .map_err(|_| MediaGenError::PathDenied("Could not open media input file.".into()))
}
