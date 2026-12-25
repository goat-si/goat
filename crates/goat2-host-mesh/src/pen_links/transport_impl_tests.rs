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

/// Pen runs without the fence, so one that agents can change is not started, also when it was found before the fence was up.
#[cfg(unix)]
#[tokio::test]
async fn a_pen_that_agents_can_change_is_not_started_while_the_fence_is_on() {
    use goat2_engine_api::vault_fence::fence_for_this_thread;
    use goat2_host_kit::fenced_start::test_support::FakeFence;
    use goat2_mesh::pen::{PenNode, ServiceTarget, encode_key32};

    use super::{PeerTransport, PenServiceTransport, check_pen};

    let dir = tempfile::tempdir().unwrap();
    let pen = dir.path().join("goat2-pen");
    let started = dir.path().join("started");
    // What a pipe of Pen says when it stands, and then an echo.
    let text = format!(
        "#!/bin/sh\ntouch '{}'\nprintf 'pen-ready v1 %s %s\\npen-path v1 relay https://r.example\\n' \"$3\" \"$5\" >&2\nexec cat\n",
        started.display()
    );
    std::fs::write(&pen, text).unwrap();
    std::fs::set_permissions(&pen, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let node = PenNode {
        dir: dir.path().join("node"),
        channel: PenChannel::Release,
    };
    std::fs::create_dir_all(&node.dir).unwrap();
    std::fs::write(node.dir.join("channel"), "release\n").unwrap();
    let target = ServiceTarget {
        node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        noise_pub: encode_key32(&[7u8; 32]),
    };
    let transport = PenServiceTransport::new(node, pen.clone());
    {
        let (_fence, _seen) = FakeFence::working()
            .with_writable(dir.path())
            .on_this_thread();
        assert!(check_pen(&pen).is_err());
        assert!(transport.open(target.clone()).await.is_err());
        assert!(!started.exists());
    }
    {
        // Agents cannot change this folder.
        let (_fence, _seen) = FakeFence::working().on_this_thread();
        assert_eq!(check_pen(&pen).unwrap(), pen);
    }
    let _none = fence_for_this_thread(None);
    assert_eq!(check_pen(&pen).unwrap(), pen);
    let stream = transport.open(target).await;
    assert!(stream.is_ok() && started.exists());
}
