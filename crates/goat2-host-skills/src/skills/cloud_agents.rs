//! Built-in cloud-agents skill: how an agent starts, follows and ends work on a provider's machines without surprising costs.
//!
//! Contains no currency sigil, so skill parsers never read its text as a skill mention.

/// Kebab-case slug of the skill.
pub const CLOUD_AGENTS_SKILL_SLUG: &str = "cloud-agents";

/// Loaded on a turn whose message names the skill.
pub const CLOUD_AGENTS_SKILL_MD: &str = r#"---
name: cloud-agents
description: Start, follow and end Devin Cloud and Grok Cloud sessions through GOAT without waking machines or adding cost by accident.
---

# Cloud agents (GOAT built-in skill)

A cloud agent works on its provider's machine under one of the person's accounts and costs that account money.

## Before anything else

- Look for GOAT's cloud agent tools with goat_describe. When there are none, say so and stop there. Do not start the
  devin or grok program, and do not call a provider's API or read its keys to get around that.
- Start, message, wake or raise a limit only when the person asked for that step. A question about a session is a read.
- One request is one session. When the outcome of a start is unknown, look at the session list and the provider's page. Never start it
  a second time to be sure.

## Start

1. Check the account and the repositories first (preflight). An account that cannot reach a repository says where a
   person can fix it. Suggest another account from the answer, and do not switch on your own.
2. Say which account, model, system and limit you use. Leave out what the person did not choose. The provider's
   default applies then.
3. The agent works from the branch on GitHub. Local commits and changes that are not pushed do not reach it.

| | Devin Cloud | Grok Cloud |
|---|---|---|
| System | linux, macos (Xcode 26 and 27) or windows | linux. windows and macos (beta) need a saved environment for exactly the same repositories |
| Machine | sizes and GPU only as Devin offers them to the account | the name of a saved environment. Nested virtualization is a setting of the environment |
| Cost limit | whole dollars, rounded down. Not for accounts that count ACUs | none |
| Branch | asked for in the message | set for the start, not together with an environment |
| Account | signed in to Devin | signed in to Grok Build, or an API key from Grok's dashboard as the variable CURSOR_API_KEY |

A size, system or effort the provider does not offer is refused before anything starts. The refusal names what is offered.

## Follow

- Reading a session never wakes its machine. Read when you need the answer, not in a loop.
- pr_ready has a pull request. waiting_input needs the person. budget_paused reached its limit. unknown may be running:
  look at its page.

## Act

- A message to a sleeping session is refused unless it says that it may wake the machine. Ask the person first, because
  the machine then costs money again.
- Devin has no wake step of its own. Waking sends it a short message.
- Raising a limit lets a session spend more. Name the new limit and wait for a clear yes.
- Devin can sleep and be stopped. Grok can only be stopped: its machine rests by itself after a run.
- A Grok account without CURSOR_API_KEY can only start and be read, on Linux, with one repository. Its messages and stops
  are done on the session's page. An account that can do less than its provider lists its own capabilities.
- Neither provider can be kept awake from here, and neither reports the load of its machine.
- An account that this computer's provider policy forbids takes no step that adds cost. Reading, sleep and stop still work.
- When work is done or was started by mistake, stop the session and check that it no longer runs. When the
  answer is not certain, tell the person and give the link to its page.
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::builtin::{
        canonical_built_in_skill_name, named_built_in_skill_body_by_name,
    };
    use crate::skills::{GlobalSkills, SkillListOptions, TurnSkillContext};

    #[test]
    fn the_guide_is_compact_and_names_no_skill() {
        assert!(CLOUD_AGENTS_SKILL_MD.starts_with("---\nname: cloud-agents\n"));
        assert!(!CLOUD_AGENTS_SKILL_MD.contains('$'));
        assert!(
            CLOUD_AGENTS_SKILL_MD.len() < 4_000,
            "{}",
            CLOUD_AGENTS_SKILL_MD.len()
        );
    }

    #[test]
    fn the_skill_is_listed_loaded_when_named_and_can_be_turned_off() {
        let slug = CLOUD_AGENTS_SKILL_SLUG;
        assert_eq!(canonical_built_in_skill_name(" cloud-agents "), Some(slug));
        let body = named_built_in_skill_body_by_name(slug, |_| true);
        assert_eq!(body.as_deref(), Some(CLOUD_AGENTS_SKILL_MD));

        let dir = tempfile::tempdir().unwrap();
        let skills = GlobalSkills::for_data_dir(dir.path());
        let listed = skills.list_unified(&SkillListOptions {
            include_built_in: true,
            ..Default::default()
        });
        let entry = listed
            .skills
            .iter()
            .find(|skill| skill.slug.as_deref() == Some(slug));
        assert!(entry.is_some_and(|entry| entry.enabled));

        let load = |context: &TurnSkillContext<'_>| {
            skills.read_for_turn_with_roots(&[slug.into()], context, |_| true)
        };
        assert!(load(&TurnSkillContext::default()).contains("<goat_skill name=\"cloud-agents\">"));
        let disabled = [slug.to_owned()];
        let off = TurnSkillContext {
            disabled_built_in_skills: &disabled,
            ..Default::default()
        };
        assert!(!load(&off).contains("<goat_skill name=\"cloud-agents\">"));
    }
}
