//! Codex skills/list mapped into the contract's skill entries (src/skills.rs), as GOAT v1
//! codexSkillsList.ts parseCodexSkillsListResponse @ 916b5ccc1b2, within the contract's bounds.

use goat2_engine_codex::skills::{redacted, skills_from_list, slash_commands};
use serde_json::json;

fn skill(name: &str, path: &str) -> serde_json::Value {
    json!({"name": name, "path": path, "enabled": true, "description": "d", "scope": "user"})
}

#[test]
fn the_entry_for_the_cwd_wins_over_the_others() {
    let answer = json!({"data": [
        {"cwd": "/a", "errors": [], "skills": [skill("from-a", "/a/SKILL.md")]},
        {"cwd": "/b", "errors": [], "skills": [skill("from-b", "/b/SKILL.md")]}]});
    let names = |cwd: &str| -> Vec<String> {
        skills_from_list(&answer, cwd)
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect()
    };
    assert_eq!(names("/b"), ["from-b"]);
    assert_eq!(names("/elsewhere"), ["from-a", "from-b"]);
    assert!(skills_from_list(&json!({"nope": 1}), "/a").is_none());
}

#[test]
fn what_the_contract_cannot_carry_is_left_out_and_the_list_is_capped() {
    let long = "x".repeat(257);
    let answer = json!({"data": [{"cwd": "/a", "errors": [], "skills": [
        skill(&long, "/a/1"),
        skill("ok", &"p".repeat(4097)),
        {"name": " trimmed ", "path": " /a/2 ", "enabled": false, "description": "  ", "scope": long,
            "interface": {"displayName": "", "shortDescription": "s".repeat(1025)}},
        {"name": "no-enabled", "path": "/a/3", "description": "d", "scope": "user"}]}]});
    let skills = skills_from_list(&answer, "/a").unwrap();
    assert_eq!(skills.len(), 1, "{skills:?}");
    let s = &skills[0];
    assert_eq!(
        (s.name.as_str(), s.path.as_str(), s.enabled),
        ("trimmed", "/a/2", false)
    );
    assert_eq!((s.description.as_deref(), s.scope.as_deref()), (None, None));
    // C5-42 producer policy: an over-limit description is cut at a character boundary.
    assert_eq!(s.display_name, None);
    assert_eq!(s.short_description, Some("s".repeat(1024)));
    let many: Vec<_> = (0..600)
        .map(|n| skill(&format!("s{n}"), &format!("/p/{n}")))
        .collect();
    let answer = json!({"data": [{"cwd": "/a", "errors": [], "skills": many}]});
    assert_eq!(skills_from_list(&answer, "/a").unwrap().len(), 500);
}

#[test]
fn bounds_and_trimming_follow_the_contract_so_the_list_always_serializes() {
    // The contract counts UTF-16 units and trims ECMAScript whitespace (U+FEFF included), on
    // serialization too: 200 emoji are 200 chars but 400 units, over the 256-unit name bound.
    let emoji_name = "\u{1F600}".repeat(200);
    let emoji_text = "\u{1F600}".repeat(600);
    let surrogate_at_cut = format!("{}\u{1F600}", "a".repeat(1023));
    let space_at_cut = format!("{}{}b", "a".repeat(1000), " ".repeat(30));
    let answer = json!({"data": [{"cwd": "/a", "errors": [], "skills": [
        skill(&emoji_name, "/a/1"),
        {"name": "\u{feff}bom\u{feff}", "path": "\u{feff}/a/2", "enabled": true,
            "description": emoji_text, "scope": "\u{3000}user"},
        {"name": "cuts", "path": "/a/3", "enabled": true, "description": surrogate_at_cut,
            "shortDescription": space_at_cut}]}]});
    let skills = skills_from_list(&answer, "/a").unwrap();
    assert_eq!(skills.len(), 2, "{skills:?}");
    let s = &skills[0];
    assert_eq!((s.name.as_str(), s.path.as_str()), ("bom", "/a/2"));
    assert_eq!(s.scope.as_deref(), Some("user"));
    assert_eq!(
        s.description,
        Some("\u{1F600}".repeat(512)),
        "cut to 1,024 UTF-16 units"
    );
    let s = &skills[1];
    assert_eq!(
        s.description,
        Some("a".repeat(1023)),
        "never half a surrogate pair"
    );
    assert_eq!(
        s.short_description,
        Some("a".repeat(1000)),
        "trimmed again after the cut"
    );
    serde_json::to_string(&skills).expect("the contract carries every kept skill");
}

#[test]
fn redaction_that_outgrows_a_bound_cuts_or_drops_and_never_unredacts() {
    let near_bound = format!("{}sec", "d".repeat(1021));
    let answer = json!({"data": [{"cwd": "/a", "errors": [], "skills": [
        {"name": "kept", "path": "/home/x/SKILL.md", "enabled": true, "description": near_bound},
        skill(&format!("{}sec", "n".repeat(250)), "/a/2")]}]});
    let skills = skills_from_list(&answer, "/a").unwrap();
    assert_eq!(skills.len(), 2);
    let skills = redacted(skills, |t| {
        t.replace("/home/x", "<instance home>")
            .replace("sec", "[redacted]")
    });
    assert_eq!(
        skills.len(),
        1,
        "a name pushed past its bound leaves the skill out"
    );
    let s = &skills[0];
    assert_eq!(
        (s.name.as_str(), s.path.as_str()),
        ("kept", "<instance home>/SKILL.md")
    );
    assert_eq!(
        s.description,
        Some(format!("{}[re", "d".repeat(1021))),
        "the redacted description, cut; never the unredacted one"
    );
    serde_json::to_string(&skills).unwrap();
}

#[test]
fn codex_offers_v1s_three_slash_commands() {
    let commands = slash_commands();
    let shown: Vec<_> = commands
        .iter()
        .map(|c| (c.name.as_str(), c.input.as_ref().map(|i| i.hint.as_str())))
        .collect();
    assert_eq!(
        shown,
        [
            ("compact", None),
            ("goal", Some("Objective, or pause, resume, clear")),
            ("feedback", Some("Describe the issue (optional)"))
        ]
    );
}
