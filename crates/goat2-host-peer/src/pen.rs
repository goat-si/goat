//! This host's Pen 2 service name and its own Pen channel and node, found from its data folder.
//! Moved out of goat2-host's `pen_service.rs` (PART_HOT Wave 2 W2-boot); goat2-host re-exports them
//! at `goat2_host::pen_service`.

use std::path::Path;

use goat2_mesh::pen::{PenChannel, PenNode};

/// The service name other hosts dial.
pub const SERVICE: &str = "goat2";

/// The Pen channel of a host: the Dev app's data folder `.goat2-dev` (exactly that name) is Dev, any other release
/// (lane E P3 on 680b773895: a scratch folder named "x-dev" must not pick Dev).
pub fn pen_channel(data_dir: &Path) -> PenChannel {
    let dev = data_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == ".goat2-dev");
    if dev {
        PenChannel::Dev
    } else {
        PenChannel::Release
    }
}

/// This host's node: `<data dir>/pen` of its channel (never `$GOAT2_PEN_HOME` from the environment).
pub fn pen_node(data_dir: &Path) -> PenNode {
    let dir = data_dir.join("pen");
    let dir = dir.to_string_lossy();
    PenNode::locate(
        Some(&dir),
        Path::new("/"),
        Path::new("/"),
        pen_channel(data_dir),
    )
}

/// Whether this host runs a managed `goat2-pen` for node now. A node of this channel runs unless it left its mesh
/// (`left`) or was marked down (`down`). A fresh install (no channel record and no identity in the folder, which may
/// not exist yet) runs too: `goat2-pen` makes the folder private to this user and writes this channel's record
/// itself, and the person needs it running to sign in (the account routes talk to its control socket). Another
/// channel's folder, an unreadable record and an older node with an identity but no record (Pen asks a person to mark
/// it) never start.
pub fn should_supervise(node: &PenNode) -> bool {
    if node.left_mesh() || node.dir.join("down").exists() {
        return false;
    }
    match node.check_channel() {
        Ok(()) => true,
        Err(goat2_mesh::pen::NodeError::NoRecord(_)) => matches!(
            std::fs::symlink_metadata(node.dir.join("identity.json")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound
        ),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // P0 fresh install: a machine with no Pen node yet runs a goat2-pen so the person can sign in; another channel's
    // folder, a left or downed node (also one without a record) and an older node with an identity but no channel
    // record never start one.
    #[test]
    fn only_this_channels_node_or_a_fresh_install_is_supervised() {
        // Numeric names only (a Debug SystemTime has colons, which Windows refuses); removed even when a check fails.
        struct Root(std::path::PathBuf);
        impl Drop for Root {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Root(std::env::temp_dir().join(format!(
            "goat2-host-peer-supervise-{}-{nanos}",
            std::process::id()
        )));
        let root = &root.0;
        let case = |name: &str, files: &[(&str, &str)]| {
            let data = root.join(name);
            std::fs::create_dir_all(&data).unwrap();
            for (f, body) in files {
                std::fs::create_dir_all(data.join("pen")).unwrap();
                std::fs::write(data.join("pen").join(f), body).unwrap();
            }
            should_supervise(&pen_node(&data))
        };
        let fresh = root.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        assert!(matches!(
            pen_node(&fresh).check_channel(),
            Err(goat2_mesh::pen::NodeError::NoRecord(_))
        ));
        assert!(case("fresh", &[]), "no pen folder: fresh install");
        std::fs::create_dir_all(root.join("empty/pen")).unwrap();
        assert!(case("empty", &[]), "an empty pen folder: fresh install");
        assert!(
            case("ours", &[("channel", "release\n")]),
            "this channel's node"
        );
        assert!(
            !case("other", &[("channel", "dev\n")]),
            "another channel's folder"
        );
        assert!(
            !case("legacy", &[("identity.json", "{}")]),
            "an older node waits for a person"
        );
        assert!(!case("left", &[("left", "")]));
        assert!(!case("down", &[("down", "")]));
        assert!(!case(
            "ours-left",
            &[("channel", "release\n"), ("left", "")]
        ));
        assert!(!case(
            "ours-down",
            &[("channel", "release\n"), ("down", "")]
        ));
    }
}
