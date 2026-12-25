use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};

use super::*;

/// Runs the lines and then `show`, with `home` as the first argument.
fn shell(lines: &str, show: &str, home: &Path) -> String {
    let mut sh = std::process::Command::new("/bin/sh");
    sh.arg("-c")
        .arg(format!("{lines}{show}"))
        .arg("sh")
        .arg(home);
    let out = goat2_engine_api::spawn_guard::spawn_locked(|| sh.output()).unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// npm of a version manager: a script beside other programs, in a folder that agents can write to.
fn with_npm(folder: &Path) -> std::path::PathBuf {
    let write = |name: &str, text: &str| {
        let path = folder.join(name);
        goat2_engine_api::spawn_guard::create_locked(|| {
            std::fs::write(&path, text).unwrap();
            let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&path, run).unwrap();
        });
        path
    };
    write("node", "#!/bin/sh\necho planted\n");
    write("npm", "#!/bin/sh\necho \"npm $1\"\n")
}

#[test]
fn an_installer_reads_no_settings_that_agents_could_have_written() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("it's work");
    std::fs::create_dir(&work).unwrap();
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let made = installer(&[], Some("\"${1:?}\"")).unwrap();
    let show = "echo \"$NPM_CONFIG_USERCONFIG|$NPM_CONFIG_GLOBALCONFIG|$NPM_CONFIG_SCRIPT_SHELL\"\n\
                echo \"$NPM_CONFIG_CACHE|$CURL_HOME\"\n";
    let said = shell(&made.lines, show, &work);
    let (first, second) = said.trim_end().split_once('\n').unwrap();
    let work = work.display();
    assert_eq!(
        first,
        format!("/dev/null|/dev/null|{work}/bin/goat-npm-shell")
    );
    assert_eq!(second, format!("{work}/npm-cache|{work}"));
    assert_eq!(std::fs::read(format!("{work}/.curlrc")).unwrap(), b"");
}

#[test]
fn an_installer_finds_npm_and_nothing_that_lies_beside_it() {
    let dir = tempfile::tempdir().unwrap();
    let (beside, work) = (dir.path().join("bin"), dir.path().join("it's work"));
    for folder in [&beside, &work] {
        std::fs::create_dir(folder).unwrap();
    }
    let npm = with_npm(&beside);
    let show = "npm install; command -v node || echo no node\n";
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let made = installer(&[&npm], Some("\"${1:?}\"")).unwrap();
    assert!(!made.path.to_string_lossy().contains("it's work"));
    let said = shell(&made.lines, show, &work);
    let own = made.lines.matches(&*beside.to_string_lossy()).count();
    let (first, node) = said.split_once('\n').unwrap();
    assert_eq!(first, "npm install");
    assert!(!node.contains(&*beside.to_string_lossy()), "{node}");
    assert_eq!(own, 1, "only npm itself is named: {}", made.lines);
    // Without a folder for them there are no programs.
    let bare = installer(&[&npm], None).unwrap();
    assert!(!bare.lines.contains("npm\"") && !bare.lines.contains("/bin/npm"));
}

#[test]
fn a_program_that_agents_can_change_is_left_out() {
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.writable = "/opt/open".into();
    let _seen = fence_for_this_thread(fence.shared());
    let made = installer(&[Path::new("/opt/open/npm")], Some("/work")).unwrap();
    assert!(!made.lines.contains("/opt/open"), "{}", made.lines);
}

#[test]
fn without_a_fence_there_is_nothing_to_set() {
    let _none = fence_for_this_thread(None);
    assert_eq!(installer(&[], None), None);
    let mut cannot = FixedFence::new(FenceDecision::Plain);
    cannot.holds_back = false;
    let _seen = fence_for_this_thread(cannot.shared());
    assert_eq!(installer(&[], None), None);
}

#[test]
fn only_the_folder_for_packages_is_taken_from_the_settings_of_npm() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    assert_eq!(npm_prefix(Some(home)), None);
    let at = |text: &str| {
        std::fs::write(home.join(".npmrc"), text).unwrap();
        npm_prefix(Some(home))
    };
    let own = |name: &str| Some(home.join(name).display().to_string());
    assert_eq!(at("registry=http://127.0.0.1:1/\n"), None);
    assert_eq!(at("prefix = ~/.npm-global\n"), own(".npm-global"));
    assert_eq!(at("prefix=${HOME}/packages\n"), own("packages"));
    assert_eq!(
        at("prefix=\"/opt/packages\"\n"),
        Some("/opt/packages".into())
    );
    assert_eq!(at("prefix=packages\n"), None);
}

/// npm puts `node_modules/.bin` of every folder above a package before `PATH` for its install scripts.
#[test]
fn the_script_of_a_package_finds_the_recorded_node_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let (planted, own) = (dir.path().join("node_modules/.bin"), dir.path().join("own"));
    let work = dir.path().join("it's work");
    for folder in [&planted, &own, &work] {
        std::fs::create_dir_all(folder).unwrap();
    }
    with_npm(&planted);
    let node = with_npm(&own).with_file_name("node");
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(&node, "#!/bin/sh\necho \"recorded $1\"\n").unwrap();
    });
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let made = installer(&[&node], Some("\"${1:?}\"")).unwrap();
    let show = format!(
        "PATH='{}':\"$PATH\"; export PATH\nnode x\n\"$NPM_CONFIG_SCRIPT_SHELL\" -c 'node install.js'\n",
        planted.display()
    );
    let said = shell(&made.lines, &show, &work);
    assert_eq!(said, "planted\nrecorded install.js\n");
}
