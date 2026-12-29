//! Find skills on disk and read guides without following final symlinks.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use goat2_contracts::{GOAT_SKILL_NAME_PREFIX, GlobalSkillEntry, SkillSource};
use sha2::{Digest, Sha256};

use super::MAX_HEAD_SCAN;
use super::safe_fs::read_bounded_regular_file;

pub(super) struct FoundDiskSkill {
    pub(super) dir: PathBuf,
    pub(super) folder: String,
    pub(super) slug: Option<String>,
    pub(super) plugin_name: Option<String>,
    pub(super) confinement_boundary: Option<PathBuf>,
    pub(super) source: SkillSource,
}

/// Match disabled names regardless of filesystem case sensitivity.
pub(super) fn is_name_disabled(disabled: &HashSet<&str>, name: &str) -> bool {
    disabled.contains(name) || disabled.iter().any(|off| off.eq_ignore_ascii_case(name))
}

pub(super) fn is_disk_skill_disabled(
    disabled_global: &HashSet<&str>,
    raw_token: Option<&str>,
    token: &str,
    folder: &str,
    slug: Option<&str>,
    plugin_name: Option<&str>,
) -> bool {
    let names = [raw_token, Some(token), Some(folder), slug];
    names.into_iter().flatten().any(|name| {
        is_name_disabled(disabled_global, name)
            || is_name_disabled(disabled_global, &format!("{GOAT_SKILL_NAME_PREFIX}{name}"))
            || plugin_name.is_some_and(|plugin| {
                is_name_disabled(disabled_global, &format!("{plugin}:{name}"))
            })
    })
}

pub(super) fn dedup_aliases(aliases: &mut Vec<String>, primary_slug: &str) {
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert(primary_slug.to_owned());
    aliases.retain(|alias| !alias.is_empty() && seen.insert(alias.clone()));
}

pub(super) fn merge_duplicate_entry(
    existing: &mut GlobalSkillEntry,
    duplicate_source: SkillSource,
    duplicate_harness: Option<&str>,
    duplicate_slug: &str,
    duplicate_aliases: &[String],
) {
    if existing.source != Some(duplicate_source) {
        let also_in = existing.also_in.get_or_insert_with(Vec::new);
        if !also_in.contains(&duplicate_source) {
            also_in.push(duplicate_source);
        }
    }
    if let Some(harness) = duplicate_harness
        && existing.harness_id.as_deref() != Some(harness)
    {
        let also_in = existing.also_in_harnesses.get_or_insert_with(Vec::new);
        if !also_in.iter().any(|known| known == harness) {
            also_in.push(harness.to_owned());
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

/// The file of a skill: SKILL.md in its folder, or the skill itself when it is a single .md file.
pub(super) fn skill_file(skill: &Path) -> PathBuf {
    if skill.extension().is_some_and(|e| e == "md") && !skill.is_dir() {
        skill.to_path_buf()
    } else {
        skill.join("SKILL.md")
    }
}

/// Require a regular, unlinked guide inside its canonical directory and any boundary.
pub(super) fn is_safe_skill_file(skill: &Path, confinement_boundary: Option<&Path>) -> bool {
    let skill_md = skill_file(skill);
    let Some(dir) = skill_md.parent() else {
        return false;
    };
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
    skill: &Path,
    confinement_boundary: Option<&Path>,
    max_bytes: usize,
) -> io::Result<(Vec<u8>, PathBuf)> {
    let path = skill_file(skill);
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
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

    let read = read_bounded_regular_file(&path, max_bytes)?;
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

    Ok((read.bytes, canon_file))
}

/// Return a bounded UTF-8 header, canonical path and 16-digit hexadecimal SHA-256 prefix.
pub(super) fn read_skill_meta_nofollow(
    dir: &Path,
    confinement_boundary: Option<&Path>,
    max_bytes: usize,
) -> io::Result<SkillFileMeta> {
    let (bytes, canon_file) = read_skill_bytes_nofollow(dir, confinement_boundary, max_bytes)?;
    let content_hash = sha256_prefix16(&bytes);
    let head_len = bytes.len().min(MAX_HEAD_SCAN);
    let head_text = String::from_utf8_lossy(&bytes[..head_len]).into_owned();
    Ok(SkillFileMeta {
        head_text,
        realpath: canon_file.to_string_lossy().into_owned(),
        content_hash,
    })
}

/// Confine the directory and guide to any canonical boundary and the guide to its directory.
/// Reject final symlinks with `O_NOFOLLOW` on Unix or a metadata check elsewhere.
pub(super) fn read_skill_file_nofollow(
    dir: &Path,
    confinement_boundary: Option<&Path>,
    max_bytes: usize,
) -> io::Result<String> {
    let (bytes, _canon_file) = read_skill_bytes_nofollow(dir, confinement_boundary, max_bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Escape closing tags case-insensitively so untrusted content stays inside its skill block.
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
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out.push_str(&text[last..]);
    out
}
