use goat2_contracts::ThreadCard;
use serde_json::json;

#[test]
fn resolves_worktree_then_root_then_engine_and_rejects_null() {
    let mut doc: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/card_file/example.json")).unwrap();
    let card = &mut doc["card"];
    card["engine"]["cwd"] = json!("/engine");
    card["workspace"] = json!({"mode":"worktree", "root":"/root", "worktreePath":"/wt",
        "branch":null, "baseRef":null, "managed":true, "preparation":null});
    let decode = |v: &serde_json::Value| serde_json::from_value::<ThreadCard>(v.clone()).unwrap();
    assert_eq!(decode(card).resolved_cwd(), "/wt");
    assert_eq!(decode(card).resolved_cwd_option().as_deref(), Some("/wt"));

    // Ready worktree resolves to its worktree path.
    card["workspace"]["preparation"] = json!("ready");
    assert_eq!(decode(card).resolved_cwd_option().as_deref(), Some("/wt"));

    // Preparing or failed worktree cards NEVER advertise the project root or unverified path.
    card["workspace"]["preparation"] = json!("preparing");
    assert_eq!(decode(card).resolved_cwd_option(), None);
    assert_eq!(decode(card).resolved_cwd(), "");
    card["workspace"]["worktreePath"] = json!(null);
    assert_eq!(decode(card).resolved_cwd_option(), None);
    card["workspace"]["preparation"] = json!("failed");
    assert_eq!(decode(card).resolved_cwd_option(), None);

    // A worktree-mode card with blank/missing worktreePath never falls back to root or engine.cwd.
    card["workspace"]["preparation"] = json!(null);
    card["workspace"]["worktreePath"] = json!("  ");
    assert_eq!(decode(card).resolved_cwd_option(), None);

    // Non-worktree (local) threads resolve workspace.root, then engine.cwd, then None.
    card["workspace"]["mode"] = json!("local");
    assert_eq!(decode(card).resolved_cwd(), "/root");
    assert_eq!(decode(card).resolved_cwd_option().as_deref(), Some("/root"));
    card["workspace"]["root"] = json!(" ");
    assert_eq!(decode(card).resolved_cwd(), "/engine");
    card["engine"]["cwd"] = json!("");
    assert_eq!(decode(card).resolved_cwd_option(), None);
    card["effectiveCwd"] = json!(null);
    assert!(serde_json::from_value::<ThreadCard>(card.clone()).is_err());
}
