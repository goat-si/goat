use super::*;
use goat2_engine_api::LaunchSpec;
use serde_json::json;
use std::collections::BTreeMap;

fn target(env: &[(&str, &str)], home: Option<PathBuf>) -> ProviderTarget {
    ProviderTarget {
        instance_id: "cursor".into(),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![],
            env: env
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<BTreeMap<_, _>>(),
        }),
        home,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

fn stored(backend: &str, expires: Option<i64>) -> Value {
    let mut value = json!({"version":1, "backendUrl":backend, "apiKey":" key-1 ", "createdAtMs":1, "email":"a@example.test"});
    if let Some(at) = expires {
        value["apiKeyExpiresAtMs"] = json!(at);
    }
    value
}

#[test]
fn the_path_is_the_helpers() {
    let data = Path::new("/data");
    assert_eq!(
        path(Some(data), &target(&[], None)),
        Some(PathBuf::from("/data/provider-auth/cursor/cursor.json"))
    );
    let mut other = target(&[], None);
    other.instance_id = "my cursor/../x".into();
    assert_eq!(
        path(Some(data), &other),
        Some(PathBuf::from(
            "/data/provider-auth/my%20cursor%2F%2E%2E%2Fx/cursor.json"
        ))
    );
    assert_eq!(encode_path_segment(""), "default");
    assert_eq!(
        path(None, &target(&[], Some("/h".into()))),
        Some(PathBuf::from("/h/cursor-auth.json"))
    );
    assert_eq!(path(None, &target(&[], None)), None);
}

#[test]
fn backends_compare_like_the_helper() {
    assert_eq!(backend_identity(None), PRODUCTION_BACKEND);
    assert_eq!(backend_identity(Some("  ")), PRODUCTION_BACKEND);
    assert_eq!(
        backend_identity(Some("HTTPS://API2.cursor.sh:443/")),
        PRODUCTION_BACKEND
    );
    assert_ne!(
        backend_identity(Some("https://staging.example.test")),
        PRODUCTION_BACKEND
    );
    assert_eq!(
        backend_identity(Some("http://127.0.0.1:8080/api/")),
        "http://127.0.0.1:8080/api"
    );
}

#[test]
fn only_a_valid_sign_in_for_this_backend_is_used() {
    let ok = parse_valid(&stored("https://api2.cursor.sh/", None), None, 10).unwrap();
    assert_eq!(ok.api_key, "key-1");
    assert_eq!(ok.email.as_deref(), Some("a@example.test"));
    assert!(!format!("{ok:?}").contains("key-1"));
    assert!(parse_valid(&stored(PRODUCTION_BACKEND, Some(20)), None, 10).is_some());
    assert!(parse_valid(&stored(PRODUCTION_BACKEND, Some(10)), None, 10).is_none());
    assert!(parse_valid(&stored("https://other.example.test", None), None, 10).is_none());
    assert!(
        parse_valid(
            &stored("https://other.example.test", None),
            Some("https://other.example.test/"),
            10
        )
        .is_some()
    );
    for bad in [
        json!({"version":2, "backendUrl":PRODUCTION_BACKEND, "apiKey":"k", "createdAtMs":1}),
        json!({"version":1, "backendUrl":"", "apiKey":"k", "createdAtMs":1}),
        json!({"version":1, "backendUrl":PRODUCTION_BACKEND, "apiKey":"  ", "createdAtMs":1}),
        json!({"version":1, "backendUrl":PRODUCTION_BACKEND, "apiKey":"k"}),
        json!({"version":1, "backendUrl":PRODUCTION_BACKEND, "apiKey":"k", "createdAtMs":1, "email":3}),
        json!({"version":1, "backendUrl":PRODUCTION_BACKEND, "apiKey":"k", "createdAtMs":1, "apiKeyExpiresAtMs":"soon"}),
        json!([]),
    ] {
        assert!(parse_valid(&bad, None, 10).is_none(), "{bad}");
    }
}

#[test]
fn reading_refuses_links_and_large_files_and_clear_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("cursor.json");
    std::fs::write(&file, stored(PRODUCTION_BACKEND, None).to_string()).unwrap();
    assert_eq!(read_valid(&file, None).unwrap().api_key, "key-1");
    #[cfg(unix)]
    {
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(read_valid(&link, None).is_none());
    }
    let large = dir.path().join("large.json");
    std::fs::write(&large, vec![b' '; 70 * 1024]).unwrap();
    assert!(read_valid(&large, None).is_none());
    clear(&file).unwrap();
    assert!(!file.exists());
    clear(&file).unwrap();
}

#[test]
fn the_scope_follows_the_helpers_order_and_backend_rules() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let file = data.join("provider-auth/cursor/cursor.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, stored(PRODUCTION_BACKEND, None).to_string()).unwrap();
    let no_host = |_: &str| None;

    // The stored sign-in serves an instance without a key, as CURSOR_API_KEY for the child.
    let scope = Scope::of(&target(&[], None), Some(data), no_host);
    assert_eq!(scope.child_env(), Some((API_KEY_ENV, "key-1")));
    assert!(scope.server_logins);

    // An API key (the instance's or the host's) wins over the stored sign-in.
    let scope = Scope::of(&target(&[(API_KEY_ENV, "own")], None), Some(data), no_host);
    assert_eq!(
        (scope.api_key.as_deref(), scope.child_env()),
        (Some("own"), None)
    );
    let host_token = |name: &str| (name == AUTH_TOKEN_ENV).then(|| "secret-token".to_owned());
    let shown = format!(
        "{:?} {:?}",
        scope,
        Scope::of(&target(&[], None), Some(data), host_token)
    );
    for secret in ["own", "key-1", "secret-token"] {
        assert!(!shown.contains(secret), "{shown}");
    }
    let host_key = |name: &str| (name == API_KEY_ENV).then(|| "host".to_owned());
    let scope = Scope::of(&target(&[], None), Some(data), host_key);
    assert_eq!(
        (scope.api_key.as_deref(), scope.child_env()),
        (Some("host"), None)
    );

    // Another backend: the host's key and token stay behind, and the production sign-in does not apply.
    let host = |name: &str| match name {
        API_KEY_ENV => Some("host".to_owned()),
        AUTH_TOKEN_ENV => Some("token".to_owned()),
        _ => None,
    };
    let scope = Scope::of(
        &target(&[(BACKEND_ENV, "https://other.example.test")], None),
        Some(data),
        host,
    );
    assert_eq!(scope.api_key, None);
    assert_eq!(scope.auth_token, None);
    assert_eq!(scope.child_env(), None);
    assert_eq!(scope.remove, vec![API_KEY_ENV, AUTH_TOKEN_ENV]);
    assert!(!scope.server_logins);
    // The same backend spelled differently is not another backend.
    let scope = Scope::of(
        &target(&[(BACKEND_ENV, "https://API2.cursor.sh/")], None),
        Some(data),
        host,
    );
    assert_eq!(
        (scope.api_key.as_deref(), scope.remove.len()),
        (Some("host"), 0)
    );
    // Another endpoint keeps the key but not the host's token.
    let scope = Scope::of(
        &target(&[(ENDPOINT_ENV, "https://other.example.test")], None),
        Some(data),
        host,
    );
    assert_eq!(scope.api_key.as_deref(), Some("host"));
    assert_eq!(scope.remove, vec![AUTH_TOKEN_ENV]);

    // No data dir and no private home: no stored sign-in.
    assert_eq!(Scope::of(&target(&[], None), None, no_host).stored, None);
}
