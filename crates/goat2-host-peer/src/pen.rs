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
