use super::super::super::{ForgeHttpConfig, NativeContext, replay::ContractFixture};
use super::super::{azure_devops::AzureDevOps, bitbucket::Bitbucket};
use super::{backend, replay_support::run_wire_fixture};

#[tokio::test]
async fn recorded_helper_contracts() {
    let context = NativeContext {
        http: ForgeHttpConfig {
            read_retries: 0,
            system_proxy: false,
            ..Default::default()
        },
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
            let fixture =
                ContractFixture::parse(&std::fs::read_to_string(&path).expect("read fixture"))
                    .expect("parse fixture");
            assert_eq!(fixture.provider, provider);
            let result = if provider == "azure-devops" {
                run_wire_fixture(&fixture, |_| backend(AzureDevOps::new(&context))).await
            } else {
                // Bitbucket's native adapter needs the test-only trusted-host/API-base knob
                // supplied by its parallel implementation before loopback recordings can pass.
                run_wire_fixture(&fixture, |_| backend(Bitbucket::new(&context))).await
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
    };
    let received = run_contract(&fixture, TOKEN, |target| async move {
        // Use Bitbucket's test-only trusted-host/API-base constructor when that lane supplies it.
        let backend = backend(Bitbucket::new(&context));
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
