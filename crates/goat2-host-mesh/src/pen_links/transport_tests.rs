//! Where the host finds goat2-pen-rust, and that agents cannot change the one it runs.

use goat2_mesh::pen::PenChannel;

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

#[test]
fn the_bundled_copy_comes_first_and_another_program_never_stands_in() {
    let root = tempfile::tempdir().unwrap();
    let bundle = root.path().join("bundle");
    let path_dir = root.path().join("path");
    let home = root.path().join("home");
    let local_bin = home.join(".local").join("bin");
    let exe = std::env::consts::EXE_SUFFIX;
    let name = goat2_mesh::pen::binary_name(PenChannel::Release);
    assert_eq!(name, format!("goat2-pen-rust{exe}"));
    assert_eq!(
        goat2_mesh::pen::binary_name(PenChannel::Dev),
        format!("goat2-dev-pen-rust{exe}")
    );
    let path_var = Some(std::ffi::OsString::from(path_dir.as_os_str()));
    let find = || resolve_pen_binary(&name, Some(&bundle), path_var.clone(), Some(home.clone()));

    touch(&bundle, &format!("goat2-pen{exe}"));
    assert_eq!(find(), None, "a goat2-pen from an earlier version");
    // in ~/.local/bin, then on PATH, then beside the host
    for dir in [&local_bin, &path_dir, &bundle] {
        let program = touch(dir, &name);
        assert_eq!(find(), Some(program));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = root.path().join("nonexec");
        let program = touch(&dir, &name);
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(resolve_pen_binary(&name, Some(&dir), None, None), None);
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
