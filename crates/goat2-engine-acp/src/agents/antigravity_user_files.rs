//! Antigravity's user rules and skills inside GOAT's isolated profile.
//!
//! GOAT points Antigravity's `GEMINI_HOME` at a private per-instance profile
//! (`antigravity_auth::instance_directories`), so the agent would no longer see the person's own
//! `~/.gemini` rules and skills. v1 links them back (GOAT 1 `goat-si/goat` at 916b5ccc1b2):
//!
//! - skills: `linkAntigravityUserSkills` (`apps/server/src/provider/antigravityAuthSupport.ts:250-309`)
//!   links `config/skills` and `antigravity-cli/skills` (`Drivers/AntigravitySkills.ts:31-45`,
//!   `antigravityUserSkillDirectories`), called from `prepareAntigravityProfile` (:496-498);
//! - rules: `linkAntigravityUserRuleFiles` (`apps/server/src/provider/antigravityUserRules.ts:66-91`)
//!   links `AGENTS.md`, `GEMINI.md` and `config/skills.json` (:7); Windows copies them instead with a
//!   record of each copy (`copyAntigravityUserRuleFiles`, :13-64), called at
//!   `antigravityAuthSupport.ts:499-509`.
//!
//! - plugins (GOAT 2): `config/plugins` and `config/plugins.json`, which `agy` reads beside the skills.
//!   A plugin the person installed brings its own hooks and MCP servers, as it does in `agy` itself.
//!
//! Only these seven fixed names are ever linked: credentials, the MCP servers, hooks and settings kept
//! outside a plugin, and every other file of `~/.gemini` stay out (v1 :250-254). GOAT never writes through a
//! link, never replaces a file or a non-empty folder the profile already holds, and reads no token
//! file (the Antigravity terms rule of 610b3ab7d66: GOAT reaches Antigravity only through the
//! unmodified CLI and makes no direct token calls).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// v1 `ruleFiles` (antigravityUserRules.ts:7), and the plugins the person registered.
pub const USER_RULE_FILES: [&str; 4] = [
    "AGENTS.md",
    "GEMINI.md",
    "config/skills.json",
    "config/plugins.json",
];

/// v1 the record of rule copies on Windows (antigravityUserRules.ts:21).
pub const RULE_COPIES_RECORD: &str = ".goat-rule-copies.json";

/// v1 `antigravityUserSkillDirectories` (AntigravitySkills.ts:37-45): the two skill folders the agent
/// reads under a `GEMINI_HOME`, and its plugin folder.
pub fn user_skill_directories(gemini_home: &Path) -> [PathBuf; 3] {
    [
        gemini_home.join("config").join("skills"),
        gemini_home.join("antigravity-cli").join("skills"),
        gemini_home.join("config").join("plugins"),
    ]
}

/// v1 `resolveAntigravityUserHome` (AntigravitySkills.ts:16-29): `USERPROFILE`, then
/// `HOMEDRIVE` + `HOMEPATH` on Windows, `HOME` elsewhere. None when the environment names none.
pub fn user_home(get: impl Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    let set = |name: &str| get(name).filter(|value| !value.is_empty());
    if !windows {
        return set("HOME").map(PathBuf::from);
    }
    set("USERPROFILE")
        .or_else(|| Some(format!("{}{}", set("HOMEDRIVE")?, set("HOMEPATH")?)))
        .map(PathBuf::from)
}

/// v1 `prepareAntigravityProfile` (antigravityAuthSupport.ts:496-509): the person's skills and rules
/// made visible in the profile at `profile`. Returns what could not be linked as fixed
/// messages without paths, for the caller to log (v1 logs them and the launch goes on).
pub fn link_user_profile(profile: &Path, user_home: &Path, windows: bool) -> Vec<&'static str> {
    let mut warnings = link_user_skills(profile, user_home);
    let source = user_home.join(".gemini");
    warnings.extend(if windows {
        copy_user_rule_files(profile, &source)
    } else {
        link_user_rule_files(profile, &source)
    });
    warnings
}

/// v1 `linkAntigravityUserSkills` (antigravityAuthSupport.ts:256-309). Failures are logged and
/// the launch goes on, as in v1 (:299-307).
pub fn link_user_skills(profile: &Path, user_home: &Path) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    let links = user_skill_directories(profile);
    let targets = user_skill_directories(&user_home.join(".gemini"));
    for (link, target) in links.iter().zip(targets.iter()) {
        if link_skill_directory(link, target).is_err() {
            warnings.push("Antigravity user skills or plugins are not linked into the profile.");
        }
    }
    warnings
}

fn link_skill_directory(link: &Path, target: &Path) -> std::io::Result<()> {
    // The agent creates these folders itself, and would fail on a dangling link (v1 :270-278).
    if !target.exists() {
        if is_link(link) {
            remove_link(link)?;
        }
        return Ok(());
    }
    let existing = match read_dir_link(link) {
        Ok(value) => Some(resolve_link(link, &value)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        // Not a link. An empty folder is the agent's placeholder from a launch without the link;
        // remove_dir refuses a file or a non-empty folder, so nothing in it is ever deleted
        // (v1 :282-289).
        Err(error) => {
            std::fs::remove_dir(link).map_err(|_| error)?;
            None
        }
    };
    if existing.as_deref()
        == Some(crate::agents::antigravity_files::lexically_resolved(target).as_path())
    {
        return Ok(());
    }
    if existing.is_some() {
        remove_link(link)?;
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    symlink_dir(target, link)
}

/// v1 `linkAntigravityUserRuleFiles` (antigravityUserRules.ts:66-91): a link to each rule file
/// that exists; a link the person pointed elsewhere and any file the profile holds stay.
pub fn link_user_rule_files(profile: &Path, source: &Path) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    for name in USER_RULE_FILES {
        let link = profile.join(name);
        let target = source.join(name);
        if link_rule_file(&link, &target).is_err() {
            warnings.push("Antigravity user rule could not be linked.");
        }
    }
    warnings
}

fn link_rule_file(link: &Path, target: &Path) -> std::io::Result<()> {
    if let Ok(value) = std::fs::read_link(link) {
        if resolve_link(link, &value)
            != crate::agents::antigravity_files::lexically_resolved(target)
        {
            return Ok(());
        }
        if !target.exists() {
            remove_link(link)?;
        }
        return Ok(());
    }
    if std::fs::symlink_metadata(link).is_ok() || !target.exists() {
        return Ok(());
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    symlink_file(target, link)
}

/// v1 `copyAntigravityUserRuleFiles` (antigravityUserRules.ts:13-64), for Windows where a link
/// needs elevation: copies refresh each launch, and the record of each copy keeps a file the
/// profile owns or edited untouched. Never writes through a symlink or overwrites non-UTF-8 or
/// unreadable profile files.
pub fn copy_user_rule_files(profile: &Path, source: &Path) -> Vec<&'static str> {
    let mut warnings = Vec::new();
    let record = profile.join(RULE_COPIES_RECORD);
    let mut copies: BTreeMap<String, String> = std::fs::symlink_metadata(&record)
        .ok()
        .filter(|meta| !meta.file_type().is_symlink() && meta.is_file())
        .and_then(|_| std::fs::read_to_string(&record).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    for name in USER_RULE_FILES {
        let copy = profile.join(name);
        // Never traverse a symlinked subdirectory inside the profile (e.g. `config/`).
        if let Some(parent) = copy.parent()
            && parent != profile
            && is_link(parent)
        {
            copies.remove(name);
            continue;
        }
        let has_managed_copy = match std::fs::symlink_metadata(&copy) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {
                match std::fs::read_to_string(&copy) {
                    Ok(text) if copies.get(name) == Some(&text) => true,
                    // Edited, profile-owned, non-UTF-8 (e.g. UTF-16), or unreadable: preserve.
                    Ok(_) | Err(_) => {
                        copies.remove(name);
                        continue;
                    }
                }
            }
            // Symlink (dangling or live), directory, special file, or metadata error: never touch.
            Ok(_) | Err(_) => {
                copies.remove(name);
                continue;
            }
        };
        let text = match std::fs::read_to_string(source.join(name)) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if has_managed_copy && std::fs::remove_file(&copy).is_err() {
                    warnings.push("Antigravity user rules are not copied into the profile.");
                }
                copies.remove(name);
                continue;
            }
            Err(_) => {
                warnings.push("Antigravity user rules are not copied into the profile.");
                continue;
            }
        };
        let written = copy
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&copy, &text));
        match written {
            Ok(()) => {
                copies.insert(name.to_owned(), text);
            }
            Err(_) => warnings.push("Antigravity user rules are not copied into the profile."),
        }
    }
    let record_blocked = std::fs::symlink_metadata(&record)
        .is_ok_and(|meta| meta.file_type().is_symlink() || !meta.is_file());
    let written = if record_blocked {
        Err(std::io::Error::other(
            "rule copy record is not a regular file",
        ))
    } else {
        serde_json::to_string(&copies)
            .map_err(std::io::Error::other)
            .and_then(|text| std::fs::write(&record, text))
    };
    if written.is_err() {
        warnings.push("Antigravity rule copy record could not be written.");
    }
    warnings
}

/// v1 `path.resolve(path.dirname(link), value)`: where a link points, resolved lexically.
fn resolve_link(link: &Path, value: &Path) -> PathBuf {
    let base = link.parent().unwrap_or(Path::new(""));
    crate::agents::antigravity_files::lexically_resolved(&base.join(value))
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|m| goat2_engine_api::private_fs::is_link_or_reparse_point(&m))
}

fn read_dir_link(link: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    {
        if let Ok(meta) = std::fs::symlink_metadata(link)
            && goat2_engine_api::private_fs::is_link_or_reparse_point(&meta)
            && let Ok(Some(dest)) = goat2_engine_api::windows_junction::read(link)
        {
            return Ok(dest);
        }
    }
    std::fs::read_link(link)
}

/// Removes the link itself, never what it points to.
fn remove_link(link: &Path) -> std::io::Result<()> {
    std::fs::remove_file(link).or_else(|error| {
        // Windows removes a folder link or junction with remove_dir.
        if cfg!(windows) {
            std::fs::remove_dir(link)
        } else {
            Err(error)
        }
    })
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    let plain = goat2_engine_api::verbatim::plain_path(target);
    goat2_engine_api::windows_junction::point(link, plain.as_ref())
        .or_else(|_| std::os::windows::fs::symlink_dir(target, link))
}

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A person's `~/.gemini` with rules, skills and the credential files the agent keeps there.
    #[cfg(unix)]
    fn gemini(home: &Path) -> PathBuf {
        let gemini = home.join(".gemini");
        write(&gemini.join("AGENTS.md"), "agents rules");
        write(&gemini.join("GEMINI.md"), "gemini rules");
        write(&gemini.join("config/skills.json"), r#"{"entries":[]}"#);
        write(&gemini.join("config/plugins.json"), r#"{"entries":[]}"#);
        write(&gemini.join("config/plugins/tools/plugin.json"), "{}");
        write(
            &gemini.join("config/skills/review/SKILL.md"),
            "---\nname: review\n---\n",
        );
        write(
            &gemini.join("antigravity-cli/skills/plan/SKILL.md"),
            "---\nname: plan\n---\n",
        );
        for secret in [
            "oauth_creds.json",
            "google_accounts.json",
            "installation_id",
            "settings.json",
            "mcp_config.json",
            "antigravity-acp/acp_token.json",
            "antigravity-oauth-token",
            "config/config.json",
            "antigravity-cli/settings.json",
        ] {
            write(&gemini.join(secret), "secret");
        }
        gemini
    }

    #[cfg(unix)]
    const LINKED: [&str; 7] = [
        "AGENTS.md",
        "GEMINI.md",
        "config/skills.json",
        "config/plugins.json",
        "config/skills",
        "antigravity-cli/skills",
        "config/plugins",
    ];

    /// Every entry of `dir`, relative, without following links.
    #[cfg(unix)]
    fn entries(dir: &Path) -> Vec<String> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
            let Ok(read) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in read.flatten() {
                let path = entry.path();
                out.push(
                    path.strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
                if entry.file_type().unwrap().is_dir() {
                    walk(root, &path, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    #[test]
    fn the_user_home_comes_from_the_launch_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            user_home(env(&[("HOME", "/u/me")]), false),
            Some(PathBuf::from("/u/me"))
        );
        assert_eq!(user_home(env(&[("HOME", "")]), false), None);
        assert_eq!(
            user_home(
                env(&[("USERPROFILE", "C:\\Users\\me"), ("HOME", "/x")]),
                true
            ),
            Some(PathBuf::from("C:\\Users\\me"))
        );
        assert_eq!(
            user_home(env(&[("HOMEDRIVE", "D:"), ("HOMEPATH", "\\me")]), true),
            Some(PathBuf::from("D:\\me"))
        );
        assert_eq!(user_home(env(&[("HOME", "/x")]), true), None);
    }

    #[cfg(unix)]
    #[test]
    fn rules_and_skills_are_linked_when_their_source_exists() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gemini = gemini(&home);
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        link_user_profile(&profile, &home, false);
        for name in LINKED {
            assert_eq!(
                std::fs::read_link(profile.join(name)).ok(),
                Some(gemini.join(name)),
                "{name}"
            );
        }
        // The agent reads them through the profile.
        assert_eq!(
            std::fs::read_to_string(profile.join("AGENTS.md")).unwrap(),
            "agents rules"
        );
        assert!(profile.join("config/skills/review/SKILL.md").is_file());
        assert!(profile.join("config/plugins/tools/plugin.json").is_file());
        assert!(
            profile
                .join("antigravity-cli/skills/plan/SKILL.md")
                .is_file()
        );
        // A second launch keeps the same links.
        link_user_profile(&profile, &home, false);
        for name in LINKED {
            assert_eq!(
                std::fs::read_link(profile.join(name)).ok(),
                Some(gemini.join(name))
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn nothing_credential_like_is_linked() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        gemini(&home);
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        link_user_profile(&profile, &home, false);
        assert_eq!(
            entries(&profile),
            [
                "AGENTS.md",
                "GEMINI.md",
                "antigravity-cli",
                "antigravity-cli/skills",
                "config",
                "config/plugins",
                "config/plugins.json",
                "config/skills",
                "config/skills.json",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_source_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".gemini")).unwrap();
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        link_user_profile(&profile, &home, false);
        assert!(entries(&profile).is_empty(), "{:?}", entries(&profile));
        // No ~/.gemini at all.
        link_user_profile(&profile, &dir.path().join("nobody"), false);
        assert!(entries(&profile).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_source_that_went_away_takes_its_link_along() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gemini = gemini(&home);
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        link_user_profile(&profile, &home, false);
        std::fs::remove_file(gemini.join("GEMINI.md")).unwrap();
        std::fs::remove_dir_all(gemini.join("config/skills")).unwrap();
        link_user_profile(&profile, &home, false);
        assert!(std::fs::symlink_metadata(profile.join("GEMINI.md")).is_err());
        assert!(std::fs::symlink_metadata(profile.join("config/skills")).is_err());
        assert_eq!(
            std::fs::read_link(profile.join("AGENTS.md")).ok(),
            Some(gemini.join("AGENTS.md"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn what_the_profile_already_holds_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gemini = gemini(&home);
        let profile = dir.path().join("profile");
        // The profile's own files and folders (not links) at every linked name.
        write(&profile.join("AGENTS.md"), "profile agents");
        write(&profile.join("config/skills.json"), "profile skills config");
        write(&profile.join("config/skills/own/SKILL.md"), "own skill");
        write(&profile.join("antigravity-cli/skills"), "a file");
        // A link the person made to another file.
        let elsewhere = dir.path().join("elsewhere.md");
        write(&elsewhere, "elsewhere");
        std::os::unix::fs::symlink(&elsewhere, profile.join("GEMINI.md")).unwrap();
        link_user_profile(&profile, &home, false);
        assert_eq!(
            std::fs::read_to_string(profile.join("AGENTS.md")).unwrap(),
            "profile agents"
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("config/skills.json")).unwrap(),
            "profile skills config"
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("config/skills/own/SKILL.md")).unwrap(),
            "own skill"
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("antigravity-cli/skills")).unwrap(),
            "a file"
        );
        assert_eq!(
            std::fs::read_link(profile.join("GEMINI.md")).ok(),
            Some(elsewhere)
        );
        for name in ["AGENTS.md", "config/skills.json", "config/skills"] {
            assert!(
                !std::fs::symlink_metadata(profile.join(name))
                    .unwrap()
                    .file_type()
                    .is_symlink(),
                "{name}"
            );
        }
        // The sources are untouched.
        assert_eq!(
            std::fs::read_to_string(gemini.join("AGENTS.md")).unwrap(),
            "agents rules"
        );
    }

    /// v1 antigravityAuthSupport.ts:282-289: an empty skills folder is the agent's placeholder from
    /// a launch without the link; it gives way to the link (a non-empty one never does, above).
    #[cfg(unix)]
    #[test]
    fn an_empty_skills_placeholder_gives_way_to_the_link() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let gemini = gemini(&home);
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("config/skills")).unwrap();
        link_user_profile(&profile, &home, false);
        assert_eq!(
            std::fs::read_link(profile.join("config/skills")).ok(),
            Some(gemini.join("config/skills"))
        );
    }

    /// v1 antigravityUserRules.ts:13-64 (Windows): copies refresh each launch, a copy the profile
    /// edited is kept, and a copy whose source went away is removed.
    #[test]
    fn windows_copies_refresh_and_keep_edits() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("gemini");
        write(&source.join("AGENTS.md"), "v1");
        write(&source.join("GEMINI.md"), "g1");
        write(&source.join("oauth_creds.json"), "secret");
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        copy_user_rule_files(&profile, &source);
        assert_eq!(
            std::fs::read_to_string(profile.join("AGENTS.md")).unwrap(),
            "v1"
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("GEMINI.md")).unwrap(),
            "g1"
        );
        assert!(!profile.join("config/skills.json").exists());
        assert!(!profile.join("oauth_creds.json").exists());
        // The source changes; the profile edits GEMINI.md itself.
        write(&source.join("AGENTS.md"), "v2");
        write(&profile.join("GEMINI.md"), "edited");
        copy_user_rule_files(&profile, &source);
        assert_eq!(
            std::fs::read_to_string(profile.join("AGENTS.md")).unwrap(),
            "v2"
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("GEMINI.md")).unwrap(),
            "edited"
        );
        // The source goes away: GOAT's copy goes too, the edited file stays.
        std::fs::remove_file(source.join("AGENTS.md")).unwrap();
        std::fs::remove_file(source.join("GEMINI.md")).unwrap();
        copy_user_rule_files(&profile, &source);
        assert!(!profile.join("AGENTS.md").exists());
        assert_eq!(
            std::fs::read_to_string(profile.join("GEMINI.md")).unwrap(),
            "edited"
        );
        // A file the profile held before any copy is never replaced.
        let fresh = dir.path().join("fresh");
        write(&fresh.join("AGENTS.md"), "mine");
        write(&source.join("AGENTS.md"), "v3");
        copy_user_rule_files(&fresh, &source);
        assert_eq!(
            std::fs::read_to_string(fresh.join("AGENTS.md")).unwrap(),
            "mine"
        );
    }

    /// Review P1: Windows rule copies never write through symlinks (dangling, live, or record) and
    /// never overwrite non-UTF-8 / UTF-16 profile files or delete copies on unreadable sources.
    #[test]
    fn windows_copies_preserve_non_utf8_and_unreadable_sources() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("gemini");
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();

        // UTF-16LE profile-owned file must never be mistaken for absent and overwritten.
        let utf16 = [0xFFu8, 0xFE, b'm', 0, b'i', 0, b'n', 0, b'e', 0];
        std::fs::write(profile.join("AGENTS.md"), utf16).unwrap();
        write(&source.join("AGENTS.md"), "from-source");
        write(&source.join("GEMINI.md"), "g1");
        copy_user_rule_files(&profile, &source);
        assert_eq!(std::fs::read(profile.join("AGENTS.md")).unwrap(), utf16);
        assert_eq!(
            std::fs::read_to_string(profile.join("GEMINI.md")).unwrap(),
            "g1"
        );

        // If the source becomes non-UTF-8, warn and leave GOAT's existing copy alone.
        std::fs::write(source.join("GEMINI.md"), [0xFFu8, 0xFE, b'x', 0]).unwrap();
        let warnings = copy_user_rule_files(&profile, &source);
        assert!(!warnings.is_empty());
        assert_eq!(
            std::fs::read_to_string(profile.join("GEMINI.md")).unwrap(),
            "g1"
        );
    }

    #[cfg(unix)]
    #[test]
    fn windows_copies_never_write_through_or_remove_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("gemini");
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(profile.join("config")).unwrap();

        // 1. Dangling symlink at copy path: target outside profile must never be created.
        let outside_dangling = dir.path().join("outside-dangling.md");
        std::os::unix::fs::symlink(&outside_dangling, profile.join("AGENTS.md")).unwrap();
        write(&source.join("AGENTS.md"), "from-source");

        // 2. Live symlink at copy path whose content matches the saved copy record: must never be
        //    written through on source update or unlinked when source disappears.
        let outside_live = dir.path().join("outside-live.json");
        std::fs::write(&outside_live, "v1").unwrap();
        std::os::unix::fs::symlink(&outside_live, profile.join("config/skills.json")).unwrap();
        write(
            &profile.join(RULE_COPIES_RECORD),
            r#"{"config/skills.json":"v1"}"#,
        );
        write(&source.join("config/skills.json"), "v2");

        copy_user_rule_files(&profile, &source);
        assert!(!outside_dangling.exists());
        assert!(is_link(&profile.join("AGENTS.md")));
        assert_eq!(std::fs::read_to_string(&outside_live).unwrap(), "v1");
        assert!(is_link(&profile.join("config/skills.json")));

        std::fs::remove_file(source.join("config/skills.json")).unwrap();
        copy_user_rule_files(&profile, &source);
        assert!(is_link(&profile.join("config/skills.json")));
        assert_eq!(std::fs::read_to_string(&outside_live).unwrap(), "v1");

        // 3. Symlink at the copy-record path must never be written through.
        let outside_record = dir.path().join("outside-record.json");
        std::fs::remove_file(profile.join(RULE_COPIES_RECORD)).unwrap();
        std::os::unix::fs::symlink(&outside_record, profile.join(RULE_COPIES_RECORD)).unwrap();
        let warnings = copy_user_rule_files(&profile, &source);
        assert!(!outside_record.exists());
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("rule copy record could not be written")),
            "{warnings:?}"
        );
    }
}
