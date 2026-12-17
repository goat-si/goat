//! The process-wide network path functions (L2-E): one path change reaches every relay winner set and every set of relay
//! tunnels of the process. In a binary of its own, because these functions act on process state.

use goat2_mobile_transport::pen::pathrace::{RelayWinnerCache, forget_paths, path_generation};
use goat2_mobile_transport::svc::tunnel_v2::{Tunnels, retire_process_tunnels};

#[test]
fn a_path_change_reaches_every_winner_set_and_every_tunnel_set() {
    // Two services' winner sets (the WebSocket manager's and the HTTP dialer's), each with a relay win.
    let (ws, http) = (RelayWinnerCache::new(), RelayWinnerCache::new());
    ws.note_winner("node-a", true);
    http.note_winner("node-a", true);
    let before = path_generation();
    let kept = ws.snapshot();
    forget_paths();
    assert_eq!(path_generation(), before + 1);
    assert!(!ws.relay_won_last("node-a"));
    assert!(!http.relay_won_last("node-a"));
    assert!(!kept.relay_won_last("node-a"), "a snapshot is of the old path too");
    // Wins after the change are kept as before.
    http.note_winner("node-b", true);
    assert!(http.relay_won_last("node-b"));

    let sets: Vec<Tunnels> = (0..3).map(|_| Tunnels::default()).collect();
    assert!(retire_process_tunnels() >= sets.len());
    drop(sets);
}

