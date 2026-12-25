//! The commands and skills a session reported stay with a sleeping chat when the host restarts,
//! for the same account and settings only.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{
    ProviderProbeResult, ServerProviderAuthStatus, ServerProviderSlashCommand, ServerProviderState,
    ServerProviderWorkspaceSnapshot,
};

use super::*;
use crate::api::WsHost;
use crate::core::Host;
use crate::engine::{EngineError, EngineFactory, ProviderTarget};

/// Signed in as `email`; finds no commands or skills of its own.
struct SignedIn {
    email: Mutex<Option<&'static str>>,
    /// Whether a check without an email still says that someone is signed in.
    unnamed: AtomicBool,
    signed_out: AtomicBool,
}

#[async_trait::async_trait]
impl EngineFactory for SignedIn {
    async fn start(
        &self,
        _: crate::engine::SessionSpec,
    ) -> Result<crate::engine::EngineHandle, EngineError> {
        Err(EngineError::Unavailable("test".into()))
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        crate::engine::codex::codex_capabilities()
    }
    async fn probe_instance(&self, _: &ProviderTarget) -> Result<ProviderProbeResult, EngineError> {
        let mut probe = status_only(ServerProviderState::Ready, "");
        if let Some(email) = *self.email.lock().unwrap() {
            probe.auth.status = ServerProviderAuthStatus::Authenticated;
            probe.auth.email = Some(email.into());
        } else if self.signed_out.load(SeqCst) {
            probe.auth.status = ServerProviderAuthStatus::Unauthenticated;
        } else if self.unnamed.load(SeqCst) {
            probe.auth.status = ServerProviderAuthStatus::Authenticated;
            probe.auth.auth_type = Some("pay-as-you-go".into());
        }
        Ok(probe)
    }
}

fn command(name: &str) -> ServerProviderSlashCommand {
    ServerProviderSlashCommand {
        name: name.into(),
        description: None,
        input: None,
    }
}

async fn open(dir: &Path, email: Option<&'static str>) -> (Host, Arc<SignedIn>) {
    let mut opts =
        crate::core::HostOptions::new(dir.to_path_buf(), 1, "test".into(), "/tmp".into());
    opts.skills_home_dir = Some(dir.join("no-home"));
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let stall = crate::stall::StallRecorder::open(dir).unwrap();
    let factory = Arc::new(SignedIn {
        email: Mutex::new(email),
        unnamed: AtomicBool::new(false),
        signed_out: AtomicBool::new(false),
    });
    let host = Host::open(opts, Arc::new(store), factory.clone(), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host.providers_ready(Duration::from_secs(10))
        .await
        .expect("provider list");
    (host, factory)
}

async fn close(host: Host) {
    host.shutdown().await;
}

fn report(host: &Host, thread: &str, cwd: &str, name: &str) {
    let providers = &host.inner.providers;
    providers.record_live_catalog(
        host,
        "codex",
        cwd,
        providers.workspace_epoch("codex"),
        UsageProducer::new(thread.into(), 1),
        format!("session-{thread}"),
        vec![command(name)],
        vec![],
    );
}

fn snapshot(host: &Host, cwd: &str) -> Option<ServerProviderWorkspaceSnapshot> {
    host.current_providers()?
        .into_iter()
        .find(|p| p.instance_id.as_str() == "codex")?
        .workspace_snapshots?
        .into_iter()
        .find(|s| s.cwd == cwd)
}

fn commands(host: &Host, cwd: &str) -> Option<Vec<String>> {
    snapshot(host, cwd).map(|s| s.slash_commands.into_iter().map(|c| c.name).collect())
}

fn names(name: &str) -> Option<Vec<String>> {
    Some(vec![name.to_owned()])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sleeping_chat_keeps_its_commands_across_two_restarts() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    report(&host, "one", "/one", "review");
    report(&host, "two", "/two", "deploy");
    let reported_at = snapshot(&host, "/one").unwrap().checked_at;
    close(host).await;

    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    assert_eq!(commands(&host, "/one"), names("review"));
    assert_eq!(commands(&host, "/two"), names("deploy"));
    assert_eq!(
        snapshot(&host, "/one").unwrap().checked_at,
        reported_at,
        "the list still says when it was reported"
    );
    // Only one chat wakes up; the other one still sleeps through the next restart.
    report(&host, "one", "/one", "review-2");
    assert_eq!(commands(&host, "/one"), names("review-2"));
    close(host).await;

    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    assert_eq!(commands(&host, "/one"), names("review-2"));
    assert_eq!(commands(&host, "/two"), names("deploy"));
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_account_never_sees_the_saved_commands() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    report(&host, "one", "/one", "review");
    close(host).await;

    let (host, _) = open(dir.path(), Some("b@example.com")).await;
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
    // The first account's list was dropped, not hidden.
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_switch_outside_goat_drops_the_lists_and_later_reports() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, factory) = open(dir.path(), Some("a@example.com")).await;
    let epoch = host.inner.providers.workspace_epoch("codex");
    report(&host, "one", "/one", "review");
    *factory.email.lock().unwrap() = Some("b@example.com");
    host.inner
        .providers
        .refresh(&host, Some("codex"))
        .await
        .unwrap();
    assert_eq!(commands(&host, "/one"), None);
    // The session of the first account is still open and reports again.
    host.inner.providers.record_live_catalog(
        &host,
        "codex",
        "/one",
        epoch,
        UsageProducer::new("one".into(), 1),
        "session-one".into(),
        vec![command("late")],
        vec![],
    );
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
    let (host, _) = open(dir.path(), Some("b@example.com")).await;
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_commands_stay_hidden_while_the_account_is_unknown() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    report(&host, "one", "/one", "review");
    close(host).await;

    let (host, factory) = open(dir.path(), None).await;
    assert_eq!(commands(&host, "/one"), None);
    *factory.email.lock().unwrap() = Some("a@example.com");
    host.inner
        .providers
        .refresh(&host, Some("codex"))
        .await
        .unwrap();
    assert_eq!(commands(&host, "/one"), names("review"));
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_switch_through_an_unnamed_account_drops_the_lists() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, factory) = open(dir.path(), Some("a@example.com")).await;
    let epoch = host.inner.providers.workspace_epoch("codex");
    report(&host, "one", "/one", "review");
    let refresh = || (host.inner.providers).refresh(&host, Some("codex"));
    factory.unnamed.store(true, SeqCst);
    *factory.email.lock().unwrap() = None;
    refresh().await.unwrap();
    assert_eq!(commands(&host, "/one"), None);
    *factory.email.lock().unwrap() = Some("b@example.com");
    refresh().await.unwrap();
    assert_eq!(commands(&host, "/one"), None);
    assert_ne!(host.inner.providers.workspace_epoch("codex"), epoch);
    close(host).await;
    let (host, _) = open(dir.path(), Some("b@example.com")).await;
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_before_the_account_is_known_is_saved_once_it_is() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, factory) = open(dir.path(), None).await;
    report(&host, "one", "/one", "review");
    *factory.email.lock().unwrap() = Some("a@example.com");
    (host.inner.providers)
        .refresh(&host, Some("codex"))
        .await
        .unwrap();
    close(host).await;
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    assert_eq!(commands(&host, "/one"), names("review"));
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_from_before_a_sign_in_outside_goat_is_not_the_new_accounts() {
    let dir = crate::server::test_support::private_tempdir();
    let (host, factory) = open(dir.path(), None).await;
    let refresh = || (host.inner.providers).refresh(&host, Some("codex"));
    report(&host, "one", "/one", "review");
    factory.signed_out.store(true, SeqCst);
    refresh().await.unwrap();
    assert_eq!(
        commands(&host, "/one"),
        names("review"),
        "still the session's own"
    );
    *factory.email.lock().unwrap() = Some("b@example.com");
    refresh().await.unwrap();
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
    let (host, _) = open(dir.path(), Some("b@example.com")).await;
    assert_eq!(commands(&host, "/one"), None);
    close(host).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_file_restores_nothing_and_the_host_starts() {
    let dir = crate::server::test_support::private_tempdir();
    std::fs::write(
        dir.path().join("session-catalog-cache.json"),
        b"{\"version\":",
    )
    .unwrap();
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    assert_eq!(commands(&host, "/one"), None);
    report(&host, "one", "/one", "review");
    close(host).await;
    let (host, _) = open(dir.path(), Some("a@example.com")).await;
    assert_eq!(commands(&host, "/one"), names("review"));
    close(host).await;
}
