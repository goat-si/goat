//! Host-managed global skills inventory (`<dataDir>/skills/<folder>/SKILL.md`).
//!
//! Port of GOAT v1 `apps/server/src/skills/GlobalSkills.ts` @ `916b5ccc1b2`:
//! - Folder regex: `^[a-z0-9][a-z0-9-]{0,63}$`
//! - Bounds: `MAX_SCAN = 200`, `MAX_HEAD_SCAN = 16 KiB`, `MAX_FILE = 128 KiB`,
//!   `MAX_SKILL = 24_000`, `MAX_TOTAL = 48_000`, `MAX_SKILLS_PER_TURN = 8`
//! - `list`: reads up to 16 KiB head of `<root>/<folder>/SKILL.md` and parses frontmatter
//! - `remove`: strict folder-name validation (no path traversal) + `symlink_metadata` (`lstat`) so
//!   symlinks unlink cleanly without deleting external target directories
//! - `read_for_turn`: builds bounded `<goat_skill>` blocks + truncation/omission notice

pub mod frontmatter;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use goat2_contracts::{
    GOAT_SKILL_NAME_PREFIX, GOAT_SKILL_SCOPE, GlobalSkillEntry, GlobalSkillsInventory,
    is_goat_skill_name, is_valid_skill_folder_name,
};

use self::frontmatter::{SkillFrontmatter, parse_skill_frontmatter};

/// Maximum directory entries scanned in `<dataDir>/skills` (v1 `MAX_SCAN`).
pub const MAX_SCAN: usize = 200;
/// Maximum bytes read from `SKILL.md` during inventory listing (v1 `16 * 1024`).
pub const MAX_HEAD_SCAN: usize = 16 * 1024;
/// Maximum bytes read from `SKILL.md` when loading a skill for a turn (v1 `MAX_FILE`).
pub const MAX_FILE: usize = 128 * 1024;
/// Maximum UTF-16 code units per skill body in a turn prompt (v1 `MAX_SKILL`).
pub const MAX_SKILL: usize = 24_000;
/// Maximum total UTF-16 code units across all skill blocks + notice in a turn (v1 `MAX_TOTAL`).
pub const MAX_TOTAL: usize = 48_000;
/// Maximum distinct global skills attached to one turn (v1 `.slice(0, 8)`).
pub const MAX_SKILLS_PER_TURN: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum GlobalSkillError {
    #[error("Invalid global skill name")]
    InvalidName,
    #[error("Invalid global skill path")]
    InvalidPath,
    #[error("Skill not found")]
    NotFound,
    #[error("Skill is not a directory")]
    NotADirectory,
    #[error("Failed to read global skills directory: {0}")]
    Io(#[from] io::Error),
}

/// Manages `<dataDir>/skills` on the local host.
#[derive(Debug, Clone)]
pub struct GlobalSkills {
    root: PathBuf,
}

impl GlobalSkills {
    pub fn new(global_skills_dir: impl Into<PathBuf>) -> Self {
        Self {
            root: global_skills_dir.into(),
        }
    }

    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self::new(data_dir.join("skills"))
    }

    pub fn dir(&self) -> &Path {
        &self.root
    }

    /// Scans `<dataDir>/skills` and returns every valid skill folder containing a regular
    /// `SKILL.md` file, with `enabled` resolved against `disabled`.
    pub fn list(&self, disabled: &[String]) -> Result<GlobalSkillsInventory, GlobalSkillError> {
        let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
        let mut entries = read_entries(&self.root)?;
        entries.sort();

        let mut skills = Vec::new();
        for folder in entries {
            if !is_valid_skill_folder_name(&folder) {
                continue;
            }
            let dir = self.root.join(&folder);
            let Some(contents) = read_head(&dir.join("SKILL.md"), MAX_HEAD_SCAN).ok() else {
                continue;
            };
            let fm = parse_skill_frontmatter(&contents);
            let name = format!("{GOAT_SKILL_NAME_PREFIX}{folder}");
            let enabled = !disabled_set.contains(name.as_str());
            let (display_name, description, user_invocation_only, user_invocable) = match fm {
                SkillFrontmatter::Parsed {
                    name,
                    description,
                    user_invocation_only,
                    user_invocable,
                } => (name, description, user_invocation_only, user_invocable),
                SkillFrontmatter::Missing | SkillFrontmatter::Malformed => (None, None, None, None),
            };
            skills.push(GlobalSkillEntry {
                name,
                path: dir.to_string_lossy().into_owned(),
                scope: GOAT_SKILL_SCOPE.to_owned(),
                enabled,
                display_name,
                description,
                user_invocation_only,
                user_invocable,
            });
        }

        Ok(GlobalSkillsInventory {
            global_skills_dir: self.root.to_string_lossy().into_owned(),
            skills,
        })
    }

    /// Removes one global skill (`goat:<folder>`) from `<dataDir>/skills`.
    ///
    /// Uses `fs::symlink_metadata` (`lstat`) so symlinks are unlinked without touching external
    /// target directories. Rejects invalid names and any path traversal.
    pub fn remove(&self, name: &str) -> Result<(), GlobalSkillError> {
        let folder = directory_name(name).ok_or(GlobalSkillError::InvalidName)?;
        let target = self.root.join(folder);
        if target.parent() != Some(self.root.as_path()) {
            return Err(GlobalSkillError::InvalidPath);
        }
        let meta = match fs::symlink_metadata(&target) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(GlobalSkillError::NotFound);
            }
            Err(e) => return Err(GlobalSkillError::Io(e)),
        };
        if meta.file_type().is_symlink() {
            // Unlink the symlink itself without following it. On Windows directory symlinks need
            // remove_dir; on Unix remove_file unlinks any symlink.
            #[cfg(windows)]
            {
                if fs::remove_file(&target).is_err() {
                    fs::remove_dir(&target)?;
                }
            }
            #[cfg(not(windows))]
            {
                fs::remove_file(&target)?;
            }
            Ok(())
        } else if meta.is_dir() {
            fs::remove_dir_all(&target)?;
            Ok(())
        } else {
            Err(GlobalSkillError::NotADirectory)
        }
    }

    /// Reads up to [MAX_SKILLS_PER_TURN] enabled global skills within [MAX_SKILL] / [MAX_TOTAL]
    /// turn prompt budgets (v1 `GlobalSkills.readForTurn`).
    pub fn read_for_turn(&self, names: &[String], disabled: &[String]) -> String {
        let disabled_set: HashSet<&str> = disabled.iter().map(String::as_str).collect();
        let mut seen = HashSet::new();
        let mut selected: Vec<&str> = Vec::new();
        for name in names {
            if selected.len() >= MAX_SKILLS_PER_TURN {
                break;
            }
            if directory_name(name).is_some()
                && !disabled_set.contains(name.as_str())
                && seen.insert(name.as_str())
            {
                selected.push(name.as_str());
            }
        }
        if selected.is_empty() {
            return String::new();
        }

        let root_str = self.root.to_string_lossy();
        let mut blocks: Vec<String> = Vec::new();
        let mut omitted: Vec<&str> = Vec::new();
        let mut truncated: Vec<&str> = Vec::new();

        for &name in &selected {
            let folder = directory_name(name).expect("validated above");
            let dir = self.root.join(folder);
            let Ok(text) = read_head(&dir.join("SKILL.md"), MAX_FILE) else {
                omitted.push(name);
                continue;
            };
            let attr_path = escape_xml_attr(&dir.to_string_lossy());
            let (slice, was_truncated) = slice_utf16(&text, MAX_SKILL);
            let block = format!(
                "<goat_skill name=\"{name}\" path=\"{attr_path}\">\n{slice}\n</goat_skill>"
            );
            let worst_notice = read_in_full_notice(&root_str, &selected);
            let candidate_len = joined_utf16_len(&blocks, Some(&block), Some(&worst_notice));
            if candidate_len > MAX_TOTAL {
                omitted.push(name);
            } else {
                blocks.push(block);
                if was_truncated {
                    truncated.push(name);
                }
            }
        }

        let unread: Vec<&str> = selected
            .iter()
            .copied()
            .filter(|name| omitted.contains(name) || truncated.contains(name))
            .collect();
        if !unread.is_empty() {
            blocks.push(read_in_full_notice(&root_str, &unread));
        }
        blocks.join("\n\n")
    }
}

pub fn directory_name(name: &str) -> Option<&str> {
    if !is_goat_skill_name(name) {
        return None;
    }
    let folder = &name[GOAT_SKILL_NAME_PREFIX.len()..];
    is_valid_skill_folder_name(folder).then_some(folder)
}

fn read_entries(root: &Path) -> Result<Vec<String>, io::Error> {
    let dir = match fs::read_dir(root) {
        Ok(dir) => dir,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut entries = Vec::new();
    for entry in dir {
        if entries.len() >= MAX_SCAN {
            break;
        }
        let entry = entry?;
        if let Some(name) = entry.file_name().to_str() {
            entries.push(name.to_owned());
        }
    }
    Ok(entries)
}

fn read_head(path: &Path, max_bytes: usize) -> io::Result<String> {
    let info = fs::metadata(path)?;
    if !info.is_file() {
        return Err(io::Error::other("Skill is not a regular file"));
    }
    let mut file = File::open(path)?;
    let stat = file.metadata()?;
    if !stat.is_file() {
        return Err(io::Error::other("Skill is not a regular file"));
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
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn escape_xml_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn read_in_full_notice(root: &str, names: &[&str]) -> String {
    format!(
        "Read these skills in full from {root}/<name-without-goat-prefix>/SKILL.md: {}",
        names.join(", ")
    )
}

fn slice_utf16(text: &str, max_units: usize) -> (&str, bool) {
    let mut units = 0usize;
    for (idx, ch) in text.char_indices() {
        let w = ch.len_utf16();
        if units + w > max_units {
            return (&text[..idx], true);
        }
        units += w;
    }
    (text, false)
}

fn joined_utf16_len(blocks: &[String], extra: Option<&str>, notice: Option<&str>) -> usize {
    let mut count = 0usize;
    let mut total = 0usize;
    for block in blocks {
        if count > 0 {
            total += 2; // "\n\n"
        }
        total += block.encode_utf16().count();
        count += 1;
    }
    for part in [extra, notice].into_iter().flatten() {
        if count > 0 {
            total += 2;
        }
        total += part.encode_utf16().count();
        count += 1;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_skill(root: &Path, folder: &str, body: &str) {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("SKILL.md"), body).unwrap();
    }

    #[test]
    fn lists_valid_skills_and_respects_disabled_and_folder_regex() {
        let tmp = tempfile::tempdir().unwrap();
        let skills = GlobalSkills::for_data_dir(tmp.path());
        // Missing skills directory returns empty inventory cleanly.
        let empty = skills.list(&[]).unwrap();
        assert!(empty.skills.is_empty());
        assert_eq!(
            empty.global_skills_dir,
            tmp.path().join("skills").to_string_lossy()
        );

        let root = skills.dir();
        write_skill(
            root,
            "code-review",
            "---\nname: Code Review\ndescription: Review diffs: carefully\n---\nInstructions",
        );
        write_skill(root, "plain", "# Just markdown without frontmatter\n");
        // Invalid folder names must be ignored.
        write_skill(root, "UPPER", "---\nname: Bad\n---\n");
        write_skill(root, "-leading-hyphen", "---\nname: Bad\n---\n");
        write_skill(root, "has_underscore", "---\nname: Bad\n---\n");
        // Folder without SKILL.md must be ignored.
        fs::create_dir_all(root.join("no-skill-md")).unwrap();

        let inv = skills.list(&["goat:plain".to_owned()]).unwrap();
        assert_eq!(inv.skills.len(), 2);
        assert_eq!(inv.skills[0].name, "goat:code-review");
        assert_eq!(inv.skills[0].scope, "goat");
        assert!(inv.skills[0].enabled);
        assert_eq!(inv.skills[0].display_name.as_deref(), Some("Code Review"));
        assert_eq!(
            inv.skills[0].description.as_deref(),
            Some("Review diffs: carefully")
        );

        assert_eq!(inv.skills[1].name, "goat:plain");
        assert!(!inv.skills[1].enabled);
        assert_eq!(inv.skills[1].display_name, None);
    }

    #[test]
    fn remove_rejects_path_traversal_and_invalid_names() {
        let tmp = tempfile::tempdir().unwrap();
        let skills = GlobalSkills::for_data_dir(tmp.path());
        fs::create_dir_all(skills.dir()).unwrap();

        for bad in [
            "plain-no-prefix",
            "goat:../outside",
            "goat:..",
            "goat:a/b",
            "goat:a\\b",
            "goat:UPPER",
            "goat:",
        ] {
            assert!(
                matches!(skills.remove(bad), Err(GlobalSkillError::InvalidName)),
                "expected InvalidName for {bad}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn remove_unlinks_symlink_without_deleting_external_target() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let external = tmp.path().join("external-target");
        fs::create_dir_all(&external).unwrap();
        let sentinel = external.join("SKILL.md");
        fs::write(&sentinel, "---\nname: Linked\n---\nKeep me!").unwrap();

        let skills = GlobalSkills::for_data_dir(tmp.path());
        fs::create_dir_all(skills.dir()).unwrap();
        let link = skills.dir().join("linked-skill");
        symlink(&external, &link).unwrap();

        // Listed while linked.
        let before = skills.list(&[]).unwrap();
        assert_eq!(before.skills.len(), 1);
        assert_eq!(before.skills[0].name, "goat:linked-skill");

        // Removing unlinks only the symlink; external directory & sentinel survive untouched!
        skills.remove("goat:linked-skill").unwrap();
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(external.is_dir());
        assert_eq!(
            fs::read_to_string(&sentinel).unwrap(),
            "---\nname: Linked\n---\nKeep me!"
        );
    }

    #[test]
    fn remove_deletes_real_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let skills = GlobalSkills::for_data_dir(tmp.path());
        write_skill(skills.dir(), "temp-skill", "---\nname: Temp\n---\nBody");
        skills.remove("goat:temp-skill").unwrap();
        assert!(!skills.dir().join("temp-skill").exists());
        assert!(matches!(
            skills.remove("goat:temp-skill"),
            Err(GlobalSkillError::NotFound)
        ));
    }

    #[test]
    fn read_for_turn_enforces_budgets_and_max_per_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let skills = GlobalSkills::for_data_dir(tmp.path());
        let big = "a".repeat(MAX_SKILL + 500);
        write_skill(skills.dir(), "big-one", &big);
        write_skill(skills.dir(), "big-two", &big);
        write_skill(skills.dir(), "big-three", &big);

        let rendered = skills.read_for_turn(
            &[
                "goat:big-one".into(),
                "goat:big-two".into(),
                "goat:big-three".into(),
            ],
            &[],
        );
        // big-one fits (truncated), big-two + big-three exceed MAX_TOTAL and are omitted + noted.
        assert!(rendered.contains("<goat_skill name=\"goat:big-one\""));
        assert!(rendered.contains("Read these skills in full from"));
        assert!(rendered.contains("goat:big-one"));
        assert!(rendered.contains("goat:big-three"));
        assert!(rendered.encode_utf16().count() <= MAX_TOTAL + 512);
    }
}
