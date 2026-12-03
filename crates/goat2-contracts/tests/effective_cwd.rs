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
    card["workspace"]["worktreePath"] = json!("  ");
    assert_eq!(decode(card).resolved_cwd(), "/root");
    card["workspace"]["root"] = json!(" ");
    assert_eq!(decode(card).resolved_cwd(), "/engine");
    card["engine"]["cwd"] = json!("");
    assert_eq!(decode(card).resolved_cwd_option(), None);
    card["effectiveCwd"] = json!(null);
    assert!(serde_json::from_value::<ThreadCard>(card.clone()).is_err());
}
