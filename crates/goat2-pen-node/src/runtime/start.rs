//! What runs before a daemon may touch its home. [`preflight`] is the D7a refusal: on the folder alone, before the
//! home is opened (which may create, restrict or claim it), before any lock, write or socket, it refuses the other
//! channel's default home and any home holding account or deletion state the Rust daemon cannot honour yet, naming
//! the file. [`check_config`] is the start check of config.json Go runs in `New` and `goat2-pen up`.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/shared.go:196-212` (`ConfigError`,
//! `CheckConfig`; `ValidRelays` is `mesh.ValidRelayList`, here `goat2_pen_proto::tokens::invite::valid_relay_list`)
//! and the blueprint's D7a start rule over `goat2_pen_store::account_state::check_home`.

use std::path::Path;

use goat2_pen_proto::tokens::invite::valid_relay_list;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::account_state::check_home;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs;

/// A config.json the daemon cannot start with; starting again cannot fix it, so a service start that hits it exits 0.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct ConfigError {
    pub reason: String,
}

/// `CheckConfig`: no relay is fine (direct / Tailscale only); configured relays must pass the invite token rules.
pub fn check_config(cfg: &Config) -> Result<(), ConfigError> {
    let relays = cfg.relay_list();
    if relays.is_empty() {
        return Ok(());
    }
    valid_relay_list(&relays).map_err(|e| ConfigError {
        reason: format!(
            "the relays in config.json cannot be used ({e}); replace them with goat2-pen up --relay <https URL> (repeat --relay for more; goat2-pen relay ls lists them)"
        ),
    })
}

/// The D7a start refusal for the home folder `dir` (read only: nothing is created, locked or written):
/// [`channel_preflight`], then the account and deletion state a daemon without the account lane cannot honour.
pub fn preflight(ch: ChannelTag, dir: &Path) -> Result<(), String> {
    channel_preflight(ch, dir)?;
    check_home(dir, ch).map_err(|r| r.to_string())
}

/// The start refusal of a daemon that honours account state (D7a lifted, [`super::Options::honour_accounts`]): only
/// the other channel's default folder (read only).
pub fn channel_preflight(ch: ChannelTag, dir: &Path) -> Result<(), String> {
    if dirs::is_other_channels_default(ch, dir, dirs::user_home().as_deref()) {
        return Err(format!(
            "{} is the other Pen 2 channel's default folder; this {} never uses it",
            dir.display(),
            dirs::binary(ch)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_check_as_go() {
        assert!(check_config(&Config::default()).is_ok());
        let mut c = Config::default();
        c.set_relays(&["https://relay.example".into()]);
        assert!(check_config(&c).is_ok());
        c.set_relays(&["ftp://relay.example".into()]);
        let e = check_config(&c).unwrap_err().to_string();
        assert!(
            e.starts_with("the relays in config.json cannot be used (relay \"ftp://relay.example\": scheme must be https or wss)"),
            "{e}"
        );
    }
}
