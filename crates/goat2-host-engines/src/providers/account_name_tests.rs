use goat2_contracts::ServerProviderAuth;

use super::super::model_elsewhere_tests::entry;
use super::*;

fn signed_in(
    id: &str,
    driver: &str,
    edit: impl FnOnce(&mut ServerProviderAuth),
) -> ServerProviderEntry {
    let mut row = entry(id, driver, None, &[]);
    row.probe.auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated);
    edit(&mut row.probe.auth);
    row
}

fn mail(id: &str, driver: &str, email: &str) -> ServerProviderEntry {
    signed_in(id, driver, |auth| auth.email = Some(email.into()))
}

fn names(mut rows: Vec<ServerProviderEntry>) -> Vec<Option<String>> {
    fill(&mut rows, |_| None);
    rows.into_iter().map(|row| row.account_name).collect()
}

fn some(name: &str) -> Option<String> {
    Some(name.to_owned())
}

#[test]
fn accounts_of_one_provider_are_named_after_their_masked_address() {
    let rows = vec![
        mail("codex", "codex", "Jun@Example.com"),
        mail("codex-2", "codex", " work@company.dev "),
        mail("grok", "grok", "solo@example.com"),
    ];
    // Grok has one account: it keeps the plain provider name.
    assert_eq!(
        names(rows),
        [some("j•••@example.com"), some("w•••@company.dev"), None]
    );
}

#[test]
fn without_an_address_the_organization_or_plan_names_it() {
    let rows = vec![
        signed_in("claudeAgent", "claudeAgent", |auth| {
            auth.label = Some("  Acme Research ".into());
            auth.plan_tier = Some("team".into());
        }),
        signed_in("claudeAgent-2", "claudeAgent", |auth| {
            auth.plan_tier = Some("Max".into())
        }),
        signed_in("claudeAgent-3", "claudeAgent", |auth| {
            auth.label = Some("Org of eve@corp.io".into())
        }),
        signed_in("claudeAgent-4", "claudeAgent", |auth| {
            auth.label = Some("two\nlines".into())
        }),
    ];
    assert_eq!(
        names(rows),
        [
            some("Acme Research"),
            some("Max"),
            some("Org of e•••@corp.io"),
            None
        ]
    );
}

#[test]
fn a_label_with_an_address_that_cannot_be_masked_a_link_or_a_key_names_nobody() {
    let label = |id: &str, text: &str| {
        signed_in(id, "claudeAgent", |auth| {
            auth.label = Some(text.into());
            auth.plan_tier = Some(format!("Plan of {id}"));
        })
    };
    let rows = vec![
        label("claudeAgent", "alice@localhost"),
        label("claudeAgent-2", "https://proxy.internal/team"),
        label("claudeAgent-3", "eve@corp.io and bob@lan"),
        label("claudeAgent-5", "private.internal:8443"),
        label("claudeAgent-6", "private.internal"),
        label("claudeAgent-7", "Q29uZmlkZW50aWFsVmFsdWU0Mg"),
        label(
            "claudeAgent-4",
            &["sk-ant", "api03", &"a1B2".repeat(12)].join("-"),
        ),
    ];
    assert_eq!(
        names(rows),
        [
            some("Plan of claudeAgent"),
            some("Plan of claudeAgent-2"),
            some("Plan of claudeAgent-3"),
            some("Plan of claudeAgent-5"),
            some("Plan of claudeAgent-6"),
            some("Plan of claudeAgent-7"),
            some("Plan of claudeAgent-4"),
        ]
    );
}

#[test]
fn an_address_whose_domain_is_no_domain_names_nobody() {
    let rows = vec![
        mail("codex", "codex", "alice@https://private.internal:8443"),
        mail("codex-2", "codex", "bob@localhost"),
        mail("codex-3", "codex", "cy@10.0.0.1"),
        mail("codex-4", "codex", "dee@mail.example.co.uk"),
    ];
    assert_eq!(
        names(rows),
        [None, None, None, some("d•••@mail.example.co.uk")]
    );
}

#[test]
fn a_row_still_being_checked_is_named_by_the_sign_in_that_just_succeeded() {
    let mut accepted = ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated);
    accepted.email = Some("dee@example.com".into());
    let mut signed_out = entry("codex-3", "codex", None, &[]);
    signed_out.probe.auth =
        ServerProviderAuth::with_status(ServerProviderAuthStatus::Unauthenticated);
    let mut checking = entry("codex-2", "codex", None, &[]);
    checking.probe.auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Unknown);
    let mut rows = vec![
        mail("codex", "codex", "jun@example.com"),
        checking,
        signed_out,
    ];
    fill(&mut rows, |id| (id != "codex").then_some(&accepted));
    assert_eq!(rows[1].account_name, some("d•••@example.com"));
    assert_eq!(rows[2].account_name, None, "the check of the row decides");
}

#[test]
fn a_signed_out_account_and_a_registry_agent_have_none() {
    let mut out = mail("codex-2", "codex", "old@example.com");
    out.probe.auth.status = ServerProviderAuthStatus::Unauthenticated;
    let rows = vec![
        mail("codex", "codex", "a@example.com"),
        out,
        mail("acpRegistry_goose", ACP_REGISTRY, "b@example.com"),
        mail("acpRegistry_kilo", ACP_REGISTRY, "c@example.com"),
    ];
    assert_eq!(names(rows), [some("a•••@example.com"), None, None, None]);
}

#[test]
fn names_that_would_read_the_same_carry_the_id() {
    let mut typed = mail("codex-4", "codex", "x@example.com");
    typed.display_name = Some("PLUS".into());
    let rows = vec![
        mail("codex", "codex", "jun@example.com"),
        mail("codex-2", "codex", "jane@example.com"),
        signed_in("codex-3", "codex", |auth| {
            auth.plan_tier = Some("Plus".into())
        }),
        typed,
    ];
    assert_eq!(
        names(rows),
        [
            some("j•••@example.com (codex)"),
            some("j•••@example.com (codex-2)"),
            some("Plus (codex-3)"),
            // The typed name stays in display_name; what the sign-in says is still there for when it is cleared.
            some("x•••@example.com"),
        ]
    );
}

#[test]
fn an_earlier_name_does_not_survive_a_sign_out() {
    let mut rows = vec![
        mail("codex", "codex", "a@example.com"),
        mail("codex-2", "codex", "b@example.com"),
    ];
    fill(&mut rows, |_| None);
    rows[1].probe.auth = ServerProviderAuth::with_status(ServerProviderAuthStatus::Unauthenticated);
    fill(&mut rows, |_| None);
    assert_eq!(rows[1].account_name, None);
}
