//! How a session start installs the built-in guides: crash recovery, a person's edits and links.

use std::fs;
use std::path::Path;

use super::*;

fn screen_only() -> BuiltInSkillCapabilities {
    BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: false,
        computer_use_available: false,
        code_mode_available: false,
        artifacts_available: false,
    }
}

fn start(data_dir: &Path) -> SessionSkills {
    build_session_skills(data_dir, &screen_only(), &[], Vec::new(), |_| false)
}

fn hidden_files(root: &Path, part: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            name.strip_prefix('.')
                .is_some_and(|rest| rest.contains(part))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_session_start_finishes_what_a_crash_in_a_swap_left() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(BUILTIN_SKILLS_DIR_NAME);
    let previous = root.join(".screen-code.goat-previous-00ff00ff00ff00ff");
    let staged = root.join(".screen-code.goat-staged-00ff00ff00ff00ff");
    fs::create_dir_all(&previous).unwrap();
    fs::create_dir_all(&staged).unwrap();
    fs::write(previous.join("SKILL.md"), "old guide").unwrap();
    fs::write(previous.join("notes.md"), "a person's notes").unwrap();
    fs::write(staged.join("SKILL.md"), "half").unwrap();
    fs::write(
        root.join(".goat-skills.json"),
        r#"{"replacing":{"screen-code":{"previousHash":"00","staged":".screen-code.goat-staged-00ff00ff00ff00ff","previous":".screen-code.goat-previous-00ff00ff00ff00ff"}}}"#,
    )
    .unwrap();

    let skills = start(tmp.path());

    let guide = skills.screen_code_skill_path.expect("screen-code guide");
    assert_eq!(fs::read_to_string(&guide).unwrap(), SCREEN_CODE_SKILL_MD);
    assert_eq!(
        fs::read_to_string(guide.with_file_name("notes.md")).unwrap(),
        "a person's notes"
    );
    // GOAT has no record of writing the old guide, so it is kept.
    let beside = hidden_files(&root, ".goat-");
    assert_eq!(beside, hidden_files(&root, ".goat-backup-"));
    assert_eq!(beside.len(), 1, "{beside:?}");
    assert_eq!(fs::read_to_string(&beside[0]).unwrap(), "old guide");
}

#[test]
fn an_edited_guide_is_kept_as_a_private_backup() {
    let tmp = tempfile::tempdir().unwrap();
    let guide = start(tmp.path()).screen_code_skill_path.unwrap();
    fs::write(&guide, "my own guide").unwrap();

    start(tmp.path());

    assert_eq!(fs::read_to_string(&guide).unwrap(), SCREEN_CODE_SKILL_MD);
    let backups = hidden_files(&tmp.path().join(BUILTIN_SKILLS_DIR_NAME), ".goat-backup-");
    assert_eq!(backups.len(), 1, "{backups:?}");
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), "my own guide");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&backups[0]).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[cfg(unix)]
#[test]
fn a_linked_skill_folder_is_never_written_through_and_stays_usable() {
    let tmp = tempfile::tempdir().unwrap();
    let outside = tmp.path().join("outside");
    let root = tmp.path().join(BUILTIN_SKILLS_DIR_NAME);
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(outside.join("SKILL.md"), "elsewhere").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("screen-code")).unwrap();

    let skills = start(tmp.path());

    assert_eq!(
        fs::read_to_string(outside.join("SKILL.md")).unwrap(),
        "elsewhere"
    );
    assert!(!outside.join("references").exists());
    assert_eq!(
        skills.screen_code_skill_path,
        Some(root.join("screen-code").join("SKILL.md"))
    );
}
