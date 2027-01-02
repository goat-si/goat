//! Reading workspace files: whole, anchored and paged reads.

use super::*;

/// A workspace file an asset URL may serve (P3-R asset service; v1 apps/server/src/assets/workspaceAssetFile.ts
/// `inspectCanonicalWorkspaceFile` @ 916b5ccc1b2): a path relative to the workspace that stays inside it (never
/// an absolute or `~` path: unlike a viewer read, an asset URL needs no token once minted, so it must never
/// reach a host file outside the workspace; review on fcb161bd0), whose real path is inside the real root,
/// outside `.git` and the host's data folder (its managed worktrees excepted), and a regular file. Used both
/// when minting and on every serve.
pub fn resolve_asset_file(cwd: &str, requested: &str, internal: Option<&Path>) -> Outcome<PathBuf> {
    if requested == "~" || requested.starts_with("~/") || requested.starts_with("~\\") {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
    let (absolute, _) = paths::resolve_within_root(&root, requested)
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    if in_git_folder(&absolute) {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    let guard = InternalGuard::new(internal)?;
    let allowed_network_root = is_network_path(&root).then_some(root.as_path());
    // Pre-canonicalize policy check: blocks sensitive paths (including missing files and dangling
    // symlinks) and host internals before `canonicalize`, eliminating existence/permission oracles.
    match guard.hits_candidate_for(
        &absolute,
        allowed_network_root,
        AccessPurpose::MediaAsset,
        None,
    ) {
        CandidateHit::Sensitive => return Err(FileFailure::SensitivePathBlocked),
        CandidateHit::Internal => return Err(FileFailure::WorkspacePathOutsideRoot),
        CandidateHit::None => {}
    }
    let real_root = fs::canonicalize(&root).or_else(failed)?;
    // A missing file fails like v1 readFile without allowMissing (realpath fails).
    let target = fs::canonicalize(&absolute).or_else(failed)?;
    if !inside(&real_root, &target)
        || target == real_root
        || in_git_folder(&target)
        || in_git_folder(&absolute)
    {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    if policy::is_sensitive_path(&absolute, AccessPurpose::MediaAsset)
        || policy::is_sensitive_path(&target, AccessPurpose::MediaAsset)
    {
        return Err(FileFailure::SensitivePathBlocked);
    }
    if guard.is_blocked_resolved(&target) {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    if !fs::metadata(&target).is_ok_and(|m| m.is_file()) {
        return Err(FileFailure::PathNotFile);
    }
    Ok(target)
}

/// The workspace file an asset URL serves, resolved by [resolve_asset_file] and opened for reading
/// (P3-R asset route). On Unix it is opened from the held workspace root one name at a time without
/// following links, so a folder swapped for a link between the check and the open is refused instead
/// of followed (reviews on fcb161bd0 and 91738bfb8). Returns the file and its resolved path.
pub(crate) fn open_asset_file(
    cwd: &str,
    requested: &str,
    internal: Option<&Path>,
) -> Outcome<(File, PathBuf)> {
    let target = resolve_asset_file(cwd, requested, internal)?;
    #[cfg(unix)]
    let file = {
        let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
        let (real_root, held) = crate::files::anchored::hold_root(&root).or_else(failed)?;
        let relative = target
            .strip_prefix(&real_root)
            .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
        crate::files::anchored::open_file_in(&held, relative).map_err(|e| {
            match e.raw_os_error() {
                Some(libc::ELOOP | libc::ENOTDIR) => FileFailure::ResolvedPathOutsideRoot,
                _ => FileFailure::OperationFailed,
            }
        })?
    };
    #[cfg(not(unix))]
    let file = open_read(&target).or_else(failed)?;
    if !file.metadata().or_else(failed)?.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    Ok((file, target))
}

/// Reads a workspace file (v1 `readFile`), or one page of it when `range` is given (v1
/// `readFilePage` rules: the page starts on a character boundary and ends on one).
/// `internal` is the host's own data folder, never readable except managed worktrees and explicit
/// user-readable zones.
pub fn read(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    read_with_scope(
        cwd,
        requested,
        allow_missing,
        range,
        internal,
        None,
        escaped_budget,
    )
}

use crate::assets::youtube::{
    FileSliceOptions, MultimodalRouteKind, YouTubeMultimodalError, YouTubeMultimodalPassThrough,
    is_youtube_candidate, is_youtube_host_http_url, resolve_youtube_multimodal_passthrough,
    validate_youtube_url,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadTargetOutcome {
    WorkspaceFile(WorkspaceFile),
    YouTubePassThrough(YouTubeMultimodalPassThrough),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadTargetError {
    File(FileFailure),
    YouTube(YouTubeMultimodalError),
}

/// Multimodal-compatible read route: returns a validated native YouTube pass-through for
/// public/unlisted YouTube URLs (explicitly rejecting file-only byte/line slice options), or
/// delegates local paths and `git://` addresses to [`read_with_scope`].
#[allow(clippy::too_many_arguments)] // reason: mirrors read_with_scope plus optional file slice options for YouTube rejection
pub fn read_or_youtube_passthrough(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    slice_options: Option<&FileSliceOptions>,
    internal: Option<&Path>,
    scope: Option<&ThreadInternalScope>,
    escaped_budget: usize,
) -> Result<ReadTargetOutcome, ReadTargetError> {
    if is_youtube_candidate(requested) {
        let effective_slices = slice_options
            .cloned()
            .unwrap_or_default()
            .merge_workspace_range(range);
        return resolve_youtube_multimodal_passthrough(
            requested,
            &effective_slices,
            MultimodalRouteKind::MultimodalRead,
        )
        .map(ReadTargetOutcome::YouTubePassThrough)
        .map_err(ReadTargetError::YouTube);
    }
    read_with_scope(
        cwd,
        requested,
        allow_missing,
        range,
        internal,
        scope,
        escaped_budget,
    )
    .map(ReadTargetOutcome::WorkspaceFile)
    .map_err(ReadTargetError::File)
}

/// [read] with an optional thread-scoped internal read policy (enabling read-only access to the
/// requesting thread's own `artifacts/` and live Antigravity `brain/` directory), bounded by the
/// default file-read timeout and session-scoped timed-out-path suppressor.
pub fn read_with_scope(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    scope: Option<&ThreadInternalScope>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let suppressor = crate::files::timeout_guard::TimedOutPathSuppressor::shared();
    read_with_scope_bounded(
        cwd,
        requested,
        allow_missing,
        range,
        internal,
        scope,
        escaped_budget,
        &suppressor,
        crate::files::timeout_guard::DEFAULT_FILE_READ_TIMEOUT,
    )
}

/// Like [`read_with_scope`] with an explicit session-scoped [`crate::files::timeout_guard::TimedOutPathSuppressor`]
/// and wall-clock timeout bound.
#[allow(clippy::too_many_arguments)] // -- mirrors read_with_scope plus explicit timeout/suppressor seam
pub fn read_with_scope_bounded(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    scope: Option<&ThreadInternalScope>,
    escaped_budget: usize,
    suppressor: &crate::files::timeout_guard::TimedOutPathSuppressor,
    timeout: std::time::Duration,
) -> Outcome<WorkspaceFile> {
    if git_uri::is_git_uri(requested) {
        // `git_uri::read` already enforces its own dedicated git subprocess timeout budgets
        // (up to 60s total / 30s per patch), so it must not trip the short file-read suppressor
        // or suppress the workspace root.
        return git_uri::read(cwd, requested, range, internal, escaped_budget);
    }
    if is_youtube_host_http_url(requested) {
        validate_youtube_url(requested).map_err(|_| FileFailure::InvalidYouTubeUrl)?;
        if range.is_some() {
            return Err(FileFailure::YouTubeSliceOptionsUnsupported);
        }
        return Err(FileFailure::UnsupportedMedia);
    }
    let target = crate::files::timeout_guard::lexical_target_key(cwd, requested);
    let scope_root = crate::files::timeout_guard::lexical_target_key(cwd, "");
    let cwd_owned = cwd.to_owned();
    let req_owned = requested.to_owned();
    let internal_owned = internal.map(Path::to_path_buf);
    let scope_owned = scope.cloned();
    suppressor
        .run_bounded_in_scope(&scope_root, &target, timeout, move || {
            read_with_scope_inner(
                &cwd_owned,
                &req_owned,
                allow_missing,
                range,
                internal_owned.as_deref(),
                scope_owned.as_ref(),
                escaped_budget,
            )
        })
        .unwrap_or_else(|err| match err {
            crate::files::timeout_guard::BoundedOpError::Suppressed
            | crate::files::timeout_guard::BoundedOpError::TimedOut
            | crate::files::timeout_guard::BoundedOpError::Busy => Err(FileFailure::TimedOut),
            crate::files::timeout_guard::BoundedOpError::Disconnected => {
                Err(FileFailure::OperationFailed)
            }
        })
}

fn read_with_scope_inner(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    scope: Option<&ThreadInternalScope>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let guard = InternalGuard::new(internal)?;
    let (relative, target) = resolve_read_target(cwd, requested, allow_missing, &guard, scope)?;
    let Some(target) = target else {
        return Ok(absent(relative));
    };
    if guard.is_blocked_resolved_for(&target, AccessPurpose::ExternalDocumentRead, scope) {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let mut file = match open_read(&target) {
        Ok(file) => file,
        Err(e) if allow_missing && not_found(&e) => return Ok(absent(relative)),
        Err(e) => return io_failed(e),
    };
    let before = file.metadata().or_else(failed)?;
    if !before.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    match range {
        None => read_whole(&mut file, before.len(), relative, escaped_budget),
        Some(range) => read_page(&mut file, &before, range, relative, escaped_budget),
    }
}

/// Reads `relative` under the workspace `root` for an agent that already checked the path (MCP
/// `workspace.read`, lane P5-M), with no window between check and open on Unix: the root is held
/// ([crate::files::anchored::hold_root]) and the file opened one name at a time without following links,
/// so a link swapped in on the file or any folder on the way fails instead of leading outside the
/// workspace or into `.git`. Then the same decoding as [read] (whole file, or one page with
/// `range`). `relative` holds plain names only (no `..`, `.`, absolute path, or `.git` part).
/// Refusals: a bad name or the host's own data folder (by identity on Unix, whatever the spelling)
/// `WorkspacePathOutsideRoot`; a link, or a
/// non-folder, on the way `ResolvedPathOutsideRoot`; a missing file or folder `DeletedOnDisk`; not
/// a regular file `PathNotFile`. Other platforms open the named path after the same name checks
/// (the Windows residual of [crate::files::anchored]).
pub fn read_anchored(
    root: &Path,
    relative: &str,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let suppressor = crate::files::timeout_guard::TimedOutPathSuppressor::shared();
    read_anchored_bounded(
        root,
        relative,
        range,
        internal,
        escaped_budget,
        &suppressor,
        crate::files::timeout_guard::DEFAULT_FILE_READ_TIMEOUT,
    )
}

/// Like [`read_anchored`] with an explicit session-scoped suppressor and wall-clock timeout bound.
pub fn read_anchored_bounded(
    root: &Path,
    relative: &str,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
    suppressor: &crate::files::timeout_guard::TimedOutPathSuppressor,
    timeout: std::time::Duration,
) -> Outcome<WorkspaceFile> {
    let parts: Vec<&str> = relative.split('/').collect();
    if relative.is_empty()
        || Path::new(relative).is_absolute()
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == ".." || is_git_metadata_name(p))
        || (cfg!(windows) && relative.contains(['\\', ':']))
    {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let target = paths::lexical(&root.join(relative));
    let scope_root = paths::lexical(root);
    let root_owned = root.to_path_buf();
    let rel_owned = relative.to_owned();
    let internal_owned = internal.map(Path::to_path_buf);
    suppressor
        .run_bounded_in_scope(&scope_root, &target, timeout, move || {
            read_anchored_inner(
                &root_owned,
                &rel_owned,
                range,
                internal_owned.as_deref(),
                escaped_budget,
            )
        })
        .unwrap_or_else(|err| match err {
            crate::files::timeout_guard::BoundedOpError::Suppressed
            | crate::files::timeout_guard::BoundedOpError::TimedOut
            | crate::files::timeout_guard::BoundedOpError::Busy => Err(FileFailure::TimedOut),
            crate::files::timeout_guard::BoundedOpError::Disconnected => {
                Err(FileFailure::OperationFailed)
            }
        })
}

fn read_anchored_inner(
    root: &Path,
    relative: &str,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let guard = InternalGuard::new(internal)?;
    // Unix: the host data folder is refused by identity (device and inode), never by spelling: a
    // case- or normalization-insensitive volume opens it under another spelling of its name (review
    // on c9ac0aeee). Every folder opened on the way, the held root included, is compared with it.
    #[cfg(unix)]
    let mut file = {
        let parts: Vec<&str> = relative.split('/').collect();
        use crate::files::anchored::{hold_root, identity_of, open_dir_at, open_file_at};
        let refuse = |e: io::Error| match e.raw_os_error() {
            Some(libc::ENOENT) => FileFailure::DeletedOnDisk,
            Some(libc::EACCES | libc::EPERM) => FileFailure::PermissionDenied,
            Some(libc::ELOOP | libc::ENOTDIR) => FileFailure::ResolvedPathOutsideRoot,
            _ => FileFailure::OperationFailed,
        };
        let (real_root, held) = hold_root(root).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => FileFailure::DeletedOnDisk,
            io::ErrorKind::PermissionDenied => FileFailure::PermissionDenied,
            _ => FileFailure::OperationFailed,
        })?;
        // A root inside a managed worktree never passes through the data folder itself on a walk
        // down (no "..", no links), so only a root in the rest of the data folder is refused here.
        if guard.is_blocked_resolved(&real_root) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let avoid = guard.data_id();
        if avoid.is_some() && identity_of(&held).ok() == avoid {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let mut dir = held;
        for segment in &parts[..parts.len() - 1] {
            dir = open_dir_at(&dir, std::ffi::OsStr::new(segment)).map_err(refuse)?;
            if avoid.is_some() && identity_of(&dir).ok() == avoid {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
        }
        let last = parts[parts.len() - 1];
        open_file_at(&dir, std::ffi::OsStr::new(last)).map_err(refuse)?
    };
    #[cfg(not(unix))]
    let mut file = {
        let real_root = fs::canonicalize(root).or_else(io_failed)?;
        if guard.is_blocked_resolved(&real_root) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let joined = real_root.join(Path::new(relative));
        let real = fs::canonicalize(&joined).map_err(|e| {
            if not_found(&e) && fs::symlink_metadata(&joined).is_ok() {
                FileFailure::OperationFailed
            } else {
                match e.kind() {
                    io::ErrorKind::NotFound => FileFailure::DeletedOnDisk,
                    io::ErrorKind::PermissionDenied => FileFailure::PermissionDenied,
                    _ => FileFailure::OperationFailed,
                }
            }
        })?;
        if !inside(&real_root, &real) || in_git_folder(&real) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        // Refuse both direct internal targets and a root above the data folder stepping through it.
        if guard.is_blocked_resolved(&real)
            || (matches!(guard.place(&real_root), InternalPlace::Outside)
                && !matches!(guard.place(&real), InternalPlace::Outside))
        {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        open_read(&real).or_else(io_failed)?
    };
    read_opened(&mut file, relative, range, escaped_budget)
}

/// The end of [read_anchored], for a file that was opened as `relative` already.
pub fn read_opened(
    file: &mut File,
    relative: &str,
    range: Option<WorkspaceFileRange>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let before = file.metadata().or_else(failed)?;
    if !before.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    let shown = relative.to_owned();
    match range {
        None => read_whole(file, before.len(), shown, escaped_budget),
        Some(range) => read_page(file, &before, range, shown, escaped_budget),
    }
}

pub(super) fn read_up_to(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

pub(super) fn read_whole(
    file: &mut File,
    size: u64,
    relative: String,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let want = size.min(READ_MAX_BYTES) as usize;
    let mut bytes = vec![0u8; want];
    let got = read_up_to(file, &mut bytes).or_else(failed)?;
    bytes.truncate(got);
    if bytes.contains(&0) {
        return Err(FileFailure::BinaryFile);
    }
    if got as u64 == size
        && let Some(decoded) = preview::korean(&bytes)
    {
        return preview::render(&bytes, &decoded, relative, None, escaped_budget);
    }
    // v1's decoder takes the BOM as a mark, not text.
    let bom = bytes.starts_with(BOM);
    let skip = if bom { BOM.len() } else { 0 };
    let at_end = got as u64 == size;
    let (contents, used, valid) = fill(&bytes[skip..], at_end, usize::MAX, escaped_budget);
    let consumed = (skip + used) as u64;
    let truncated = consumed < size;
    let encoding = if valid {
        WorkspaceTextEncoding::Utf8
    } else {
        WorkspaceTextEncoding::Unsupported
    };
    let format = text_format(&contents, encoding, bom);
    Ok(WorkspaceFile {
        relative_path: relative,
        version: (!truncated).then(|| version_of(&bytes)),
        contents,
        byte_length: size,
        truncated,
        text_format: Some(format),
        exists: Some(true),
        // Where to continue when the answer stopped early (the cap, or the frame bound).
        offset: truncated.then_some(0),
        next_offset: truncated.then_some(consumed),
    })
}

/// The escaped-contents budget of a read answer for `req_id` (lane C review on 2c8a37e): the whole
/// frame stays under [limits::WS_MAX_CLIENT_MESSAGE_BYTES] with a margin, whatever the request id
/// and the file hold. `None` when the answer could not carry any text (`payload_too_large`).
pub fn read_budget(req_id: &str) -> Option<usize> {
    // Every other field of the answer, escaped at worst: the path (WORKSPACE_FILE_PATH_MAX_UTF16
    // UTF-16 units, 6 bytes each), the version (128 bytes), the text format, numbers and keys.
    const OTHER_FIELDS: usize = limits::WORKSPACE_FILE_PATH_MAX_UTF16 * 6 + 128 * 6 + 2048;
    const MARGIN: usize = 64 * 1024;
    let envelope = req_id.chars().map(escaped_len).sum::<usize>() + OTHER_FIELDS + MARGIN;
    limits::WS_MAX_CLIENT_MESSAGE_BYTES
        .checked_sub(envelope)
        .filter(|budget| *budget >= 64)
}

/// How many bytes `c` takes in a JSON string as serde_json writes it.
pub(super) fn escaped_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

/// Text decoded from `bytes` under every bound at once (lane C review on 2c8a37e): at most
/// `source_cap` source bytes, at most [limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] decoded bytes and at
/// most `escaped_budget` bytes once JSON-escaped. Invalid UTF-8 decodes as U+FFFD per invalid run, as
/// v1's lossy fallback (`TextDecoder` without `fatal`); a character cut at the very end of a capped
/// read is dropped (v1's streaming decode). Returns the text, the source bytes it covers, and whether
/// all of them were valid UTF-8.
pub(super) fn fill(
    bytes: &[u8],
    at_end_of_file: bool,
    source_cap: usize,
    escaped_budget: usize,
) -> (String, usize, bool) {
    let decoded_cap = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
    let mut out = String::new();
    let (mut consumed, mut escaped, mut valid) = (0usize, 0usize, true);
    let chunks: Vec<_> = bytes.utf8_chunks().collect();
    let last = chunks.len().saturating_sub(1);
    'chunks: for (i, chunk) in chunks.iter().enumerate() {
        for c in chunk.valid().chars() {
            let (size, cost) = (c.len_utf8(), escaped_len(c));
            if consumed + size > source_cap
                || out.len() + size > decoded_cap
                || escaped + cost > escaped_budget
            {
                break 'chunks;
            }
            out.push(c);
            consumed += size;
            escaped += cost;
        }
        let invalid = chunk.invalid();
        if invalid.is_empty() {
            continue;
        }
        // An incomplete character at the end of what was read, with more of the file after it.
        if i == last && !at_end_of_file && invalid.len() < 4 && utf8_tail_cut(invalid) == 0 {
            break;
        }
        let replacement = '\u{fffd}';
        if consumed + invalid.len() > source_cap
            || out.len() + replacement.len_utf8() > decoded_cap
            || escaped + escaped_len(replacement) > escaped_budget
        {
            break;
        }
        out.push(replacement);
        consumed += invalid.len();
        escaped += escaped_len(replacement);
        valid = false;
    }
    (out, consumed, valid)
}

/// Where a trailing, incomplete UTF-8 sequence starts (the whole length when there is none).
pub(super) fn utf8_tail_cut(bytes: &[u8]) -> usize {
    let mut start = bytes.len();
    for back in 1..=3.min(bytes.len()) {
        let b = bytes[bytes.len() - back];
        if b & 0xc0 != 0x80 {
            let need = if b >= 0xf0 {
                4
            } else if b >= 0xe0 {
                3
            } else if b >= 0xc0 {
                2
            } else {
                1
            };
            if need > back {
                start = bytes.len() - back;
            }
            break;
        }
    }
    start
}

#[cfg(unix)]
pub(super) fn same_file_state(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
#[cfg(not(unix))]
pub(super) fn same_file_state(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// Whether \`offset\` falls inside a valid multibyte character: a lead byte up to three bytes before
/// it whose sequence, all continuation bytes, reaches past \`offset\`.
pub(super) fn splits_character(file: &mut File, offset: u64) -> Outcome<bool> {
    let back = offset.min(3) as usize;
    if back == 0 {
        return Ok(false);
    }
    let mut before = [0u8; 3];
    file.seek(SeekFrom::Start(offset - back as u64))
        .or_else(failed)?;
    let got = read_up_to(file, &mut before[..back]).or_else(failed)?;
    let before = &before[..got];
    for distance in 1..=before.len() {
        let byte = before[before.len() - distance];
        if byte & 0xc0 == 0x80 {
            continue;
        }
        let need = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Ok(false),
        };
        return Ok(need > distance);
    }
    Ok(false)
}

/// v1 `readFilePage` (readFilePage.ts:8-84) with the client's byte range: the page starts on a
/// character boundary and ends on one; text v1 could not decode comes back lossy, marked
/// `unsupported` (lane C ruling: v1's whole-file rule for pages too).
pub(super) fn read_page(
    file: &mut File,
    before: &fs::Metadata,
    range: WorkspaceFileRange,
    relative: String,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let size = before.len();
    let offset = range.offset;
    if offset > size {
        return Err(FileFailure::OperationFailed);
    }
    let length = (range.length as usize).min(limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES);
    // Four bytes past the page tell whether its last character continues.
    let want = ((length + 4) as u64).min(size - offset) as usize;
    let mut bytes = vec![0u8; want];
    file.seek(SeekFrom::Start(offset)).or_else(failed)?;
    let got = read_up_to(file, &mut bytes).or_else(failed)?;
    bytes.truncate(got);
    if bytes.contains(&0) {
        return Err(FileFailure::BinaryFile);
    }
    // A CP949 trail byte may itself be ASCII. Check the preceding byte before skipping
    // detection, so a range cannot expose half a Korean syllable as an ASCII letter.
    let maybe_trail = if size <= READ_MAX_BYTES
        && offset > 0
        && bytes.first().is_some_and(u8::is_ascii_alphabetic)
    {
        file.seek(SeekFrom::Start(offset - 1)).or_else(failed)?;
        let mut previous = [0];
        file.read_exact(&mut previous).or_else(failed)?;
        !previous[0].is_ascii()
    } else {
        false
    };
    if size <= READ_MAX_BYTES && (maybe_trail || !bytes.is_ascii()) {
        let mut full = Vec::new();
        let source = if offset == 0 && got as u64 == size {
            &bytes
        } else {
            file.rewind().or_else(failed)?;
            full.resize(size as usize, 0);
            if read_up_to(file, &mut full).or_else(failed)? != full.len() {
                return Err(FileFailure::ChangedOnDisk);
            }
            &full
        };
        if let Some(decoded) = preview::korean(source) {
            if !same_file_state(before, &file.metadata().or_else(failed)?) {
                return Err(FileFailure::ChangedOnDisk);
            }
            return preview::render(source, &decoded, relative, Some(range), escaped_budget);
        }
    }
    if bytes.first().is_some_and(|b| b & 0xc0 == 0x80) && splits_character(file, offset)? {
        // The offset is inside a valid character. A stray continuation byte is not: it decodes
        // lossily below, so paging always moves on (lane C review on be147f7).
        return Err(FileFailure::OperationFailed);
    }
    let bom = offset == 0 && bytes.starts_with(BOM);
    let skip = if bom { BOM.len() } else { 0 };
    let at_end = offset + got as u64 == size;
    let (contents, used, valid) = fill(
        &bytes[skip..],
        at_end,
        length.saturating_sub(skip),
        escaped_budget,
    );
    let consumed = skip + used;
    if consumed == 0 && !bytes.is_empty() {
        // The page is smaller than the next character.
        return Err(FileFailure::OperationFailed);
    }
    let after = file.metadata().or_else(failed)?;
    if !same_file_state(before, &after) {
        return Err(FileFailure::ChangedOnDisk);
    }
    let next = offset + consumed as u64;
    let eof = next == size;
    let encoding = if valid {
        WorkspaceTextEncoding::Utf8
    } else {
        WorkspaceTextEncoding::Unsupported
    };
    Ok(WorkspaceFile {
        relative_path: relative,
        version: (offset == 0 && eof && size <= READ_MAX_BYTES)
            .then(|| version_of(&bytes[..consumed])),
        text_format: Some(text_format(&contents, encoding, bom)),
        contents,
        byte_length: size,
        truncated: !eof,
        exists: Some(true),
        offset: Some(offset),
        next_offset: Some(next),
    })
}

// ---------------------------------------------------------------------------------------------
// Writes

/// v1 `isGitMetadataName` (WorkspaceFileSystem.ts:73-76): NTFS reaches `.git` through trailing dots
/// or spaces, stream suffixes and `GIT~1`.
pub(crate) fn is_git_metadata_name(segment: &str) -> bool {
    let name = segment.split(':').next().unwrap_or("");
    let name = name.trim_end_matches(['.', ' ']).to_uppercase();
    name == ".GIT" || name == "GIT~1"
}

/// v1 `isInGitFolder` (:264-286): inside a Git folder, a renamed bare repository included (its
/// config and hooks can run code). Stops at a linked worktree's `.git` file. A folder that cannot
/// be checked counts as one, so the write is refused.
pub(super) fn in_git_folder(path: &Path) -> bool {
    if path
        .components()
        .any(|c| matches!(c, Component::Normal(n) if is_git_metadata_name(&n.to_string_lossy())))
    {
        return true;
    }
    let present = |p: PathBuf| -> Result<Option<fs::Metadata>, ()> {
        match fs::symlink_metadata(&p) {
            Ok(m) => Ok(Some(m)),
            Err(e) if not_found(&e) || e.raw_os_error() == Some(libc_enotdir()) => Ok(None),
            Err(_) => Err(()),
        }
    };
    let mut folder = path.parent();
    while let Some(dir) = folder {
        let checked = (|| -> Result<Option<bool>, ()> {
            let head = present(dir.join("HEAD"))?;
            let commondir = present(dir.join("commondir"))?;
            let objects = present(dir.join("objects"))?;
            let refs = present(dir.join("refs"))?;
            let dot_git = present(dir.join(".git"))?;
            if head.is_some() && (commondir.is_some() || (objects.is_some() && refs.is_some())) {
                return Ok(Some(true));
            }
            if dot_git.is_some_and(|m| m.is_file()) {
                return Ok(Some(false));
            }
            Ok(None)
        })();
        match checked {
            Ok(Some(answer)) => return answer,
            Ok(None) => {}
            Err(()) => return true,
        }
        folder = dir.parent();
    }
    false
}

#[cfg(unix)]
pub(super) fn libc_enotdir() -> i32 {
    libc::ENOTDIR
}
#[cfg(unix)]
pub(super) fn libc_eloop() -> i32 {
    libc::ELOOP
}
#[cfg(not(unix))]
pub(super) fn libc_eloop() -> i32 {
    -1
}
#[cfg(not(unix))]
pub(super) fn libc_enotdir() -> i32 {
    -1
}
