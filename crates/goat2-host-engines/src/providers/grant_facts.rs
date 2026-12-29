//! What a thread's MCP grant says of the provider account that runs it.

use super::{Providers, settings};

impl Providers {
    /// Whether the person lets the agent of this Aside account act as its running thread. Read at each use, so turning
    /// it off counts at once.
    pub fn shares_active_thread(&self, instance_id: &str) -> bool {
        self.instance(instance_id).is_some_and(|account| {
            settings::shares_active_thread_mcp(&account.driver, &account.config)
        })
    }

    /// The Code Mode setting of each enabled account that lets its agent act as its running thread.
    pub fn code_modes_of_sharing_accounts(&self) -> Vec<goat2_contracts::ProviderCodeMode> {
        let state = self.state.lock().expect("providers");
        let sharing = state.instances.iter().filter(|account| {
            account.enabled && settings::shares_active_thread_mcp(&account.driver, &account.config)
        });
        sharing
            .map(|account| settings::code_mode_of(&account.config))
            .collect()
    }

    /// What the grant of a thread's agent says of its account: the instance id, the driver and the Code Mode setting.
    /// An account that is not saved still names the built-in driver it is called after.
    pub fn grant_facts(
        &self,
        engine: Option<&goat2_contracts::EngineConfig>,
    ) -> (
        Option<String>,
        Option<String>,
        goat2_contracts::ProviderCodeMode,
    ) {
        const BUILT_IN: &[&str] = &[
            "codex",
            "claudeAgent",
            "opencode",
            "opencode2",
            "pi",
            "omo",
            "mhc",
            "muse",
            "antigravity",
            "acpRegistry",
            "grok",
            "fx",
            "aside",
        ];
        let Some(engine) = engine else {
            return (None, None, goat2_contracts::ProviderCodeMode::Auto);
        };
        let id = engine.provider_instance_id.to_string();
        let (driver, code_mode) = match self.instance(&id) {
            Some(account) => {
                let code_mode = settings::code_mode_of(&account.config);
                (Some(account.driver), code_mode)
            }
            None => (
                BUILT_IN.contains(&id.as_str()).then(|| id.clone()),
                goat2_contracts::ProviderCodeMode::Auto,
            ),
        };
        (Some(id), driver, code_mode)
    }
}
