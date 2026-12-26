//! Agent browser policy, read live at every agent tab call (Part 6A-4).
//!
//! A person decides whether agents may use browser tabs on this host: the
//! [HostSettings::enable_agent_browser_access] switch and the built-in "browser" skill toggle
//! ([HostSettings::disabled_built_in_skills]). The tab dispatcher ([super::tabs]) asks a
//! [BrowserPolicySource] before anything else, so a switch flipped mid-cell refuses the next call
//! with "browser_disabled" and nothing reaches a browser. The supervisor's default source denies:
//! a host that forgets to install one never lets agents drive tabs.
//!
//! The policy governs agent use only (GOAT 1 ProviderSessionManager.ts:264-289 toggles the agent
//! browser capability the same way); a person's own tabs and live view are not affected.

use goat2_contracts::HostSettings;
use goat2_contracts::blocked_browser_hosts::{MAX_PORT_ENTRIES, port_entry};
use goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction;
use tokio::sync::watch;

/// Name of the built-in skill whose toggle also turns agent browser use off.
pub const BROWSER_SKILL: &str = "browser";

/// What the person currently allows agents to do with browser tabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPolicy {
    /// [HostSettings::enable_agent_browser_access].
    pub agent_access: bool,
    /// The built-in "browser" skill is turned off.
    pub skill_disabled: bool,
    /// [HostSettings::blocked_browser_hosts] (Track 6A-2): normalized hosts no agent tab may reach, checked by the
    /// tab dispatcher and stamped by [super::headless_browser::FallbackTabPort] on every frame sent to a browser.
    pub blocked_hosts: Vec<String>,
    /// [HostSettings::browser_capture_redaction]: where browsers hide secrets in captures.
    pub capture_redaction: BrowserCaptureRedaction,
}

impl BrowserPolicy {
    /// Refuses every agent tab call.
    pub const DENY: Self = Self {
        agent_access: false,
        skill_disabled: true,
        blocked_hosts: Vec::new(),
        capture_redaction: BrowserCaptureRedaction::All,
    };

    /// Reads the policy from host settings. While a Vault fence is installed the host's own ports are blocked as well.
    pub fn from_settings(settings: &HostSettings) -> Self {
        let ports = goat2_engine_api::vault_fence::denied_ports();
        let own = ports.into_iter().take(MAX_PORT_ENTRIES).map(port_entry);
        Self {
            agent_access: settings.enable_agent_browser_access,
            skill_disabled: settings
                .disabled_built_in_skills
                .iter()
                .any(|skill| skill == BROWSER_SKILL),
            blocked_hosts: settings
                .blocked_browser_hosts
                .iter()
                .cloned()
                .chain(own)
                .collect(),
            capture_redaction: settings.browser_capture_redaction,
        }
    }

    /// True when agents may use browser tabs.
    pub fn allows_agents(&self) -> bool {
        self.agent_access && !self.skill_disabled
    }
}

/// Where the tab dispatcher reads the live [BrowserPolicy].
pub trait BrowserPolicySource: Send + Sync {
    fn browser_policy(&self) -> BrowserPolicy;
}

/// The supervisor default: agents may not use tabs until the host installs a real source.
#[derive(Debug, Default, Clone, Copy)]
pub struct DenyAllBrowserPolicy;

impl BrowserPolicySource for DenyAllBrowserPolicy {
    fn browser_policy(&self) -> BrowserPolicy {
        BrowserPolicy::DENY
    }
}

/// Live policy over the host settings watch ([goat2_host_kit::settings::SettingsStore::watch]).
/// A closed watch (the settings store is gone) denies.
pub struct SettingsBrowserPolicy {
    settings: watch::Receiver<HostSettings>,
}

impl SettingsBrowserPolicy {
    pub fn new(settings: watch::Receiver<HostSettings>) -> Self {
        Self { settings }
    }
}

impl BrowserPolicySource for SettingsBrowserPolicy {
    fn browser_policy(&self) -> BrowserPolicy {
        if self.settings.has_changed().is_err() {
            return BrowserPolicy::DENY;
        }
        BrowserPolicy::from_settings(&self.settings.borrow())
    }
}

/// Allows agents; for tests that exercise tab calls.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowAllBrowserPolicy;

#[cfg(any(test, feature = "test-support"))]
impl BrowserPolicySource for AllowAllBrowserPolicy {
    fn browser_policy(&self) -> BrowserPolicy {
        BrowserPolicy {
            agent_access: true,
            skill_disabled: false,
            blocked_hosts: Vec::new(),
            capture_redaction: BrowserCaptureRedaction::All,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_policy_follows_switch_and_skill_toggle_live() {
        let (tx, rx) = watch::channel(HostSettings::default());
        let policy = SettingsBrowserPolicy::new(rx);
        assert!(policy.browser_policy().allows_agents());

        tx.send_modify(|s| s.enable_agent_browser_access = false);
        assert!(!policy.browser_policy().allows_agents());

        tx.send_modify(|s| {
            s.enable_agent_browser_access = true;
            s.disabled_built_in_skills = vec![BROWSER_SKILL.to_owned()];
        });
        let now = policy.browser_policy();
        assert!(now.agent_access && now.skill_disabled && !now.allows_agents());

        assert_eq!(
            now.capture_redaction,
            BrowserCaptureRedaction::SkipLocalhost
        );
        tx.send_modify(|s| s.browser_capture_redaction = BrowserCaptureRedaction::Off);
        assert_eq!(
            policy.browser_policy().capture_redaction,
            BrowserCaptureRedaction::Off
        );
    }

    /// The person's list stays as it is, and without a fence nothing is added.
    #[test]
    fn a_fence_blocks_the_hosts_own_port_for_agents() {
        use goat2_contracts::blocked_browser_hosts::url_is_blocked;
        use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
        let settings = HostSettings {
            blocked_browser_hosts: vec!["bank.example".to_owned()],
            ..Default::default()
        };
        let (_tx, rx) = watch::channel(settings);
        let policy = SettingsBrowserPolicy::new(rx);
        assert_eq!(policy.browser_policy().blocked_hosts, ["bank.example"]);
        let fence = FixedFence::new(FenceDecision::Plain);
        let port = fence.ports[0];
        let _seen = fence_for_this_thread(fence.shared());
        let hosts = policy.browser_policy().blocked_hosts;
        assert_eq!(hosts, ["bank.example".to_owned(), format!(":{port}")]);
        assert!(url_is_blocked(&format!("http://localhost:{port}/"), &hosts));
        assert!(!url_is_blocked("http://localhost:3000/", &hosts));
    }

    #[test]
    fn closed_settings_watch_and_default_source_deny() {
        let (tx, rx) = watch::channel(HostSettings::default());
        let policy = SettingsBrowserPolicy::new(rx);
        drop(tx);
        assert_eq!(policy.browser_policy(), BrowserPolicy::DENY);
        assert!(!DenyAllBrowserPolicy.browser_policy().allows_agents());
    }
}
