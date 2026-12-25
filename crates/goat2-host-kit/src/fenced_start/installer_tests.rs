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

#[test]
fn an_installer_reads_no_settings_that_agents_could_have_written() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("it's work");
    std::fs::create_dir(&work).unwrap();
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let made = installer(&[Path::new("/opt/its/npm")], Some("\"${1:?}\"")).unwrap();
    let show = "echo \"$PATH|$NPM_CONFIG_USERCONFIG|$NPM_CONFIG_GLOBALCONFIG|$NPM_CONFIG_SCRIPT_SHELL\"\n\
                echo \"$NPM_CONFIG_CACHE|$CURL_HOME\"\n";
    let said = shell(&made.lines, show, &work);
    let (first, second) = said.trim_end().split_once('\n').unwrap();
    assert!(
        first.ends_with(":/opt/its|/dev/null|/dev/null|/bin/sh"),
        "{first}"
    );
    assert!(!made.path.to_string_lossy().contains("/opt/its"));
    let work = work.display();
    assert_eq!(second, format!("{work}/npm-cache|{work}"));
    assert_eq!(std::fs::read(format!("{work}/.curlrc")).unwrap(), b"");
}

#[test]
fn a_program_that_agents_can_change_adds_no_folder() {
    let mut fence = FixedFence::new(FenceDecision::Plain);
    fence.writable = "/opt/open".into();
    let _seen = fence_for_this_thread(fence.shared());
    let made = installer(&[Path::new("/opt/open/npm")], None).unwrap();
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
