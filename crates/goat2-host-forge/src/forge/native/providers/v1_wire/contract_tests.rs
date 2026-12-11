use super::super::super::{ForgeHttpConfig, NativeContext, replay::ContractFixture};
use super::super::{azure_devops::AzureDevOps, bitbucket::Bitbucket};
use super::replay_support::{replay_backend as backend, run_wire_fixture};

/// Where the native backend deliberately answers differently from the helper it replaces. Each
/// entry keeps the helper's recorded upstream exchanges and states the native answer instead.
fn divergence(provider: &str, path: &std::path::Path, fixture: &mut ContractFixture) {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if name.starts_with("forge-providers")
        && let Some(serde_json::Value::Array(entries)) = &mut fixture.rpc.result
    {
        // Native GitLab reads need no glab redirect proof, so the GitLab entry carries no
        // "unavailable until redirect safety is verified" detail (statuses.rs module comment).
        for entry in entries.iter_mut() {
            *entry = super::statuses::native_view(entry);
        }
    }
    if provider == "azure-devops" && name == "pr-diff-file-contents.json" {
        // The helper answers transport: v1's getDiffFileContents returns the file texts with an
        // extra `binary` key, which the helper server's own `isContents` check then refuses, so
        // Azure DevOps file contents never loaded. The native backend answers the contents.
        assert_eq!(
            fixture.rpc.error.as_deref(),
            Some("transport"),
            "{name}: the helper's answer changed"
        );
        fixture.rpc.error = None;
        fixture.rpc.result = Some(serde_json::json!({"oldContents": "old
", "newContents": "new
"}));
    }
}

#[tokio::test]
async fn recorded_helper_contracts() {
    let context = NativeContext {
        http: ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..Default::default()
        },
        credential_context: None,
    };
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/forge-contract");
    let mut failures = Vec::new();
    for provider in ["azure-devops", "bitbucket"] {
        let mut paths = std::fs::read_dir(root.join(provider))
            .expect("read fixture directory")
            .map(|entry| entry.expect("read fixture entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect::<Vec<_>>();
        paths.sort();
        assert!(!paths.is_empty(), "no fixtures for {provider}");
        for path in paths {
            let mut fixture =
                ContractFixture::parse(&std::fs::read_to_string(&path).expect("read fixture"))
                    .expect("parse fixture");
            divergence(provider, &path, &mut fixture);
            assert_eq!(fixture.provider, provider);
            let result = if provider == "azure-devops" {
                run_wire_fixture(&fixture, |_| backend(AzureDevOps::new(&context))).await
            } else {
                // The recordings ran the helper with GOAT_BITBUCKET_API_BASE_URL=<loopback>/2.0.
                run_wire_fixture(&fixture, |origin| {
                    backend(Bitbucket::with_api_base(&context, &format!("{origin}/2.0")))
                })
                .await
            };
            if let Err(error) = result {
                failures.push(format!("{}: {error}", path.display()));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "contract failures:\n{}",
        failures.join("\n")
    );
}

#[tokio::test]
async fn bitbucket_api_token_uses_basic_authorization() {
    use super::super::super::replay::run_contract;
    use super::replay_support::{
        TOKEN, admitted_from, authority_of, fill_host, normalize_synced_at, unfill_host,
    };
    use base64::Engine as _;

    let fixture = ContractFixture::load("bitbucket/pr-get-success-api-token.json");
    let context = NativeContext {
        http: ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..Default::default()
        },
        credential_context: None,
    };
    let received = run_contract(&fixture, TOKEN, |target| async move {
        let backend = backend(Bitbucket::with_api_base(
            &context,
            &format!("{}/2.0", target.origin),
        ));
        let authority = authority_of(&target.origin);
        let mut params = target.params;
        fill_host(&mut params, &authority);
        let admitted = admitted_from(&params)?;
        params
            .as_object_mut()
            .expect("fixture params object")
            .remove("credential");
        let mut result = backend.rpc("pr.get", params, &admitted).await?;
        normalize_synced_at(&mut result);
        unfill_host(&mut result, &authority);
        Ok(result)
    })
    .await
    .expect("replay API-token fixture");
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("person@example.test:{TOKEN}"))
    );
    assert!(!received.is_empty());
    assert!(
        received
            .iter()
            .all(|request| request.header("authorization") == Some(expected.as_str()))
    );
}
