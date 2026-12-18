//! What the CLI and the daemon both say: the install commands an invite carries, the advice after a compromised
//! revoke, and the download relay. P2-A delegated these `shared.go` symbols to this lane.
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/daemon/shared.go:16-110,194-213` (`DefaultDownloadRelay`,
//! `InstallCommand`, `InstallCommandWindows`, `LoginCommand`, `LoginCommandWindows`, `psWord`, `shellWord`,
//! `CompromisedNextSteps`, `DownloadRelayOf`).

use goat2_pen_proto::mesh::record::Account;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::binary;

/// Serves install.sh and the release binaries when config.json names no download relay.
pub const DEFAULT_DOWNLOAD_RELAY: &str = "https://goat2-pen-relay.pos090001.workers.dev";

/// `InstallCommand`: installs pen on a new machine and joins; with no download relay (a Dev node) the join command
/// of this channel's binary.
pub fn install_command(ch: ChannelTag, download_relay: &str, token: &str) -> String {
    if download_relay.is_empty() {
        return format!("{} join {}", binary(ch), shell_word(token));
    }
    format!(
        "curl -fsSL {} | sh -s -- --join {}",
        shell_word(&format!("{download_relay}/install.sh")),
        shell_word(token)
    )
}

/// `LoginCommand`.
pub fn login_command(ch: ChannelTag, download_relay: &str) -> String {
    if download_relay.is_empty() {
        return format!("{} login", binary(ch));
    }
    format!(
        "curl -fsSL {} | sh -s -- --login",
        shell_word(&format!("{download_relay}/install.sh"))
    )
}

/// `InstallCommandWindows`.
pub fn install_command_windows(ch: ChannelTag, download_relay: &str, token: &str) -> String {
    if download_relay.is_empty() {
        return format!("{} join {}", binary(ch), ps_word(token));
    }
    format!("{} --join {}", ps_installer(download_relay), ps_word(token))
}

/// `LoginCommandWindows`.
pub fn login_command_windows(ch: ChannelTag, download_relay: &str) -> String {
    if download_relay.is_empty() {
        return format!("{} login", binary(ch));
    }
    format!("{} --login", ps_installer(download_relay))
}

fn ps_installer(download_relay: &str) -> String {
    format!(
        "& ([scriptblock]::Create((irm {})))",
        ps_word(&format!("{download_relay}/install.ps1"))
    )
}

/// `psWord`: single quotes for PowerShell, a quote (or a typographic one, U+2018 to U+201B) written twice.
pub fn ps_word(s: &str) -> String {
    let mut b = String::with_capacity(s.len() + 2);
    b.push('\'');
    for c in s.chars() {
        b.push(c);
        if c == '\'' || ('\u{2018}'..='\u{201b}').contains(&c) {
            b.push(c);
        }
    }
    b.push('\'');
    b
}

/// `shellWord`: a plain URL or token as it is, anything else single-quoted.
pub fn shell_word(s: &str) -> String {
    let plain = s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || ":/._-".contains(c));
    if plain {
        return s.to_owned();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// `CompromisedNextSteps`: what to do after revoking a stolen member of a mesh bound to `acct` ("" when unbound).
pub fn compromised_next_steps(name: &str, acct: Option<&Account>) -> String {
    let Some(acct) = acct else {
        return String::new();
    };
    format!(
        "{name} may still hold a Google sign-in for this mesh's account. Run goat2-pen lock on so new machines need approval, and change the Google password. goat2-pen ls warns when {} refused to forget it.",
        acct.login_url
    )
}

/// `DownloadRelayOf`: the configured download relay, else the release Worker; a Dev node has none.
pub fn download_relay_of(ch: ChannelTag, cfg: &Config) -> String {
    if !cfg.download_relay.is_empty() {
        return cfg.download_relay.clone();
    }
    if ch == ChannelTag::Dev {
        return String::new();
    }
    DEFAULT_DOWNLOAD_RELAY.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_quote_as_go_does() {
        let ch = ChannelTag::Release;
        assert_eq!(
            install_command(ch, "https://r.example", "goat2pen1_AbC-d_"),
            "curl -fsSL https://r.example/install.sh | sh -s -- --join goat2pen1_AbC-d_"
        );
        assert_eq!(install_command(ch, "", "t"), "goat2-pen join t");
        assert_eq!(shell_word("a b'c"), "'a b'\\''c'");
        assert_eq!(ps_word("it's \u{2019}"), "'it''s \u{2019}\u{2019}'");
        assert_eq!(
            install_command_windows(ch, "https://r.example", "tok"),
            "& ([scriptblock]::Create((irm 'https://r.example/install.ps1'))) --join 'tok'"
        );
        assert_eq!(download_relay_of(ChannelTag::Dev, &Config::default()), "");
        assert_eq!(compromised_next_steps("x", None), "");
    }
}
