//! Providers GOAT no longer runs. Their accounts stay in the file without being listed, and their chats stay readable.

use goat2_engine_acp::registry::index::RETIRED_AGENTS;

use super::{ACP_REGISTRY, Providers};

/// The name of the retired provider that a driver, or an ACP registry agent, belonged to.
pub(super) fn retired(driver: &str, agent: Option<&str>) -> Option<&'static str> {
    let id = if driver == ACP_REGISTRY {
        agent?.trim()
    } else {
        driver
    };
    let mut agents = RETIRED_AGENTS.iter();
    agents.find(|(was, _)| *was == id).map(|(_, name)| *name)
}

impl Providers {
    /// The name of the retired provider that instance_id belonged to. An id no saved account has is read as the
    /// driver it is named after, as a default account is.
    pub fn retired_name(&self, instance_id: &str) -> Option<&'static str> {
        match self.instance(instance_id) {
            Some(saved) if self.factory_of(&saved).is_some() => None,
            Some(saved) => retired(&saved.driver, saved.acp_agent_id.as_deref()),
            None => retired(instance_id, None),
        }
    }

    /// Why no chat runs on instance_id any more, when its provider was retired.
    pub fn retired_refusal(&self, instance_id: &str) -> Option<String> {
        let name = self.retired_name(instance_id)?;
        Some(format!(
            "GOAT no longer supports {name}. Its chats stay readable. Start a new chat with another provider."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{ACP_REGISTRY, retired};

    #[test]
    fn every_saved_id_of_a_retired_provider_is_named() {
        for driver in ["cursor", "cursorCloud"] {
            assert_eq!(retired(driver, None), Some("Cursor"));
        }
        for driver in ["gemini", "gemini-cli", "geminiCli"] {
            assert_eq!(retired(driver, None), Some("Gemini CLI"));
        }
        for agent in ["gemini", "gemini-cli", "geminiCli"] {
            assert_eq!(retired(ACP_REGISTRY, Some(agent)), Some("Gemini CLI"));
        }
        for (driver, agent) in [
            ("antigravity", None),
            (ACP_REGISTRY, Some("kimi")),
            (ACP_REGISTRY, None),
        ] {
            assert_eq!(retired(driver, agent), None);
        }
    }
}
