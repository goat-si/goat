//! Authorization facts and host boundary for the owner's browser.
use goat2_contracts::{RunId, ThreadId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeInputProvenance {
    Owner,
    TrustedDelegation,
    Untrusted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeBotState {
    NotBot,
    ActiveLocalOwner,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    OpenTab,
    ClaimTab,
    ListTabs,
    UseClaimedTab,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChromeAuthContext {
    pub thread_id: ThreadId,
    pub run_id: RunId,
    pub generation: u64,
    pub profile: Option<String>,
    pub lineage_owned: bool,
    pub provenance: ChromeInputProvenance,
    pub bot: ChromeBotState,
    pub action: ChromeAction,
}

pub fn authorize_chrome_access(ctx: &ChromeAuthContext) -> bool {
    ctx.lineage_owned
        && ctx.provenance != ChromeInputProvenance::Untrusted
        && ctx.bot != ChromeBotState::Refused
        && (ctx.bot != ChromeBotState::ActiveLocalOwner
            || ctx.provenance == ChromeInputProvenance::Owner)
}

pub trait ChromeExecutionAuthorizer: Send + Sync {
    fn context(
        &self,
        thread: &ThreadId,
        profile: Option<&str>,
        action: ChromeAction,
    ) -> Option<ChromeAuthContext>;
}

#[cfg(test)]
pub(crate) struct NoConsent;

#[cfg(test)]
impl ChromeExecutionAuthorizer for NoConsent {
    fn context(&self, _: &ThreadId, _: Option<&str>, _: ChromeAction) -> Option<ChromeAuthContext> {
        None
    }
}

#[cfg(test)]
pub(crate) struct TestChromeAuthorizer;

#[cfg(test)]
impl ChromeExecutionAuthorizer for TestChromeAuthorizer {
    fn context(
        &self,
        thread: &ThreadId,
        profile: Option<&str>,
        action: ChromeAction,
    ) -> Option<ChromeAuthContext> {
        Some(ChromeAuthContext {
            thread_id: thread.clone(),
            run_id: RunId::new("test"),
            generation: 1,
            profile: profile.map(str::to_owned),
            lineage_owned: true,
            provenance: ChromeInputProvenance::Owner,
            bot: ChromeBotState::NotBot,
            action,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_and_local_bot_are_allowed_but_untrusted_facts_fail_closed() {
        let mut c = TestChromeAuthorizer
            .context(&ThreadId::new("owner"), None, ChromeAction::OpenTab)
            .unwrap();
        assert!(authorize_chrome_access(&c));
        c.bot = ChromeBotState::ActiveLocalOwner;
        assert!(authorize_chrome_access(&c));
        c.provenance = ChromeInputProvenance::TrustedDelegation;
        assert!(!authorize_chrome_access(&c));
        c.bot = ChromeBotState::NotBot;
        assert!(authorize_chrome_access(&c));
        c.lineage_owned = false;
        assert!(!authorize_chrome_access(&c));
        c.lineage_owned = true;
        c.provenance = ChromeInputProvenance::Untrusted;
        assert!(!authorize_chrome_access(&c));
        c.provenance = ChromeInputProvenance::Owner;
        c.bot = ChromeBotState::Refused;
        assert!(!authorize_chrome_access(&c));
    }
}
