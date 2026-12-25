//! The interactive CLI for a session GOAT's ACP engine owns
//! ([goat2_engine_api::EngineFactory::terminal_resume]). The flavor names the CLI's resume
//! arguments ([crate::flavor::AcpFlavor::terminal_resume]); the program and environment are the
//! session's own launch (the flavor's command, the instance's binary and variables, the flavor's
//! finishing step, without the host identity). The instance's launch arguments are ACP-mode
//! arguments (`agent stdio`, `acp`) and do not reach the interactive CLI.

use std::collections::BTreeMap;
use std::ffi::OsString;

use goat2_contracts::{EngineConfig, EngineRef};
use goat2_engine_api::{EngineError, McpEndpoint, ProviderTarget, SessionSpec, TerminalLaunch};

use crate::flavor::AcpFlavor;

pub(crate) fn launch(
    flavor: &dyn AcpFlavor,
    target: &ProviderTarget,
    session: &EngineRef,
    engine: &EngineConfig,
) -> Result<TerminalLaunch, EngineError> {
    let unsupported = || EngineError::Unsupported("terminal_resume".into());
    if session.driver != flavor.engine_driver() {
        return Err(unsupported());
    }
    let resume = flavor
        .terminal_resume(&session.id, &engine.runtime_mode)
        .ok_or_else(unsupported)?;
    // The launch merge reads the engine settings and the instance; no MCP endpoint, thread or
    // generation reaches the interactive CLI.
    let spec = SessionSpec {
        provider_catalog_epoch: 0,
        thread_id: "terminal".into(),
        engine: engine.clone(),
        resume: Some(session.clone()),
        mcp: McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        host_generation: 0,
        process_generation: 0,
        instructions: None,
        instance: Some(target.clone()),
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        prompt_suggestions: false,
        vault_fence: None,
        skills: Default::default(),
    };
    let launch = crate::engine::launch_for(flavor, &spec)?;
    let removed = |key: &OsString| {
        launch.env_remove.contains(key)
            || launch
                .env_remove_prefixes
                .iter()
                .any(|prefix| key.as_encoded_bytes().starts_with(prefix.as_bytes()))
    };
    let env: BTreeMap<OsString, OsString> = std::env::vars_os()
        .chain(launch.env_set.iter().cloned())
        .filter(|(key, _)| !removed(key))
        .collect();
    Ok(TerminalLaunch {
        program: launch.program,
        args: resume.args.into_iter().map(Into::into).collect(),
        env,
        display_args: resume.display_args,
    })
}
