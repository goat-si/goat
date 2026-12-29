use super::refresh::retain_missing_inventory;
use super::*;
use goat2_contracts::{ServerProviderSkill, ServerProviderSlashCommand};

fn command(name: &str) -> ServerProviderSlashCommand {
    ServerProviderSlashCommand {
        name: name.into(),
        description: None,
        input: None,
    }
}
fn skill(name: &str) -> ServerProviderSkill {
    ServerProviderSkill {
        name: name.into(),
        description: None,
        path: format!("/{name}"),
        scope: None,
        enabled: true,
        display_name: None,
        short_description: None,
        user_invocation_only: None,
        user_invocable: None,
        ..Default::default()
    }
}

#[test]
fn machine_probe_missing_inventory_preserves_previous_but_empty_clears() {
    let mut previous = status_only(ServerProviderState::Ready, "");
    previous.slash_commands = Some(vec![command("compact")]);
    previous.skills = Some(vec![skill("review")]);
    let mut failed = status_only(ServerProviderState::Warning, "discovery failed");
    retain_missing_inventory(&mut failed, &previous);
    assert_eq!(failed.slash_commands, previous.slash_commands);
    assert_eq!(failed.skills, previous.skills);
    let mut empty = status_only(ServerProviderState::Ready, "");
    empty.slash_commands = Some(vec![]);
    empty.skills = Some(vec![]);
    retain_missing_inventory(&mut empty, &previous);
    assert_eq!(empty.slash_commands, Some(vec![]));
    assert_eq!(empty.skills, Some(vec![]));
}
