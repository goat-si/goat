//! Finding a named skill on disk and reading its `SKILL.md` without following symlinks
//! (split out of `skills/mod.rs`, no behavior change).

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use goat2_contracts::{
    GOAT_SKILL_NAME_PREFIX, GlobalSkillEntry, SkillSource, is_valid_skill_folder_name,
};
use sha2::{Digest, Sha256};

use super::frontmatter::{SkillFrontmatter, parse_skill_frontmatter};
use super::{DiscoveredSkillRoot, MAX_FILE, MAX_HEAD_SCAN, read_entries_lenient};

pub(super) struct FoundDiskSkill {
    pub(super) dir: PathBuf,
    pub(super) folder: String,
    pub(super) slug: Option<String>,
    pub(super) plugin_name: Option<String>,
    pub(super) confinement_boundary: Option<PathBuf>,
}

pub(super) fn is_disk_skill_disabled(
    disabled_global: &HashSet<&str>,
    raw_token: Option<&str>,
    token: &str,
    folder: &str,
    slug: Option<&str>,
    plugin_name: Option<&str>,
) -> bool {
    if raw_token.is_some_and(|raw| disabled_global.contains(raw))
        || disabled_global.contains(token)
        || disabled_global.contains(folder)
        || slug.is_some_and(|s| disabled_global.contains(s))
    {
        return true;
    }
    let goat_folder = format!("{GOAT_SKILL_NAME_PREFIX}{folder}");
    if disabled_global.contains(goat_folder.as_str()) {
        return true;
    }
    if token != folder {
        let goat_token = format!("{GOAT_SKILL_NAME_PREFIX}{token}");
        if disabled_global.contains(goat_token.as_str()) {
            return true;
        }
    }
    if let Some(s) = slug {
        let goat_slug = format!("{GOAT_SKILL_NAME_PREFIX}{s}");
        if disabled_global.contains(goat_slug.as_str()) {
            return true;
        }
    }
    if let Some(plugin) = plugin_name {
        if disabled_global.contains(format!("{plugin}:{folder}").as_str())
            || disabled_global.contains(format!("{plugin}:{token}").as_str())
        {
            return true;
        }
        if let Some(s) = slug
            && disabled_global.contains(format!("{plugin}:{s}").as_str())
        {
            return true;
        }
    }
    false
}

pub(super) fn dedup_aliases(aliases: &mut Vec<String>, primary_slug: &str) {
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(primary_slug.to_owned());
    aliases.retain(|alias| !alias.is_empty() && seen.insert(alias.clone()));
}

pub(super) fn merge_duplicate_entry(
    existing: &mut GlobalSkillEntry,
    duplicate_source: SkillSource,
    duplicate_slug: &str,
    duplicate_aliases: &[String],
) {
    if existing.source != Some(duplicate_source) {
        let also_in = existing.also_in.get_or_insert_with(Vec::new);
        if !also_in.contains(&duplicate_source) {
            also_in.push(duplicate_source);
        }
    }
    let primary_slug = existing
        .slug
        .as_deref()
        .unwrap_or(existing.name.as_str())
        .to_owned();
    let mut merged = existing.aliases.take().unwrap_or_default();
    if duplicate_slug != primary_slug {
        merged.push(duplicate_slug.to_owned());
    }
    merged.extend(duplicate_aliases.iter().cloned());
    dedup_aliases(&mut merged, &primary_slug);
    existing.aliases = (!merged.is_empty()).then_some(merged);
}

fn find_skill_in_root(token: &str, root: &DiscoveredSkillRoot) -> Option<FoundDiskSkill> {
    if !is_valid_skill_folder_name(token) {
        return None;
    }
    if let Some(ref boundary) = root.confinement_root {
        let Ok(canon_boundary) = fs::canonicalize(boundary) else {
            return None;
        };
        let Ok(root_real) = fs::canonicalize(&root.path) else {
            return None;
        };
        if !root_real.starts_with(&canon_boundary) {
            return None;
        }
    }

    // 1. Direct folder match `<root>/<token>/SKILL.md`.
    let direct_dir = root.path.join(token);
    if direct_dir.parent() == Some(root.path.as_path())
        && is_safe_skill_file(&direct_dir, root.confinement_root.as_deref())
    {
        let slug = if root.source == SkillSource::Goat {
            Some(format!("{GOAT_SKILL_NAME_PREFIX}{token}"))
        } else {
            read_skill_file_nofollow(&direct_dir, root.confinement_root.as_deref(), MAX_HEAD_SCAN)
                .ok()
                .and_then(|head| match parse_skill_frontmatter(&head) {
                    SkillFrontmatter::Parsed {
                        name: Some(fm_name),
                        ..
                    } if is_valid_skill_folder_name(&fm_name) => Some(fm_name),
                    _ => None,
                })
                .or_else(|| Some(token.to_owned()))
        };
        return Some(FoundDiskSkill {
            dir: direct_dir,
            folder: token.to_owned(),
            slug,
            plugin_name: root.plugin_name.clone(),
            confinement_boundary: root.confinement_root.clone(),
        });
    }

    // 2. Frontmatter `name:` match within this root (for non-Goat roots, e.g. plugin `skills/loop`
    //    declaring `name: cxc-loop`).
    if root.source != SkillSource::Goat {
        let mut entries = read_entries_lenient(&root.path);
        entries.sort();
        for folder in entries {
            if !is_valid_skill_folder_name(&folder) {
                continue;
            }
            let dir = root.path.join(&folder);
            if dir.parent() != Some(root.path.as_path())
                || !is_safe_skill_file(&dir, root.confinement_root.as_deref())
            {
                continue;
            }
            let Ok(head) =
                read_skill_file_nofollow(&dir, root.confinement_root.as_deref(), MAX_HEAD_SCAN)
            else {
                continue;
            };
            if let SkillFrontmatter::Parsed {
                name: Some(fm_name),
                ..
            } = parse_skill_frontmatter(&head)
                && fm_name == token
            {
                return Some(FoundDiskSkill {
                    dir,
                    folder,
                    slug: Some(fm_name),
                    plugin_name: root.plugin_name.clone(),
                    confinement_boundary: root.confinement_root.clone(),
                });
            }
        }
    }

    None
}

pub(super) fn find_plugin_skill_in_roots(
    plugin: &str,
    token: &str,
    roots: &[DiscoveredSkillRoot],
) -> Option<FoundDiskSkill> {
    for root in roots {
        if root.plugin_name.as_deref() != Some(plugin) {
            continue;
        }
        if let Some(found) = find_skill_in_root(token, root) {
            return Some(found);
        }
    }
    None
}

pub(super) fn find_skill_in_ordered_roots(
    token: &str,
    roots: &[DiscoveredSkillRoot],
    host_root: &Path,
) -> Option<FoundDiskSkill> {
    if !is_valid_skill_folder_name(token) {
        return None;
    }
    for root in roots {
        if let Some(found) = find_skill_in_root(token, root) {
            return Some(found);
        }
    }
    // Fall back to host-managed `<dataDir>/skills/<token>` if not already in `roots`.
    let dir = host_root.join(token);
    if dir.parent() == Some(host_root) && is_safe_skill_file(&dir, None) {
        return Some(FoundDiskSkill {
            dir,
            folder: token.to_owned(),
            slug: Some(format!("{GOAT_SKILL_NAME_PREFIX}{token}")),
            plugin_name: None,
            confinement_boundary: None,
        });
    }
    None
}

/// Checks that `<dir>/SKILL.md` is a non-symlink regular file whose canonical path stays within
/// `canonicalize(dir)` (and, when `confinement_boundary` is `Some`, within its canonical path).
pub(super) fn is_safe_skill_file(dir: &Path, confinement_boundary: Option<&Path>) -> bool {
    let Ok(canon_dir) = fs::canonicalize(dir) else {
        return false;
    };
    let canon_boundary = match confinement_boundary {
        Some(boundary) => {
            let Ok(real) = fs::canonicalize(boundary) else {
                return false;
            };
            if !canon_dir.starts_with(&real) {
                return false;
            }
            Some(real)
        }
        None => None,
    };
    let skill_md = dir.join("SKILL.md");
    let Ok(lmeta) = fs::symlink_metadata(&skill_md) else {
        return false;
    };
    if lmeta.file_type().is_symlink() || !lmeta.is_file() {
        return false;
    }
    let Ok(canon_file) = fs::canonicalize(&skill_md) else {
        return false;
    };
    if !canon_file.starts_with(&canon_dir) {
        return false;
    }
    if let Some(ref real) = canon_boundary
        && !canon_file.starts_with(real)
    {
        return false;
    }
    true
}

pub(super) struct SkillFileMeta {
    pub(super) head_text: String,
    pub(super) realpath: String,
    pub(super) content_hash: String,
}

fn sha256_prefix16(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
    )
}

fn read_skill_bytes_nofollow(
    dir: &Path,
    confinement_boundary: Option<&Path>,
    max_bytes: usize,
) -> io::Result<(Vec<u8>, PathBuf)> {
    if goat2_host_kit::workspace_policy::for_path(dir).untrusted_project {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let canon_dir = fs::canonicalize(dir)?;
    let canon_boundary = match confinement_boundary {
        Some(boundary) => {
            let real = fs::canonicalize(boundary)?;
            if !canon_dir.starts_with(&real) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Skill directory escapes confinement boundary",
                ));
            }
            Some(real)
        }
        None => None,
    };

    let path = dir.join("SKILL.md");
    let mut file = open_nofollow(&path)?;
    let stat = file.metadata()?;
    if !stat.is_file() {
        return Err(io::Error::other("Skill is not a regular file"));
    }
    let canon_file = fs::canonicalize(&path)?;
    if !canon_file.starts_with(&canon_dir) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Skill file escapes skill directory",
        ));
    }
    if let Some(ref real) = canon_boundary
        && !canon_file.starts_with(real)
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Skill file escapes confinement boundary",
        ));
    }

    let to_read = usize::try_from(stat.len())
        .unwrap_or(max_bytes)
        .min(max_bytes);
    let mut buf = vec![0u8; to_read];
    let mut total = 0usize;
    while total < buf.len() {
        let n = file.read(&mut buf[total..])?;
        if n == 0 {
            break;
        }
        total += n;
    }
    buf.truncate(total);
    Ok((buf, canon_file))
}

/// Reads `<dir>/SKILL.md` safely up to [MAX_FILE] bytes for inventory metadata:
/// returns UTF-8 frontmatter head (up to [MAX_HEAD_SCAN]), canonical `realpath`, and deterministic
/// 16-hex-char SHA-256 `content_hash`.
pub(super) fn read_skill_meta_nofollow(
    dir: &Path,
    confinement_boundary: Option<&Path>,
) -> io::Result<SkillFileMeta> {
    let (bytes, canon_file) = read_skill_bytes_nofollow(dir, confinement_boundary, MAX_FILE)?;
    let content_hash = sha256_prefix16(&bytes);
    let head_len = bytes.len().min(MAX_HEAD_SCAN);
    let head_text = String::from_utf8_lossy(&bytes[..head_len]).into_owned();
    Ok(SkillFileMeta {
        head_text,
        realpath: canon_file.to_string_lossy().into_owned(),
        content_hash,
    })
}

/// Reads `<dir>/SKILL.md` safely up to `max_bytes`:
/// - When `confinement_boundary` is `Some(boundary)`, requires canonicalized `dir` and `SKILL.md`
///   to remain strictly within canonical `boundary` (preventing symlink escapes out of an
///   untrusted repo or plugin root).
/// - Refuses symlinked `SKILL.md` files (`O_NOFOLLOW` on Unix to close TOCTOU; `symlink_metadata`
///   check on non-Unix) and verifies the resolved path stays inside canonical `dir`.
pub(super) fn read_skill_file_nofollow(
    dir: &Path,
    confinement_boundary: Option<&Path>,
    max_bytes: usize,
) -> io::Result<String> {
    let (bytes, _canon_file) = read_skill_bytes_nofollow(dir, confinement_boundary, max_bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(unix)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(not(unix))]
fn open_nofollow(path: &Path) -> io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Skill file must not be a symlink",
        ));
    }
    File::open(path)
}

/// Neutralizes case-insensitive `</goat_skill` closing tags inside untrusted skill bodies so a
/// skill file cannot break out of its `<goat_skill>` delimiter and inject unframed content.
pub(super) fn sanitize_skill_body(text: &str) -> String {
    const NEEDLE: &[u8] = b"</goat_skill";
    let bytes = text.as_bytes();
    if bytes.len() < NEEDLE.len() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut last = 0;
    while i + NEEDLE.len() <= bytes.len() {
        if bytes[i..i + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            out.push_str(&text[last..i]);
            out.push_str("&lt;");
            out.push_str(&text[i + 1..i + NEEDLE.len()]);
            i += NEEDLE.len();
            last = i;
        } else {
            // Advance by one UTF-8 character.
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[last..]);
    out
}
