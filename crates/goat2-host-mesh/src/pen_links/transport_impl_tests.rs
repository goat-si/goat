//! `pen_binary` under `GOAT_PEN_IMPL`: the default resolves exactly as before (same names, same order), and `rust`
//! finds only the Rust executable, in the same order, never Go instead.

use goat2_mesh::pen::{ImplSelection, PenChannel};

use super::resolve_pen_binary;

fn touch(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, b"").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    p
}

/// Today's names, from the selection's resolver, for the default values; the Rust names for rust.
#[test]
fn default_names_are_todays() {
    let exe = std::env::consts::EXE_SUFFIX;
    for value in [None, Some(""), Some("go"), Some("other")] {
        let s = ImplSelection::from_value(value.map(std::ffi::OsStr::new));
        assert_eq!(
            s.binary_name(PenChannel::Release),
            format!("goat2-pen{exe}")
        );
        assert_eq!(
            s.binary_name(PenChannel::Dev),
            format!("goat2-dev-pen{exe}")
        );
    }
    assert_eq!(
        ImplSelection::RUST.binary_name(PenChannel::Release),
        format!("goat2-pen-rust{exe}")
    );
}

#[test]
fn rust_resolves_in_the_same_order_and_never_falls_back_to_go() {
    let root = tempfile::tempdir().unwrap();
    let bundle = root.path().join("bundle");
    let path_dir = root.path().join("path");
    let home = root.path().join("home");
    let local_bin = home.join(".local").join("bin");
    let go = ImplSelection::GO.binary_name(PenChannel::Release);
    let rust = ImplSelection::RUST.binary_name(PenChannel::Release);
    let path_var = Some(std::ffi::OsString::from(path_dir.as_os_str()));
    let find =
        |name: &str| resolve_pen_binary(name, Some(&bundle), path_var.clone(), Some(home.clone()));

    // only Go anywhere: the default finds it, rust finds nothing (Pen off, never Go)
    let bundled_go = touch(&bundle, &go);
    touch(&path_dir, &go);
    touch(&local_bin, &go);
    assert_eq!(find(&go), Some(bundled_go.clone()));
    assert_eq!(find(&rust), None);

    // Rust in ~/.local/bin, then on PATH, then beside the host: the bundled copy wins, as for Go
    let local_rust = touch(&local_bin, &rust);
    assert_eq!(find(&rust), Some(local_rust));
    let path_rust = touch(&path_dir, &rust);
    assert_eq!(find(&rust), Some(path_rust));
    let bundled_rust = touch(&bundle, &rust);
    assert_eq!(find(&rust), Some(bundled_rust));
    // and the default still finds the same Go as before
    assert_eq!(find(&go), Some(bundled_go));

    // fail-closed: a non-executable goat2-pen-rust is ignored on Unix (never treated as runnable)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let nonexec_dir = root.path().join("nonexec");
        std::fs::create_dir_all(&nonexec_dir).unwrap();
        let nonexec = nonexec_dir.join(&rust);
        std::fs::write(&nonexec, b"not executable").unwrap();
        std::fs::set_permissions(&nonexec, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            resolve_pen_binary(&rust, Some(&nonexec_dir), None, None),
            None
        );
    }
}
