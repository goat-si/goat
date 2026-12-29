use super::*;

fn no_env(_: &str) -> Option<String> {
    None
}

#[test]
fn auto_compact_window_precedence() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-usage-{}", crate::util::uuid()));
    let cwd = dir.join("project");
    let home = dir.join("home");
    std::fs::create_dir_all(cwd.join(".claude")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let files = settings_files(cwd.to_str().unwrap(), &home);
    let write = |path: PathBuf, value: Value| std::fs::write(path, value.to_string()).unwrap();
    let launch = Map::new();
    let model = "claude-opus-4-5";

    write(
        home.join("settings.json"),
        serde_json::json!({"autoCompactWindow": 300_000}),
    );
    assert_eq!(
        resolve_auto_compact_window(model, &launch, &files, &no_env),
        Some(300_000)
    );

    write(
        cwd.join(".claude/settings.json"),
        serde_json::json!({"modelSettings": {model: {"autoCompactWindow": 250_000}}}),
    );
    assert_eq!(
        resolve_auto_compact_window(model, &launch, &files, &no_env),
        Some(250_000)
    );
    assert_eq!(
        resolve_auto_compact_window(&format!("{model}[1m]"), &launch, &files, &no_env),
        Some(250_000),
        "the [1m] suffix is not part of the model key"
    );

    write(
        cwd.join(".claude/settings.local.json"),
        serde_json::json!({"modelSettings": {model: {"autoCompactWindow": "auto"}}}),
    );
    assert_eq!(
        resolve_auto_compact_window(model, &launch, &files, &no_env),
        None
    );

    let env =
        |name: &str| (name == "CLAUDE_CODE_AUTO_COMPACT_WINDOW").then(|| "500000".to_string());
    assert_eq!(
        resolve_auto_compact_window(model, &launch, &files, &env),
        Some(500_000)
    );

    let mut settings_env = Map::new();
    settings_env.insert(
        "env".into(),
        serde_json::json!({"DISABLE_AUTO_COMPACT": "1"}),
    );
    assert_eq!(
        resolve_auto_compact_window(model, &settings_env, &files, &env),
        None
    );

    let mut disabled = Map::new();
    disabled.insert("autoCompactEnabled".into(), Value::Bool(false));
    assert_eq!(
        resolve_auto_compact_window(model, &disabled, &files, &env),
        None
    );
    let _ = std::fs::remove_dir_all(&dir);
}
