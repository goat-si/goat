//! Authorization facts and host boundary for the owner's browser.
use goat2_contracts::{RunId, ThreadId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeInputProvenance {
    Owner,
    Other,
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
    pub provenance: ChromeInputProvenance,
    pub bot: ChromeBotState,
    pub action: ChromeAction,
}

pub fn authorize_chrome_access(ctx: &ChromeAuthContext) -> bool {
    ctx.bot != ChromeBotState::Refused
        && crate::screen::claim_run::current().is_none_or(|run| run == ctx.run_id.as_str())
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
            provenance: ChromeInputProvenance::Owner,
            bot: ChromeBotState::NotBot,
            action,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn active_threads_keep_extension_access_across_input_sources() {
        let mut c = TestChromeAuthorizer
            .context(&ThreadId::new("thread"), None, ChromeAction::OpenTab)
            .unwrap();
        for provenance in [ChromeInputProvenance::Owner, ChromeInputProvenance::Other] {
            c.provenance = provenance;
            c.bot = ChromeBotState::NotBot;
            assert!(authorize_chrome_access(&c));
            c.bot = ChromeBotState::ActiveLocalOwner;
            assert!(authorize_chrome_access(&c));
            c.bot = ChromeBotState::Refused;
            assert!(!authorize_chrome_access(&c));
        }
        c.bot = ChromeBotState::NotBot;
        crate::screen::claim_run::scope("older-run", async {
            assert!(!authorize_chrome_access(&c));
        })
        .await;
    }
}
