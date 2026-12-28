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
fn claude_and_codex_rows_let_their_own_skill_win_a_name_and_others_let_the_host_win() {
    let mut host = skill("review");
    host.path = "/host/review".into();
    let mut own = skill("review");
    own.path = "/claude/review".into();
    let claude = row_skills(
        "claudeAgent",
        vec![host.clone(), skill("host-only")],
        Some(vec![own.clone()]),
    )
    .unwrap();
    assert_eq!(claude, vec![own.clone(), skill("host-only")]);
    let codex = row_skills("codex", vec![host.clone()], Some(vec![own.clone()])).unwrap();
    assert_eq!(codex, vec![own.clone()]);
    let aside = row_skills(
        "aside",
        vec![host.clone(), skill("host-only")],
        Some(vec![own.clone()]),
    )
    .unwrap();
    assert_eq!(aside, vec![own.clone(), skill("host-only")]);
    let grok = row_skills("grok", vec![host.clone()], Some(vec![own.clone()])).unwrap();
    assert_eq!(grok, vec![host.clone()]);
    // No list of its own (a failed or unsupported discovery): the host's skills only.
    assert_eq!(
        row_skills("claudeAgent", vec![host.clone()], None),
        Some(vec![host])
    );
    assert_eq!(row_skills("claudeAgent", vec![], None), None);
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
