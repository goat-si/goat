use super::*;

#[test]
fn a_check_passes_over_later_copies_that_macos_asks_about() {
    let copies = || {
        ["/first", "/second", "/third"]
            .map(PathBuf::from)
            .into_iter()
    };
    let _asks = ["/first", "/second"].map(|copy| test_support::ask_about(Path::new(copy)));
    let tried: Vec<PathBuf> = for_a_check(copies()).collect();
    assert_eq!(tried, [Path::new("/first"), Path::new("/third")]);
}

/// The same rule as goat_held in runtime_install_probe.rs of goat2-host-service.
#[cfg(target_os = "macos")]
#[test]
fn the_mark_says_whether_macos_asks() {
    use std::os::unix::ffi::OsStrExt as _;
    let scratch = tempfile::tempdir().unwrap();
    let marked = |name: &str, body: &str, mark: Option<&str>| {
        let path = scratch.path().join(name);
        if name.ends_with(".app") {
            std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
        } else {
            std::fs::write(&path, body).unwrap();
        }
        if let Some(mark) = mark {
            let file = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: both names end with a NUL, and the mark is as long as said.
            let set = unsafe {
                let (name, mark) = (c"com.apple.quarantine", mark.as_bytes());
                libc::setxattr(
                    file.as_ptr(),
                    name.as_ptr(),
                    mark.as_ptr().cast(),
                    mark.len(),
                    0,
                    0,
                )
            };
            assert_eq!(set, 0);
        }
        path
    };
    let asks = |path: &Path| mac::would_ask(path, || false);

    let new = marked("new", "\u{7f}", Some("0181;65a1b2c3;Homebrew Cask;"));
    assert!(asks(&new));
    assert!(!mac::would_ask(&new, || true), "Gatekeeper is off");
    let link = scratch.path().join("link");
    std::os::unix::fs::symlink(&new, &link).unwrap();
    assert!(asks(&link));
    assert_eq!(
        mark(&link).as_deref(),
        Some("0181;65a1b2c3;Homebrew Cask; 0181;65a1b2c3;Homebrew Cask;")
    );

    for (name, body, mark) in [
        ("allowed", "\u{7f}", Some("01c1;65a1b2c3;Homebrew Cask;")),
        ("unmarked", "\u{7f}", None),
        ("empty", "\u{7f}", Some("")),
        ("odd", "\u{7f}", Some("what;65a1b2c3;;")),
        ("script", "#!/bin/sh\n", Some("0181;65a1b2c3;;")),
    ] {
        assert!(!asks(&marked(name, body, mark)), "{name}");
    }

    // For an app either answer counts.
    marked("new.app", "", Some("0181;65a1b2c3;;"));
    marked("allowed.app", "", Some("01c1;65a1b2c3;;"));
    for (program, mark, expected) in [
        ("new.app/Contents/MacOS/unmarked", None, true),
        ("new.app/Contents/MacOS/new", Some("0181;;;"), true),
        ("new.app/Contents/MacOS/allowed", Some("01c1;;;"), false),
        ("allowed.app/Contents/MacOS/new", Some("0181;;;"), false),
    ] {
        assert_eq!(
            asks(&marked(program, "\u{7f}", mark)),
            expected,
            "{program}"
        );
    }
}
