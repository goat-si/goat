//! Cursor factory: the shared ACP driver with the Cursor flavor for sessions, plus Cursor's own CLI
//! probe, sign-in and account usage limits.
use async_trait::async_trait;
use goat2_contracts::{
    EngineConfig, EngineRef, ProviderAuthMethod, ProviderAuthState, ProviderCapabilities,
    ProviderProbeResult, ProviderSetup,
};
use goat2_engine_acp::{AcpEngineFactory, AcpTimeouts, AttachmentResolver};
use goat2_engine_api::{
    EngineError, EngineFactory, EngineHandle, ProbeOptions, ProbeOutcome, ProviderTarget, SendGate,
    SessionSpec, TerminalLaunch, TextGenerationRequest, WorkspaceProbeResult,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::sync::mpsc;

pub struct CursorFactory {
    inner: AcpEngineFactory,
    auth: crate::auth::CursorAuth,
    /// The program for instances whose launch names none (`GOAT2_CURSOR_BIN`).
    binary: Option<PathBuf>,
    /// The host's data dir (GOAT's stored Cursor browser sign-ins), shared with the flavor.
    data_dir: Arc<OnceLock<PathBuf>>,
    /// What [Self::with_threads_dir] handed to the shared driver.
    threads_dir: Option<PathBuf>,
}
impl CursorFactory {
    pub fn new(binary: Option<PathBuf>) -> Self {
        let flavor = crate::flavor::Cursor::new(binary.clone());
        let data_dir = Arc::clone(&flavor.data_dir);
        Self {
            inner: AcpEngineFactory::new(Arc::new(flavor)),
            auth: crate::auth::CursorAuth::new().with_shared_data_dir(Arc::clone(&data_dir)),
            binary,
            data_dir,
            threads_dir: None,
        }
    }
    /// The host's private data dir, where the engine helper kept GOAT's Cursor browser sign-ins
    /// (`provider-auth/<instance>/cursor.json`), so they keep working on this driver
    /// (crate::stored_sign_in). Set once; a second call is ignored.
    pub fn with_data_dir(self, data_dir: PathBuf) -> Self {
        let _ = self.data_dir.set(data_dir);
        self
    }
    fn data_dir(&self) -> Option<&Path> {
        self.data_dir.get().map(PathBuf::as_path)
    }
    /// `target` with the factory's program filled in where its launch names none, so the CLI
    /// commands the factory runs itself (probe, sign-in) use the same program as sessions, and with
    /// its Cursor variables under the names they are looked up by.
    fn effective(&self, target: &ProviderTarget) -> ProviderTarget {
        let mut target = target.clone();
        canonical_variables(&mut target, cfg!(windows));
        if let Some(binary) = &self.binary {
            let launch = target.launch.get_or_insert_with(Default::default);
            if launch.binary.is_none() {
                launch.binary = Some(binary.clone());
            }
        }
        target
    }
    pub fn with_attachment_resolver(mut self, resolver: AttachmentResolver) -> Self {
        self.inner = self.inner.with_attachment_resolver(resolver);
        self
    }
    pub fn with_mcp_bridge(mut self, bridge: goat2_engine_acp::McpBridgeCommand) -> Self {
        self.inner = self.inner.with_mcp_bridge(bridge);
        self
    }
    pub fn with_timeouts(mut self, timeouts: AcpTimeouts) -> Self {
        self.inner = self.inner.with_timeouts(timeouts);
        self
    }
    /// Where the host keeps its thread folders (`threads/<id>`), for the shared driver's saved tool
    /// output ([AcpEngineFactory::with_threads_dir]).
    pub fn with_threads_dir(mut self, dir: PathBuf) -> Self {
        self.inner = self.inner.with_threads_dir(dir.clone());
        self.threads_dir = Some(dir);
        self
    }
    pub fn threads_dir(&self) -> Option<&Path> {
        self.threads_dir.as_deref()
    }
    /// Where a session keeps the whole output of a command whose answer to the agent was cut
    /// ([AcpEngineFactory::with_tool_output_sink]).
    pub fn with_tool_output_sink(
        mut self,
        sink: goat2_engine_api::output_cap::ToolOutputSink,
    ) -> Self {
        self.inner = self.inner.with_tool_output_sink(sink);
        self
    }
}
/// Windows reads environment names whatever their case. An instance's `cursor_backend_url` moves the
/// CLI to that backend there, so it must also keep the host's key away from it
/// (crate::stored_sign_in::Scope looks names up as written).
fn canonical_variables(target: &mut ProviderTarget, ignore_case: bool) {
    use crate::stored_sign_in::{API_KEY_ENV, AUTH_TOKEN_ENV, BACKEND_ENV, ENDPOINT_ENV};
    let Some(launch) = target.launch.as_mut().filter(|_| ignore_case) else {
        return;
    };
    for name in [API_KEY_ENV, AUTH_TOKEN_ENV, BACKEND_ENV, ENDPOINT_ENV] {
        // The child gets them in map order, so the last spelling is the one it sees.
        let mut value = None;
        launch.env.retain(|key, set| {
            let same = key.eq_ignore_ascii_case(name);
            if same {
                value = Some(std::mem::take(set));
            }
            !same
        });
        if let Some(value) = value {
            launch.env.insert(name.to_owned(), value);
        }
    }
}

#[async_trait]
impl EngineFactory for CursorFactory {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.inner.start(spec).await
    }
    fn send_gate_support(&self) -> bool {
        self.inner.send_gate_support()
    }
    async fn start_gated(
        &self,
        spec: SessionSpec,
        gate: Option<Arc<dyn SendGate>>,
    ) -> Result<EngineHandle, EngineError> {
        self.inner.start_gated(spec, gate).await
    }
    async fn fork(&self, spec: goat2_engine_api::NativeForkSpec) -> Result<EngineRef, EngineError> {
        self.inner.fork(spec).await
    }
    async fn remove_session(
        &self,
        removal: goat2_engine_api::SessionRemoval,
    ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
        self.inner.remove_session(removal).await
    }
    fn terminal_resume(
        &self,
        target: &ProviderTarget,
        session: &EngineRef,
        engine: &EngineConfig,
    ) -> Result<TerminalLaunch, EngineError> {
        let mut launch = self.inner.terminal_resume(target, session, engine)?;
        crate::selection::pin_terminal(&mut launch, target, Path::new(&engine.cwd))?;
        Ok(launch)
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.inner.capabilities()
    }
    fn supports_plan_mode(&self, probe: &ProviderProbeResult) -> bool {
        // As the engine helper did: a Plan turn selects the `plan` session mode `cursor-agent acp`
        // advertises (the shared driver's per-turn interaction mode, `shared_prompt.rs`
        // `apply_settings`), and the next default turn restores the mode it replaced.
        let _ = probe;
        true
    }
    fn screen_approval_identity(&self) -> bool {
        self.inner.screen_approval_identity()
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        self.probe_instance(&ProviderTarget {
            instance_id: "cursor".into(),
            launch: None,
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        })
        .await
    }
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        Ok(crate::probe::probe_with(&self.effective(target), self.data_dir()).await)
    }
    async fn probe_instance_with(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProviderProbeResult, EngineError> {
        let _ = options;
        self.probe_instance(target).await
    }
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        options: &ProbeOptions,
    ) -> Result<ProbeOutcome, EngineError> {
        let _ = options;
        let (probe, usage) = crate::probe::probe_and_usage(
            &self.effective(target),
            self.data_dir(),
            Duration::from_secs(6),
        )
        .await;
        Ok(ProbeOutcome { probe, usage })
    }
    /// The skills Cursor reads for `cwd`: the project's `.cursor/skills` and the instance's config
    /// folder (crate::probe::skills). Commands need a session, so none are reported here.
    async fn probe_workspace(
        &self,
        target: &ProviderTarget,
        cwd: &str,
    ) -> Result<WorkspaceProbeResult, EngineError> {
        let (target, cwd) = (target.clone(), PathBuf::from(cwd));
        let skills =
            tokio::task::spawn_blocking(move || crate::probe::skills::discover(&target, &cwd))
                .await
                .map_err(|error| {
                    EngineError::Unavailable(format!("workspace skill discovery: {error}"))
                })?;
        Ok(WorkspaceProbeResult {
            slash_commands: None,
            slash_commands_pending: false,
            skills: Some(skills),
            checked_at: goat2_engine_api::now_rfc3339(),
        })
    }
    fn model_route(&self, target: &ProviderTarget) -> Option<String> {
        self.inner.model_route(target)
    }
    async fn generate_text(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        self.inner.generate_text(target, request).await
    }
    fn text_completion_isolation(
        &self,
        target: &ProviderTarget,
    ) -> Option<goat2_engine_api::TextCompletionIsolation> {
        self.inner.text_completion_isolation(target)
    }
    async fn generate_text_isolated(
        &self,
        target: &ProviderTarget,
        request: TextGenerationRequest,
    ) -> Result<serde_json::Value, EngineError> {
        self.inner.generate_text_isolated(target, request).await
    }
    fn setup(&self) -> ProviderSetup {
        ProviderSetup {
            can_authenticate: true,
            can_install: false,
            documentation_url: Some(crate::INSTALL_DOCS_URL.to_owned()),
        }
    }
    fn set_sign_in_environment_store(
        &self,
        store: Arc<dyn goat2_engine_api::SignInEnvironmentStore>,
    ) {
        self.auth.set_environment_store(store);
    }
    async fn auth_methods(
        &self,
        target: &ProviderTarget,
    ) -> Result<Vec<ProviderAuthMethod>, EngineError> {
        Ok(self.auth.methods(target))
    }
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        method_id: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .start(&self.effective(target), method_id, updates)
            .await
    }
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        interaction_id: &str,
        response: goat2_contracts::ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .respond(&self.effective(target), flow_id, interaction_id, response)
            .await
    }
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .complete(&self.effective(target), flow_id, callback_url)
            .await
    }
    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.auth.cancel(&self.effective(target), flow_id).await
    }
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        self.auth
            .logout_with(&self.effective(target), self.data_dir())
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_and_capabilities_are_exposed() {
        let factory = CursorFactory::new(None);
        assert!(factory.setup().can_authenticate);
        assert!(!factory.setup().can_install);
        assert_eq!(
            factory.setup().documentation_url.as_deref(),
            Some(crate::INSTALL_DOCS_URL)
        );
        assert!(factory.send_gate_support());
        assert_eq!(factory.capabilities(), crate::capabilities::native());
    }

    fn target(home: Option<PathBuf>, env: &[(&str, &str)]) -> ProviderTarget {
        ProviderTarget {
            instance_id: "cursor-test".into(),
            launch: Some(goat2_engine_api::LaunchSpec {
                binary: None,
                args: vec![],
                env: env
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect(),
            }),
            home,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    fn write_skill(root: &Path, folder: &str, text: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), text).unwrap();
    }

    #[tokio::test]
    async fn workspace_probe_lists_project_and_config_dir_skills() {
        let dir = tempfile::tempdir().unwrap();
        let (cwd, home) = (dir.path().join("work"), dir.path().join("home"));
        write_skill(
            &cwd.join(".cursor/skills"),
            "review",
            "---\nname: review\ndescription: Review a change\n---\nbody\n",
        );
        // The project's copy of a name wins over the account's.
        write_skill(
            &home.join("cursor/skills"),
            "review",
            "---\nname: Review\n---\n",
        );
        write_skill(&home.join("cursor/skills"), "ship", "no header\n");
        let result = CursorFactory::new(None)
            .probe_workspace(&target(Some(home.clone()), &[]), &cwd.to_string_lossy())
            .await
            .unwrap();
        let skills = result.skills.unwrap();
        let rows: Vec<_> = skills
            .iter()
            .map(|s| {
                (
                    s.name.as_str(),
                    s.scope.as_deref(),
                    s.description.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("review", Some("project"), Some("Review a change")),
                ("ship", Some("user"), None),
            ]
        );
        assert!(
            skills
                .iter()
                .all(|s| s.enabled && s.path.ends_with("SKILL.md"))
        );
        assert!(result.slash_commands.is_none());

        // Without a private home the instance's own CURSOR_CONFIG_DIR counts, as in the CLI.
        let config = home.join("cursor");
        let result = CursorFactory::new(None)
            .probe_workspace(
                &target(None, &[("CURSOR_CONFIG_DIR", &config.to_string_lossy())]),
                &dir.path().join("empty").to_string_lossy(),
            )
            .await
            .unwrap();
        let names: Vec<_> = result.skills.unwrap().into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["Review", "ship"]);
    }

    /// A flavor that can remove a session.
    #[derive(Debug)]
    struct Removing;

    impl goat2_engine_acp::AcpFlavor for Removing {
        fn driver(&self) -> &str {
            "cursor"
        }
        fn engine_driver(&self) -> goat2_contracts::EngineDriver {
            goat2_contracts::EngineDriver::Cursor
        }
        fn launch(&self, _: &SessionSpec) -> Result<goat2_engine_acp::LaunchCommand, EngineError> {
            Err(EngineError::Unsupported("launch".into()))
        }
        fn remove_session(
            &self,
            removal: &goat2_engine_api::SessionRemoval,
        ) -> Result<goat2_engine_api::SessionRemoved, EngineError> {
            assert_eq!(removal.target.instance_id.as_str(), "cursor-test");
            Ok(goat2_engine_api::SessionRemoved::UsedElsewhere)
        }
    }

    #[tokio::test]
    async fn removing_a_session_asks_the_flavor() {
        let mut factory = CursorFactory::new(None);
        factory.inner = AcpEngineFactory::new(Arc::new(Removing));
        let removed = factory
            .remove_session(goat2_engine_api::SessionRemoval {
                session: EngineRef {
                    driver: goat2_contracts::EngineDriver::Cursor,
                    id: "s-1".into(),
                },
                target: target(None, &[]),
                history: Default::default(),
            })
            .await
            .unwrap();
        assert_eq!(removed, goat2_engine_api::SessionRemoved::UsedElsewhere);
    }

    #[test]
    fn windows_variables_scope_the_key_whatever_their_case() {
        use crate::stored_sign_in::Scope;
        let host = |name: &str| (name == "CURSOR_API_KEY").then(|| "host-key".to_owned());
        let written = target(
            None,
            &[
                ("CURSOR_BACKEND_URL", "https://first.example.test"),
                ("cursor_backend_url", "https://staging.example.test"),
                ("Path", "kept"),
            ],
        );
        let mut windows = written.clone();
        canonical_variables(&mut windows, true);
        let env = &windows.launch.as_ref().unwrap().env;
        assert_eq!(env.len(), 2);
        assert_eq!(env["CURSOR_BACKEND_URL"], "https://staging.example.test");
        assert_eq!(env["Path"], "kept");
        let scope = Scope::of(&windows, None, host);
        assert_eq!(scope.api_key, None, "the host's key stays off staging");
        assert!(scope.remove.contains(&"CURSOR_API_KEY"));

        // Elsewhere names of another case are other variables.
        let mut unix = written.clone();
        canonical_variables(&mut unix, false);
        assert_eq!(unix.launch.unwrap().env, written.launch.unwrap().env);
    }

    #[test]
    fn spill_wiring_reaches_the_shared_driver() {
        let sink: goat2_engine_api::output_cap::ToolOutputSink = Arc::new(|_, _, _| None);
        let factory = CursorFactory::new(None)
            .with_threads_dir(PathBuf::from("/data/threads"))
            .with_tool_output_sink(Arc::clone(&sink));
        assert_eq!(factory.threads_dir(), Some(Path::new("/data/threads")));
        assert_eq!(
            Arc::strong_count(&sink),
            2,
            "the shared driver holds the sink"
        );
    }
}
