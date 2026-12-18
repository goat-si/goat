//! The direct listener's board (`directStatus`): the state `status` and `watch.snapshot` show, which P2-F's
//! listener drives. Until P2-F lands, a node asked for a listener (`GOAT2_PEN_DIRECT`) reports Go's `failed` state
//! with the reason and the mode it was asked for, as Go does for a listener that cannot start; the node keeps running.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/direct.go:294-363` (`directStatus`, the mode set
//! by `startDirect`) and `pen/internal/cli/common.go` (`directListen`, `DefaultDirectPort`).

use std::sync::Mutex;

use goat2_pen_proto::wire::ChannelTag;

/// Mode `off` (`DirectModeOff`).
pub const MODE_OFF: &str = "off";
/// Mode `lan` (`DirectModeLAN`).
pub const MODE_LAN: &str = "lan";
/// Mode `tailnet` (`DirectModeTailnet`).
pub const MODE_TAILNET: &str = "tailnet";

/// Why a P2-A node reports `failed` when asked for a listener.
pub const NOT_PORTED: &str =
    "goat2-pen-rust has no direct listener yet; this node runs on its relays";

/// What `GOAT2_PEN_DIRECT` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectRequest {
    Off,
    /// A listener on `addr` (lan mode); `private_peers_only` for `lan` / `on`.
    Listen {
        addr: String,
        private_peers_only: bool,
    },
    /// Listeners on the Tailscale addresses only.
    Tailnet,
}

/// `DefaultDirectPort`: 47021 for release, 47022 for Dev.
pub fn default_port(ch: ChannelTag) -> u16 {
    match ch {
        ChannelTag::Release => 47021,
        ChannelTag::Dev => 47022,
    }
}

impl DirectRequest {
    /// `directListen` plus the tailnet rule of `daemonOptions`.
    pub fn from_env(value: &str, ch: ChannelTag) -> Self {
        let v = value.trim();
        match v.to_lowercase().as_str() {
            "lan" | "on" => DirectRequest::Listen {
                addr: format!(":{}", default_port(ch)),
                private_peers_only: true,
            },
            "tailnet" => DirectRequest::Tailnet,
            "" | "off" | "none" | "false" | "0" => DirectRequest::Off,
            _ => DirectRequest::Listen {
                addr: v.to_owned(),
                private_peers_only: false,
            },
        }
    }
}

/// The listener's state as `directStatus` returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectStatus {
    /// "off", "failed" or the address it serves on.
    pub state: String,
    pub error: String,
    pub error_code: String,
    pub mode: String,
}

impl Default for DirectStatus {
    fn default() -> Self {
        DirectStatus {
            state: MODE_OFF.into(),
            error: String::new(),
            error_code: String::new(),
            mode: MODE_OFF.into(),
        }
    }
}

/// The board (Go's `d.direct.mu`); never held across an `.await`.
#[derive(Debug, Default)]
pub struct DirectBoard(Mutex<DirectStatus>);

impl DirectBoard {
    /// P2-A's `startDirect`: off stays off; a requested listener is `failed` with [`NOT_PORTED`] in its mode.
    pub fn start(&self, req: &DirectRequest) {
        let mode = match req {
            DirectRequest::Off => return self.set(DirectStatus::default()),
            DirectRequest::Listen { .. } => MODE_LAN,
            DirectRequest::Tailnet => MODE_TAILNET,
        };
        self.set(DirectStatus {
            state: "failed".into(),
            error: NOT_PORTED.into(),
            error_code: String::new(),
            mode: mode.into(),
        });
    }

    /// Replaces the state (P2-F); the caller publishes a snapshot through `Core::publish_snapshot`.
    pub fn set(&self, s: DirectStatus) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }

    /// `directStatus`.
    pub fn get(&self) -> DirectStatus {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_values_as_go_reads_them() {
        let r = ChannelTag::Release;
        assert_eq!(DirectRequest::from_env(" OFF ", r), DirectRequest::Off);
        assert_eq!(DirectRequest::from_env("", r), DirectRequest::Off);
        assert_eq!(
            DirectRequest::from_env("Tailnet", r),
            DirectRequest::Tailnet
        );
        assert_eq!(
            DirectRequest::from_env("on", ChannelTag::Dev),
            DirectRequest::Listen {
                addr: ":47022".into(),
                private_peers_only: true
            }
        );
        assert_eq!(
            DirectRequest::from_env("127.0.0.1:9", r),
            DirectRequest::Listen {
                addr: "127.0.0.1:9".into(),
                private_peers_only: false
            }
        );
        let b = DirectBoard::default();
        b.start(&DirectRequest::Tailnet);
        let s = b.get();
        assert_eq!((s.state.as_str(), s.mode.as_str()), ("failed", "tailnet"));
    }
}
