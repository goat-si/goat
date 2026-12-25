use std::os::unix::fs::symlink;

use super::*;

struct Folders {
    _dir: tempfile::TempDir,
    home: PathBuf,
    dotfiles: PathBuf,
}

fn folders() -> Folders {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let (home, dotfiles) = (root.join("home"), root.join("dotfiles"));
    for folder in [&home, &dotfiles] {
        std::fs::create_dir(folder).unwrap();
    }
    Folders {
        _dir: dir,
        home,
        dotfiles,
    }
}

#[test]
fn every_link_out_of_a_home_is_followed_to_its_end() {
    let Folders { home, dotfiles, .. } = &folders();
    let settings = dotfiles.join("settings.json");
    std::fs::write(&settings, "{}").unwrap();
    symlink(&settings, home.join("settings.json")).unwrap();
    // A folder with a link in it, reached by a link with .. that lies deeper.
    let (skills, elsewhere) = (dotfiles.join("skills"), dotfiles.join("run.sh"));
    std::fs::create_dir(&skills).unwrap();
    std::fs::write(&elsewhere, "").unwrap();
    symlink("../run.sh", skills.join("run.sh")).unwrap();
    std::fs::create_dir_all(home.join("own/deeper")).unwrap();
    symlink("../../../dotfiles/skills", home.join("own/deeper/skills")).unwrap();
    // Links that stay inside need nothing, also when nothing is there.
    symlink(home.join("own"), home.join("again")).unwrap();
    symlink(home.join("gone"), home.join("latest")).unwrap();
    // An agent could make this one.
    symlink(dotfiles.join("later"), home.join("later")).unwrap();
    let all = leads_to(std::slice::from_ref(home), &[]).unwrap();
    assert_eq!(all, [dotfiles.join("later"), elsewhere, settings, skills]);
}

#[test]
fn homes_that_lead_to_each_other_and_missing_ones_need_nothing_more() {
    let Folders { home, dotfiles, .. } = &folders();
    std::fs::write(home.join("config.toml"), "").unwrap();
    symlink(home.join("config.toml"), dotfiles.join("config.toml")).unwrap();
    let homes = [home.clone(), dotfiles.clone(), home.join("missing")];
    assert_eq!(leads_to(&homes, &[]), Ok(Vec::new()));
}

#[test]
fn a_link_through_data_of_the_program_is_found_at_its_end() {
    let Folders { home, dotfiles, .. } = &folders();
    let (end, sessions) = (dotfiles.join("hooks.json"), home.join("sessions"));
    std::fs::write(&end, "{}").unwrap();
    std::fs::create_dir(&sessions).unwrap();
    symlink(&end, sessions.join("hop")).unwrap();
    let homes = std::slice::from_ref(home);
    assert_eq!(leads_to(homes, &["sessions"]), Ok(Vec::new()));
    symlink(sessions.join("hop"), home.join("hooks.json")).unwrap();
    assert_eq!(leads_to(homes, &["sessions"]), Ok(vec![end]));
}

#[test]
fn a_file_with_a_second_name_is_refused_without_its_path() {
    let Folders { home, dotfiles, .. } = &folders();
    std::fs::write(home.join("settings.json"), "{}").unwrap();
    std::fs::hard_link(home.join("settings.json"), dotfiles.join("same")).unwrap();
    let refused = leads_to(std::slice::from_ref(home), &[]).unwrap_err();
    assert_eq!(refused, SECOND_NAME);
    assert!(!refused.contains('/'));
}
