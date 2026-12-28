use super::*;
use goat2_contracts::{GlobalSkillEntry, SkillSource};
use std::path::Path;

fn make_entry(
    name: &str,
    path: &str,
    source: SkillSource,
    description: Option<&str>,
    enabled: bool,
    user_invocation_only: Option<bool>,
) -> GlobalSkillEntry {
    GlobalSkillEntry {
        name: name.to_owned(),
        path: path.to_owned(),
        scope: source.as_str().to_owned(),
        enabled,
        display_name: None,
        description: description.map(str::to_owned),
        user_invocation_only,
        user_invocable: None,
        source: Some(source),
        slug: Some(name.to_owned()),
        realpath: None,
        content_hash: None,
        aliases: None,
        plugin_name: None,
        also_in: None,
        ..Default::default()
    }
}

#[test]
fn builtin_overflow_never_truncates_or_evicts_custom_workspace_skills() {
    let mut entries = Vec::new();
    // Flood builtin pool well past 20,000 chars.
    for i in 0..300 {
        entries.push(make_entry(
            &format!("builtin-skill-{i:03}"),
            &format!("goat:builtin/builtin-skill-{i:03}"),
            SkillSource::Builtin,
            Some("Platform capability guidance that keeps growing across releases."),
            true,
            None,
        ));
    }
    // Add custom workspace & user skills.
    for i in 0..5 {
        entries.push(make_entry(
            &format!("custom-ws-{i}"),
            &format!("/home/dev/repo/.agents/skills/custom-ws-{i}"),
            SkillSource::Workspace,
            Some("Project-specific workflow trigger.\n\nLong multi-line body that must stay deferred until activation."),
            true,
            None,
        ));
    }

    let index = format_first_turn_skill_index(&entries, Some(Path::new("/home/dev")));
    assert!(index.builtin_chars <= BUILTIN_SKILL_INDEX_BUDGET_CHARS);
    assert!(
        index.builtin_omitted > 0,
        "expected builtin pool to hit its 20k cap"
    );
    assert_eq!(
        index.custom_included, 5,
        "custom skills must be untouched by builtin overflow"
    );
    assert_eq!(index.custom_omitted, 0);
    assert!(index.custom_chars <= CUSTOM_SKILL_INDEX_BUDGET_CHARS);
    for i in 0..5 {
        assert!(index.rendered.contains(&format!("custom-ws-{i}")));
    }
    // Long multi-line body omitted on first turn; 1-line trigger retained.
    assert!(
        index
            .rendered
            .contains("Project-specific workflow trigger.")
    );
    assert!(
        !index
            .rendered
            .contains("Long multi-line body that must stay deferred")
    );
    // Home path compressed.
    assert!(index.rendered.contains("~/repo/.agents/skills/custom-ws-0"));
}

#[test]
fn first_turn_index_skips_disabled_and_disable_model_invocation_skills() {
    let entries = vec![
        make_entry(
            "active-ws",
            "/ws/.agents/skills/active-ws",
            SkillSource::Workspace,
            Some("Run build checks."),
            true,
            None,
        ),
        make_entry(
            "disabled-ws",
            "/ws/.agents/skills/disabled-ws",
            SkillSource::Workspace,
            Some("Disabled."),
            false,
            None,
        ),
        make_entry(
            "manual-only",
            "/ws/.agents/skills/manual-only",
            SkillSource::Workspace,
            Some("User only."),
            true,
            Some(true),
        ),
    ];
    let index = format_first_turn_skill_index(&entries, None);
    assert_eq!(index.custom_included, 1);
    assert!(index.rendered.contains("active-ws"));
    assert!(!index.rendered.contains("disabled-ws"));
    assert!(!index.rendered.contains("manual-only"));
}

#[test]
fn custom_pool_enforces_independent_20000_char_cap() {
    let mut entries = Vec::new();
    for i in 0..400 {
        entries.push(make_entry(
            &format!("user-skill-{i:03}"),
            &format!("/ws/.agents/skills/user-skill-{i:03}"),
            SkillSource::Workspace,
            Some("Custom trigger line for user workflow automation."),
            true,
            None,
        ));
    }
    let index = format_first_turn_skill_index(&entries, None);
    assert!(index.custom_chars <= CUSTOM_SKILL_INDEX_BUDGET_CHARS);
    assert!(index.custom_included > 0);
    assert!(index.custom_omitted > 0);
}

#[test]
fn index_pools_count_utf16_units_including_header_and_omission_line() {
    // Supplementary-plane characters are two UTF-16 units each.
    let entries: Vec<GlobalSkillEntry> = (0..40)
        .map(|i| {
            make_entry(
                &format!("skill-{i:02}"),
                &format!("/ws/.agents/skills/skill-{i:02}"),
                SkillSource::Workspace,
                Some(&"\u{1F600}".repeat(30)),
                true,
                None,
            )
        })
        .collect();
    let budgets = SkillIndexBudgets {
        builtin_max_chars: 20_000,
        custom_max_chars: 600,
        trigger_max_chars: 40,
    };
    let index = format_first_turn_skill_index_with_budgets(&entries, None, budgets);
    let section_units = index.rendered.encode_utf16().count();
    assert!(index.custom_omitted > 0);
    assert!(index.rendered.contains("additional custom skills omitted"));
    assert!(
        section_units <= 600,
        "custom section is {section_units} UTF-16 units, over its 600 cap"
    );
    assert_eq!(index.custom_chars, section_units);
}

#[test]
fn a_pool_with_no_room_for_any_line_still_says_what_it_left_out() {
    let entries = vec![make_entry(
        "only-skill",
        "/ws/.agents/skills/only-skill",
        SkillSource::Workspace,
        Some(&"long trigger ".repeat(20)),
        true,
        None,
    )];
    let budgets = SkillIndexBudgets {
        builtin_max_chars: 20_000,
        custom_max_chars: 90,
        trigger_max_chars: 120,
    };
    let index = format_first_turn_skill_index_with_budgets(&entries, None, budgets);
    assert_eq!(index.custom_included, 0);
    assert_eq!(index.custom_omitted, 1);
    assert!(
        index
            .rendered
            .contains("1 additional custom skills omitted"),
        "{}",
        index.rendered
    );
    assert!(index.rendered.encode_utf16().count() <= 90);
}

#[test]
fn workspace_summaries_survive_global_pressure_and_skip_oversized_entries() {
    let entries = [
        make_entry(
            "global",
            "skills/global",
            SkillSource::Goat,
            Some(&"g".repeat(100)),
            true,
            None,
        ),
        make_entry(
            "huge",
            &"x".repeat(400),
            SkillSource::Workspace,
            None,
            true,
            None,
        ),
        make_entry(
            "project",
            "skills/project",
            SkillSource::Workspace,
            Some(&"p".repeat(65)),
            true,
            None,
        ),
        make_entry("small", "skills/s", SkillSource::Goat, None, true, None),
    ];
    let index = format_first_turn_skill_index_with_budgets(
        &entries,
        None,
        SkillIndexBudgets {
            custom_max_chars: 220,
            ..Default::default()
        },
    );
    assert!(index.rendered.contains("- project ") && index.rendered.contains("- small "));
    assert_eq!((index.custom_included, index.custom_omitted), (2, 2));
    assert!(index.custom_chars <= 220);
}
