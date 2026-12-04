use super::text_generation::*;

#[test]
fn v1_commit_sanitization_and_formatting() {
    let (subject, body) = sanitize_commit_message("  Add support...\nignored", "  Details  ");
    assert_eq!(subject, "Add support");
    assert_eq!(
        format_commit_message(&subject, &body),
        "Add support\n\nDetails"
    );
    assert_eq!(sanitize_commit_message("...", "").0, "Update project files");
}

#[test]
fn generated_subject_does_not_split_a_grapheme_cluster() {
    let subject = format!("{}👩‍💻", "x".repeat(69));
    assert_eq!(sanitize_commit_message(&subject, "").0, "x".repeat(69));
    let combining = format!("{}e\u{301}", "x".repeat(71));
    assert_eq!(sanitize_commit_message(&combining, "").0, "x".repeat(71));
}

#[test]
fn v1_branch_sanitization_and_deduplication() {
    assert_eq!(
        sanitize_feature_branch_name(" Add things! "),
        "feature/add-things"
    );
    assert_eq!(
        resolve_auto_feature_branch_name(&["feature/add-things".into()], "Add things!"),
        "feature/add-things-2"
    );
    assert_eq!(
        resolve_auto_feature_branch_name(&["feature".into()], "add"),
        "feature-2/add"
    );
}

#[test]
fn v1_context_and_prompt_contracts() {
    assert_eq!(limit_context("abcd", 2), "ab\n\n[truncated]");
    let (prompt, schema) = commit_prompt(Some("main"), "one file", "diff", true);
    assert!(prompt.contains("Staged files:\none file"));
    assert_eq!(
        schema["required"],
        serde_json::json!(["subject", "body", "branch"])
    );
}

#[test]
fn v1_pr_prompt_uses_template_and_schema() {
    let (prompt, schema) = pr_prompt(
        "main",
        "feature/a",
        "commits",
        "stat",
        "patch",
        Some("## Checklist"),
        None,
    );
    assert!(prompt.contains("Repository change request template:\n## Checklist"));
    assert!(prompt.contains("follow the repository change request template structure"));
    assert_eq!(schema["required"], serde_json::json!(["title", "body"]));
}

#[test]
fn v1_branch_prompt_and_latin_folding() {
    let (prompt, schema) = branch_prompt("Fix search");
    assert!(prompt.contains("User message:\nFix search"));
    assert_eq!(schema["required"], serde_json::json!(["branch"]));
    assert_eq!(
        sanitize_feature_branch_name("Fóø ßearch"),
        "feature/foo-ssearch"
    );
}
