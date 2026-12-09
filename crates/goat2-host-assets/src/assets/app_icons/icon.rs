//! Finding an app bundle's icon file and turning it into a bounded PNG.

use super::*;

pub(super) fn cache_filename_for_source(
    canonical_bundle: &Path,
    source: &IconSourceFile,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"goat2-native-app-icon-v1\0");
    hasher.update(canonical_bundle.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(source.canonical_path.to_string_lossy().as_bytes());
    hasher.update(b"\0");
    hasher.update(source.size.to_le_bytes());
    hasher.update(b"\0");
    hasher.update(source.mtime_nanos.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(68);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.push_str(".png");
    hex
}

pub(super) fn locate_bundle_icon_source(
    canonical_bundle: &Path,
    allow_subprocess: bool,
) -> Result<IconSourceFile, AppIconError> {
    let contents_dir = canonical_bundle.join("Contents");
    let contents_meta = fs::symlink_metadata(&contents_dir).map_err(|_| AppIconError::NotFound)?;
    if contents_meta.file_type().is_symlink() || !contents_meta.is_dir() {
        return Err(AppIconError::InvalidPath);
    }

    let resources_dir = contents_dir.join("Resources");
    let resources_meta =
        fs::symlink_metadata(&resources_dir).map_err(|_| AppIconError::NotFound)?;
    if resources_meta.file_type().is_symlink() || !resources_meta.is_dir() {
        return Err(AppIconError::InvalidPath);
    }
    let canonical_resources =
        fs::canonicalize(&resources_dir).map_err(|_| AppIconError::NotFound)?;
    if !canonical_resources.starts_with(canonical_bundle) {
        return Err(AppIconError::InvalidPath);
    }

    let plist_icons = read_info_plist_icon_names(&contents_dir, allow_subprocess);
    let bundle_stem = canonical_bundle
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_string);

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    let mut push_candidate = |name: String| {
        if !name.is_empty() && seen.insert(name.clone()) {
            candidates.push(name);
        }
    };

    for raw_name in plist_icons {
        let trimmed = raw_name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.ends_with(".icns") || lower.ends_with(".png") {
            push_candidate(trimmed.to_string());
        } else {
            push_candidate(format!("{trimmed}.icns"));
            push_candidate(format!("{trimmed}.png"));
            push_candidate(trimmed.to_string());
        }
    }

    push_candidate("AppIcon.icns".to_string());
    if let Some(ref stem) = bundle_stem {
        push_candidate(format!("{stem}.icns"));
    }
    push_candidate("AppIcon.png".to_string());
    if let Some(ref stem) = bundle_stem {
        push_candidate(format!("{stem}.png"));
    }

    for candidate in candidates {
        if let Some(source) = try_open_resource_icon(&canonical_resources, &candidate) {
            return Ok(source);
        }
    }

    // Bounded fallback scan of Contents/Resources/ for the first `.icns` (then `.png`).
    if let Ok(read_dir) = fs::read_dir(&canonical_resources) {
        let mut names: Vec<String> = read_dir
            .take(MAX_RESOURCES_SCAN_ENTRIES)
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        names.sort();
        for ext in [".icns", ".png"] {
            for name in &names {
                if name.to_ascii_lowercase().ends_with(ext)
                    && let Some(source) = try_open_resource_icon(&canonical_resources, name)
                {
                    return Ok(source);
                }
            }
        }
    }

    Err(AppIconError::NotFound)
}

pub(super) fn try_open_resource_icon(
    canonical_resources: &Path,
    candidate: &str,
) -> Option<IconSourceFile> {
    if candidate.is_empty()
        || candidate.len() > 256
        || candidate.contains('\0')
        || candidate.contains('\\')
        || candidate.starts_with('/')
        || candidate.chars().any(|c| c.is_control())
    {
        return None;
    }

    let rel = Path::new(candidate);
    let mut cursor = canonical_resources.to_path_buf();
    let comps: Vec<_> = rel.components().collect();
    if comps.is_empty() {
        return None;
    }
    for (idx, comp) in comps.iter().enumerate() {
        match comp {
            Component::Normal(part) => {
                cursor.push(part);
                let meta = fs::symlink_metadata(&cursor).ok()?;
                if meta.file_type().is_symlink() {
                    return None;
                }
                let is_last = idx + 1 == comps.len();
                if is_last {
                    if !meta.is_file() {
                        return None;
                    }
                } else if !meta.is_dir() {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let canonical_path = fs::canonicalize(&cursor).ok()?;
    if !canonical_path.starts_with(canonical_resources) {
        return None;
    }

    let mut file = open_regular_no_follow(&canonical_path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_ICON_SOURCE_BYTES as u64 {
        return None;
    }

    let mut header = [0u8; 8];
    let n = file.read(&mut header).ok()?;
    let kind = if n >= 4 && &header[..4] == b"icns" {
        IconSourceKind::Icns
    } else if n == 8 && header == PNG_MAGIC {
        IconSourceKind::Png
    } else {
        return None;
    };

    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    Some(IconSourceFile {
        canonical_path,
        size: meta.len(),
        mtime_nanos,
        kind,
    })
}

pub(super) const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Validates PNG structure (magic, `IHDR` dimensions `1..=4096`, intact chunks through `IEND`).
pub fn validate_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 33 || bytes[..8] != PNG_MAGIC {
        return None;
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) {
        return None;
    }

    let mut pos = 8usize;
    let mut chunks = 0usize;
    while pos + 12 <= bytes.len() && chunks < 4096 {
        chunks += 1;
        let len = u32::from_be_bytes(bytes[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &bytes[pos + 4..pos + 8];
        let next = pos.checked_add(12)?.checked_add(len)?;
        if next > bytes.len() {
            return None;
        }
        if kind == b"IEND" {
            return Some((width, height));
        }
        pos = next;
    }
    None
}

/// Extracts the best PNG chunk (preferring 64x64, then 128x128, then 32x32, bounded <= 256 KiB)
/// from an Apple `.icns` byte buffer without external dependencies.
pub fn extract_png_from_icns(icns: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    if icns.len() < 16 || &icns[..4] != b"icns" {
        return None;
    }
    let declared_len = u32::from_be_bytes(icns[4..8].try_into().ok()?) as usize;
    let limit = declared_len.min(icns.len());
    if limit < 16 {
        return None;
    }

    struct BestChunk<'a> {
        rank: u32,
        len: usize,
        width: u32,
        height: u32,
        bytes: &'a [u8],
    }

    let mut best: Option<BestChunk<'_>> = None;
    let mut pos = 8usize;
    let mut chunk_count = 0usize;

    while pos + 8 <= limit && chunk_count < MAX_ICNS_CHUNKS {
        chunk_count += 1;
        let ostype = &icns[pos..pos + 4];
        let chunk_len = u32::from_be_bytes(icns[pos + 4..pos + 8].try_into().ok()?) as usize;
        if chunk_len < 8 {
            break;
        }
        let Some(end) = pos.checked_add(chunk_len) else {
            break;
        };
        if end > limit {
            break;
        }
        let payload = &icns[pos + 8..end];
        pos = end;

        if payload.len() > MAX_ICON_OUTPUT_BYTES || !payload.starts_with(&PNG_MAGIC) {
            continue;
        }
        let Some((w, h)) = validate_png_dimensions(payload) else {
            continue;
        };
        let rank = icns_chunk_rank(ostype, w, h);
        let replace = match &best {
            None => true,
            Some(curr) => rank < curr.rank || (rank == curr.rank && payload.len() < curr.len),
        };
        if replace {
            best = Some(BestChunk {
                rank,
                len: payload.len(),
                width: w,
                height: h,
                bytes: payload,
            });
        }
    }

    best.map(|b| (b.bytes.to_vec(), b.width, b.height))
}

pub(super) fn icns_chunk_rank(ostype: &[u8], width: u32, height: u32) -> u32 {
    let dim = width.max(height);
    match (ostype, dim) {
        (b"icp6" | b"ic11", 64) | (_, 64) => 0,
        (b"ic07" | b"ic12", 128) | (_, 128) => 1,
        (b"icp5", 32) | (_, 32) => 2,
        (b"ic08" | b"ic13", 256) | (_, 256) => 3,
        (b"icp4", 16) | (_, 16) => 4,
        (b"ic09" | b"ic14", 512) | (_, 512) => 5,
        _ => 10 + dim.abs_diff(64),
    }
}

pub(super) fn extract_icon_png(
    source: &IconSourceFile,
    cache_dir: &Path,
    allow_subprocess: bool,
) -> Result<Vec<u8>, AppIconError> {
    let raw = read_bounded_no_follow(&source.canonical_path, MAX_ICON_SOURCE_BYTES)
        .map_err(|_| AppIconError::NotFound)?;
    let _ = cache_dir;

    match source.kind {
        IconSourceKind::Icns => {
            if let Some((png, w, h)) = extract_png_from_icns(&raw) {
                #[cfg(target_os = "macos")]
                if w > 128 || h > 128 {
                    if allow_subprocess {
                        if let Some(resized) =
                            convert_icon_via_sips(&source.canonical_path, cache_dir)
                        {
                            return Ok(resized);
                        }
                    } else {
                        // Do not cache oversized >128px PNGs in fast mode on macOS so on-demand
                        // resolution can downsample cleanly via `sips -z 64 64`.
                        return Err(AppIconError::NotFound);
                    }
                }
                let _ = (w, h, allow_subprocess);
                return Ok(png);
            }
            #[cfg(target_os = "macos")]
            if allow_subprocess
                && let Some(converted) = convert_icon_via_sips(&source.canonical_path, cache_dir)
            {
                return Ok(converted);
            }
            Err(AppIconError::NotFound)
        }
        IconSourceKind::Png => {
            if let Some((w, h)) = validate_png_dimensions(&raw) {
                #[cfg(target_os = "macos")]
                if w > 128 || h > 128 || raw.len() > MAX_ICON_OUTPUT_BYTES {
                    if allow_subprocess {
                        if let Some(resized) =
                            convert_icon_via_sips(&source.canonical_path, cache_dir)
                        {
                            return Ok(resized);
                        }
                    } else {
                        return Err(AppIconError::NotFound);
                    }
                }
                let _ = (w, h, allow_subprocess);
                if raw.len() <= MAX_ICON_OUTPUT_BYTES {
                    return Ok(raw);
                }
            }
            Err(AppIconError::Failed)
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn convert_icon_via_sips(src_path: &Path, cache_dir: &Path) -> Option<Vec<u8>> {
    use std::process::{Command, Stdio};

    ensure_cache_dir(cache_dir).ok()?;
    let nonce: u64 = rand::random();
    let out_path = cache_dir.join(format!(".sips-tmp-{}-{nonce:016x}.png", std::process::id()));

    let mut sips = Command::new("/usr/bin/sips");
    sips.args(["-s", "format", "png", "-z", "64", "64"])
        .arg(src_path)
        .arg("--out")
        .arg(&out_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| sips.spawn()).ok()?;

    let deadline = Instant::now() + SUBPROCESS_TIMEOUT;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let bytes = if exited_ok {
        read_bounded_no_follow(&out_path, MAX_ICON_OUTPUT_BYTES).ok()
    } else {
        None
    };
    let _ = fs::remove_file(&out_path);
    bytes.filter(|b| b.len() <= MAX_ICON_OUTPUT_BYTES && validate_png_dimensions(b).is_some())
}

#[cfg(target_os = "macos")]
pub(super) fn convert_plist_via_plutil(plist_path: &Path) -> Option<String> {
    use std::process::{Command, Stdio};

    let mut plutil = Command::new("/usr/bin/plutil");
    plutil
        .args(["-convert", "xml1", "-o", "-", "--"])
        .arg(plist_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| plutil.spawn()).ok()?;

    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut stdout)
            .take(MAX_INFO_PLIST_BYTES as u64)
            .read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + SUBPROCESS_TIMEOUT;
    let exited_ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };

    let bytes = reader.join().ok()?;
    if !exited_ok || bytes.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn open_regular_no_follow(path: &Path) -> std::io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

pub(super) fn read_bounded_no_follow(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut file = open_regular_no_follow(path)?;
    let meta = file.metadata()?;
    if meta.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file exceeds max bytes",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file exceeds max bytes",
        ));
    }
    Ok(buf)
}

pub(super) fn ensure_cache_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

pub(super) fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
