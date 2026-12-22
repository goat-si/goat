use super::*;

#[tokio::test]
async fn cli_path_preflights_without_replaying_grok_login() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let dirs = ["broken", "good", "later"].map(|d| root.join(d));
    for (index, path) in dirs.iter().enumerate() {
        std::fs::create_dir(path).unwrap();
        crate::test_script::write_script(
            &path.join("grok"),
            &format!(
                r#"#!/bin/sh
if [ "$1" = --version ]; then
    [ -z "$XAI_API_KEY$PRIVATE_VALUE" ] || exit 1
    [ {index} -gt 0 ] || exit 1
    echo 1.0.0
    exit 0
fi
[ "$1" = login ] && echo {index} >> "$MARKER"
exit 1
"#
            ),
        );
    }
    let marker = root.join("attempts");
    let env = BTreeMap::from([
        (
            "PATH".into(),
            std::env::join_paths(dirs).unwrap().into_string().unwrap(),
        ),
        ("MARKER".into(), marker.display().to_string()),
        ("XAI_API_KEY".into(), "sensitive".into()),
        ("PRIVATE_VALUE".into(), "sensitive".into()),
    ]);
    let flows = std::sync::Arc::new(crate::sign_in::SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    flows.start_with_owner(
        &goat2_contracts::ProviderInstanceId::from("grok"),
        methods(),
        Some(CredentialOwner::Goat2),
        tx,
        move |flow| async move {
            run_official_grok_login(Path::new("grok"), &env, &["PRIVATE_VALUE".into()], &flow).await
        },
    );
    while let Some(state) = rx.recv().await {
        if matches!(
            state.phase,
            ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
        ) {
            assert_eq!(state.phase, ProviderAuthPhase::Failed);
            break;
        }
    }
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "1\n");
}
