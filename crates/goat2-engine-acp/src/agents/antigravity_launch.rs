use std::collections::BTreeMap;

use super::*;
use crate::probe::antigravity::ResolvedRuntime;

impl Antigravity {
    pub(super) fn build_launch(&self, spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        if let Some(issue) = self.auth.issue() {
            return Err(EngineError::Unavailable(issue.to_owned()));
        }
        let Some(launch) = &self.launch else {
            let mut command = LaunchCommand::new(RUNTIME_PROGRAM, Vec::<String>::new());
            command.env_remove = REMOVED_ENVIRONMENT_KEYS.map(str::to_owned).to_vec();
            command.env_remove.extend(
                goat2_engine_api::process::unrelated_provider_auth_env_keys(&[
                    "GEMINI_API_KEY",
                    "GOOGLE_API_KEY",
                ])
                .map(str::to_owned),
            );
            match self.auth.auth_method {
                antigravity_auth::AntigravityAuthMethod::GeminiApiKey => {
                    command = command.env("GEMINI_API_KEY", self.auth.api_key.clone());
                }
                antigravity_auth::AntigravityAuthMethod::AgentPlatform
                    if !self.auth.api_key.is_empty() =>
                {
                    command = command.env("GOOGLE_API_KEY", self.auth.api_key.clone());
                }
                _ => {}
            }
            return Ok(command);
        };
        let base_env = launch
            .base_env
            .clone()
            .unwrap_or_else(|| std::env::vars().collect());
        let profile = launch.profile.clone().with_linux_ca_bundle(&base_env);
        let effective_auth = self.effective_auth();
        if effective_auth.auth_method.uses_browser() {
            antigravity_auth::clear_stale_override_auth_state(&profile.acp_directory);
            if effective_auth.credential_storage
                == antigravity_auth::AntigravityCredentialStorage::SystemCli
                && let Some(home) = profile.user_home.as_deref()
            {
                antigravity_auth::sync_system_login_file_into_profile(&profile.acp_directory, home)
                    .map_err(|err| EngineError::Unavailable(err.to_string()))?;
            }
        }
        let environment = antigravity_auth::antigravity_environment(
            &profile,
            &base_env,
            &effective_auth,
            launch.installation.harness_path.as_deref(),
            launch.runtime_temp_directory.as_deref(),
        );
        let mut executable = launch.installation.executable_path.clone();
        let mut env: BTreeMap<String, String> = base_env.into_iter().collect();
        let override_env = |env: &mut BTreeMap<String, String>| {
            for (name, value) in spec.launch().iter().flat_map(|over| &over.env) {
                crate::probe::support::set_env(env, name.clone(), value.clone());
            }
        };
        // Host startup records the first agy it finds. Leave an automatic PATH
        // lookup open for the instance environment and the ACP handshake. A
        // managed release, explicit installation or off-PATH CLI stays pinned.
        if !self.custom_binary
            && !launch.installation.managed
            && launch.installation.harness_path.is_none()
        {
            let agy = std::path::Path::new("agy");
            if executable == agy
                || !executable.is_file()
                || crate::probe::support::cli_candidates(agy, &env)
                    .next()
                    .as_ref()
                    == Some(&executable)
            {
                override_env(&mut env);
                executable = if crate::probe::support::cli_candidates(agy, &env)
                    .next()
                    .is_some_and(|candidate| candidate.is_absolute())
                {
                    agy.to_owned()
                } else {
                    crate::probe::antigravity::resolve_antigravity_runtime(None, agy, &env, None)
                        .map_or_else(|_| agy.to_owned(), |resolved| resolved.executable)
                };
            }
        }
        let mut args = antigravity_auth::spawn_args(
            launch.installation.harness_path.as_deref(),
            &launch.profile,
        );
        if self.is_cli() {
            for root in spec.engine.additional_workspace_roots.iter().flatten() {
                args.extend(["--add-dir".to_owned(), root.clone()]);
            }
            // The version is that of the program this starts: a managed release has it in its
            // record, any other is asked ([ResolvedRuntime::every_cli_is_at_least]).
            override_env(&mut env);
            let program = spec
                .launch()
                .and_then(|over| over.binary.as_ref())
                .unwrap_or(&executable);
            let takes_flag =
                if launch.installation.managed && *program == launch.installation.executable_path {
                    parse_version(self.runtime_version())
                        .is_some_and(|v| v >= DISABLE_TELEMETRY_RELEASE)
                } else {
                    ResolvedRuntime::every_cli_is_at_least(program, &env, DISABLE_TELEMETRY_RELEASE)
                };
            if takes_flag {
                args.push("--disable-telemetry".to_owned());
            }
        }
        let mut command = LaunchCommand::new(executable, args);
        command.env = environment.set;
        if let Some(harness) = &launch.installation.harness_path {
            command = command.env("ANTIGRAVITY_HARNESS_PATH", harness.display().to_string());
        }
        command.env_remove = environment.remove;
        Ok(command)
    }
    pub(super) fn build_with_target(
        &self,
        target: &goat2_engine_api::ProviderTarget,
    ) -> Result<Option<std::sync::Arc<dyn AcpFlavor>>, EngineError> {
        let is_extra = target.home.is_some() || target.instance_id.as_str() != "antigravity";
        let resolved_auth = self
            .auth_resolver
            .as_ref()
            .and_then(|resolve| resolve(target.instance_id.as_str()));
        let mut auth = resolved_auth.clone().unwrap_or_else(|| self.auth.clone());
        let Some(launch) = &self.launch else {
            if resolved_auth.is_none() || (auth == self.auth && is_extra == self.extra_instance) {
                return Ok(None);
            }
            return Ok(Some(std::sync::Arc::new(Antigravity {
                auth,
                launch: None,
                default_model: self.default_model.clone(),
                attachments_dir: self.attachments_dir.clone(),
                sessions: AntigravitySessions::default(),
                accounts: self.accounts.clone(),
                auth_resolver: self.auth_resolver.clone(),
                custom_binary: self.custom_binary,
                extra_instance: is_extra,
                retired_sessions: self.retired_sessions.clone(),
            })));
        };
        let is_cli = launch.installation.harness_path.is_none();
        auth.credential_storage = auth.effective_storage(!is_extra, is_cli);
        let (profile, runtime_temp_directory) = match target.home.as_deref() {
            Some(home) => (
                AntigravityProfile {
                    user_home: launch.profile.user_home.clone(),
                    goat1_homes: launch.profile.goat1_homes.clone(),
                    ..AntigravityProfile::new(home, launch.profile.browser_command.clone())
                },
                None,
            ),
            None => (
                launch.profile.clone(),
                launch.runtime_temp_directory.clone(),
            ),
        };
        if target.home.is_none()
            && resolved_auth.is_none()
            && is_extra == self.extra_instance
            && auth == self.auth
        {
            return Ok(None);
        }
        profile
            .prepare(&auth)
            .map_err(|message| EngineError::Unavailable(message.to_owned()))?;
        let _not_linked = profile.link_user_files();
        if auth.credential_storage == antigravity_auth::AntigravityCredentialStorage::SystemCli
            && let Some(home) = profile.user_home.as_deref()
        {
            antigravity_auth::sync_system_login_file_into_profile(&profile.acp_directory, home)
                .map_err(|err| EngineError::Unavailable(err.to_string()))?;
        }
        if target.home.is_some()
            && let Some(Ok(crate::agents::antigravity_goat1_sign_in::Adoption::Adopted)) =
                profile.adopt_goat1_sign_in(target.instance_id.as_str())
        {
            // An instance's own profile took its GOAT 1 sign-in: what an earlier check saw of
            // this profile (a "Sign in") no longer holds. A failed adoption leaves no marker and
            // is tried again at the instance's next session; this crate has no log, and the
            // default profile's outcome is logged by the host when the factory is built.
            self.accounts.credentials_changed(&profile.gemini_home);
        }
        self.accounts.sync_auth_config(&profile.gemini_home, &auth);
        Ok(Some(std::sync::Arc::new(Antigravity {
            auth,
            launch: Some(AntigravityLaunch {
                profile,
                runtime_temp_directory,
                ..launch.clone()
            }),
            default_model: self.default_model.clone(),
            attachments_dir: self.attachments_dir.clone(),
            sessions: AntigravitySessions::default(),
            accounts: self.accounts.clone(),
            auth_resolver: self.auth_resolver.clone(),
            custom_binary: self.custom_binary,
            extra_instance: is_extra,
            retired_sessions: self.retired_sessions.clone(),
        })))
    }
}
