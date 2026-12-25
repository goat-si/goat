use super::*;

const LOOPBACK: &str = "https://accounts.google.com/o/oauth2/v2/auth?client_id=x&response_type=code&state=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A43123%2F";

#[test]
fn sign_in_url_must_be_googles_loopback_page() {
    assert_eq!(
        stdout_line(&format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{LOOPBACK}")),
        StdoutLine::AuthUrl(LOOPBACK.into())
    );
    for bad in [
        LOOPBACK.replace("accounts.google.com", "evil.example"),
        LOOPBACK.replace("state=abc", "state=abc&state=def"),
        LOOPBACK.replace("43123", "80"),
        LOOPBACK.replace("response_type=code", "response_type=token"),
        format!("{LOOPBACK}#frag"),
    ] {
        assert_eq!(
            stdout_line(&format!("{ANTIGRAVITY_AUTH_STDOUT_PREFIX}{bad}")),
            StdoutLine::Fail(ANTIGRAVITY_INVALID_SIGN_IN_URL.into()),
            "{bad}"
        );
    }
    assert_eq!(stdout_line("{\"jsonrpc\":\"2.0\"}"), StdoutLine::Json);
}

#[test]
fn stderr_reports_links_and_harness_failures() {
    assert_eq!(
        stderr_line(&format!(
            "{ANTIGRAVITY_AUTH_BROWSER_MARKER}\"{LOOPBACK}\"\r"
        )),
        StderrLine::AuthUrl(LOOPBACK.into())
    );
    assert_eq!(
        stderr_line(&format!(
            "{ANTIGRAVITY_AUTH_STDOUT_PREFIX}https://evil.example/"
        )),
        StderrLine::Ignore
    );
    assert_eq!(
        stderr_line(
            "I1022 11:04:37.910207 1865358 local_connection.py:551] harness stderr: Agent run failed: failed to handle call hook response"
        ),
        StderrLine::Fail(ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.into())
    );
    assert_eq!(
        stderr_line("E1022 11:04:37.9 42 server.py:10] Agent connection lost for session s1"),
        StderrLine::Fail(ANTIGRAVITY_HARNESS_FAILURE_MESSAGE.into())
    );
    assert_eq!(stderr_line("I1022 ordinary log"), StderrLine::Ignore);
}

#[test]
fn login_code_or_callback_page() {
    let code_url = "https://accounts.google.com/o/oauth2/auth?response_type=code&state=s1&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback";
    let pending = parse_authorization_url(code_url, AuthorizationUrlKind::Code).unwrap();
    assert_eq!(
        login_response(&pending, " 4/abc-DEF "),
        Some("4/abc-DEF".into())
    );
    assert_eq!(
        login_response(
            &pending,
            "https://antigravity.google/oauth-callback?state=s1&code=c"
        )
        .as_deref(),
        Some("https://antigravity.google/oauth-callback?state=s1&code=c")
    );
    assert_eq!(
        login_response(
            &pending,
            "https://antigravity.google/oauth-callback?state=other&code=c"
        ),
        None
    );
    assert_eq!(login_response(&pending, "a\nb"), None);
}

/// v1 antigravityAuthSupport.ts:401-420: on Linux the first existing absolute CA candidate is
/// the bundle, NIX_SSL_CERT_FILE first; elsewhere none (round 7 part 5a.7).
#[test]
fn linux_profiles_find_a_ca_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("nix-ca.pem");
    std::fs::write(&bundle, "cert").unwrap();
    let env: HashMap<String, String> =
        [("NIX_SSL_CERT_FILE".to_owned(), bundle.display().to_string())].into();
    let mut profile = AntigravityProfile::new(Path::new("/p"), String::new());
    profile.linux = true;
    let linux = profile.clone().with_linux_ca_bundle(&env);
    assert_eq!(linux.ca_bundle_path.as_deref(), Some(bundle.as_path()));
    let relative: HashMap<String, String> =
        [("NIX_SSL_CERT_FILE".to_owned(), "nix-ca.pem".to_owned())].into();
    assert_ne!(
        profile
            .clone()
            .with_linux_ca_bundle(&relative)
            .ca_bundle_path,
        Some(PathBuf::from("nix-ca.pem"))
    );
    profile.linux = false;
    assert_eq!(profile.with_linux_ca_bundle(&env).ca_bundle_path, None);
}

#[test]
fn sign_in_errors_and_config_issues() {
    assert!(is_sign_in_required(-32000, "Authentication required"));
    assert!(is_sign_in_required(
        -32603,
        "No browser is available here. Run agy acp --login"
    ));
    assert!(!is_sign_in_required(-32603, "Internal error"));
    let mut auth = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::GeminiApiKey,
        ..Default::default()
    };
    assert_eq!(
        auth.issue(),
        Some("Enter a Gemini API key in the Antigravity provider settings.")
    );
    // A distinctive key, so the Debug check below proves it is left out (round 7 part 5a.5).
    auth.api_key = "AIzaSy-distinctive-test-key-4242".into();
    assert_eq!(auth.issue(), None);
    let debug = format!("{auth:?}");
    assert!(!debug.contains("distinctive-test-key"), "{debug}");
    assert!(debug.contains("<set>"), "{debug}");
    let business = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::OauthBusiness,
        gcp_project: "p".into(),
        gcp_location: "l".into(),
        ..Default::default()
    };
    assert_eq!(
        business.profile_settings(),
        "{\"auth\":{\"type\":\"oauth-business\"},\"gcp\":{\"project\":\"p\",\"location\":\"l\"}}\n"
    );
}

#[test]
fn environment_isolates_credentials_and_profile() {
    let mut profile = AntigravityProfile::new(Path::new("/p"), "'node' '-e'".into());
    profile.windows = false;
    let base: HashMap<String, String> = [
        ("GOOGLE_API_KEY".to_owned(), "leak".to_owned()),
        ("Gemini_Home".to_owned(), "/x".to_owned()),
    ]
    .into();
    let auth = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::GeminiApiKey,
        api_key: "secret".into(),
        ..Default::default()
    };
    let harness = Some(Path::new("/opt/harness"));
    let env = antigravity_environment(&profile, &base, &auth, harness, Some(Path::new("/t")));
    assert!(env.remove.contains(&"GOOGLE_API_KEY".to_owned()));
    assert!(env.remove.contains(&"Gemini_Home".to_owned()));
    let set: HashMap<_, _> = env.set.into_iter().collect();
    assert_eq!(set["GEMINI_API_KEY"], "secret");
    assert_eq!(set["GEMINI_HOME"], "/p");
    assert_eq!(set["TMPDIR"], "/t");
    for windows in [false, true] {
        profile.windows = windows;
        let native = antigravity_environment(&profile, &base, &auth, None, Some(Path::new("/t")));
        assert!(
            !native
                .set
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "TMPDIR" | "TEMP" | "TMP")),
            "the native program's shells would fill GOAT's folder"
        );
    }
    profile.windows = false;
    assert_eq!(set["AGY_CLI_DISABLE_AUTO_UPDATE"], "true");
    assert!(!set.contains_key("SSH_CONNECTION"));
    assert!(!set.contains_key("ELECTRON_RUN_AS_NODE"));
    assert!(env.remove.contains(&"ELECTRON_RUN_AS_NODE".to_owned()));
    assert_eq!(
        spawn_args(None, &profile),
        [
            "acp",
            "--gemini-dir",
            "/p",
            "--app-data-dir",
            "antigravity-acp"
        ]
    );
    let dirs = instance_directories(Path::new("/s"), "antigravity");
    assert!(dirs.profile.starts_with("/s/providers/antigravity"));
    assert_eq!(dirs.runtime_temp.file_name().unwrap().len(), 12);
    assert!(browser_command("/opt/a:b/node", false).is_err());
    assert!(browser_command("C:\\x;y\\node.exe", true).is_err());
    assert!(
        browser_command("node", false)
            .unwrap()
            .starts_with("'node' '-e' ")
    );
}

/// v1 prepareAntigravityProfile (:496-509): a prepared profile that knows the user's home
/// links the person's rules and skills in; one without a home links nothing.
#[cfg(unix)]
#[test]
fn prepare_links_the_users_rules_and_skills() {
    let dir = tempfile::tempdir().unwrap();
    let gemini = dir.path().join("home/.gemini");
    std::fs::create_dir_all(gemini.join("config/skills")).unwrap();
    std::fs::write(gemini.join("AGENTS.md"), "rules").unwrap();
    std::fs::write(gemini.join("oauth_creds.json"), "secret").unwrap();
    let auth = AntigravityAuthConfig::default();

    let bare = AntigravityProfile::new(&dir.path().join("bare"), String::new());
    bare.prepare(&auth).unwrap();
    assert!(bare.link_user_files().is_empty());
    assert!(std::fs::symlink_metadata(bare.gemini_home.join("AGENTS.md")).is_err());

    let mut profile = AntigravityProfile::new(&dir.path().join("profile"), String::new());
    profile.windows = false;
    profile.user_home = Some(dir.path().join("home"));
    profile.prepare(&auth).unwrap();
    assert_eq!(profile.link_user_files(), Vec::<&str>::new());
    assert_eq!(
        std::fs::read_link(profile.gemini_home.join("AGENTS.md")).ok(),
        Some(gemini.join("AGENTS.md"))
    );
    assert_eq!(
        std::fs::read_link(profile.gemini_home.join("config/skills")).ok(),
        Some(gemini.join("config/skills"))
    );
    assert!(!profile.gemini_home.join("oauth_creds.json").exists());
}

/// A prepared profile allowed to adopt takes the person's GOAT 1 sign-in for the same instance
/// (the GOAT 1 profile keyed like [instance_directories]); one that only links user files does
/// not.
#[test]
fn a_prepared_profile_adopts_the_goat1_sign_in_of_its_instance() {
    use crate::agents::antigravity_goat1_sign_in::Adoption;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let goat1 = home
        .join(".goat/userdata/providers/antigravity")
        .join(instance_key("antigravity"))
        .join("antigravity-acp");
    std::fs::create_dir_all(&goat1).unwrap();
    std::fs::write(goat1.join("antigravity-oauth-token"), "signed in").unwrap();
    let auth = AntigravityAuthConfig::default();
    let dirs = instance_directories(&dir.path().join("goat2"), "antigravity");
    assert!(dirs.profile.ends_with(instance_key("antigravity")));

    let mut bare = AntigravityProfile::new(&dirs.profile, String::new());
    bare.user_home = Some(home.clone());
    bare.prepare(&auth).unwrap();
    assert!(bare.adopt_goat1_sign_in("antigravity").is_none());
    assert!(!bare.acp_directory.join("antigravity-oauth-token").exists());

    let mut profile = AntigravityProfile::new(&dirs.profile, String::new());
    profile.goat1_homes = crate::agents::antigravity_goat1_sign_in::goat1_homes(&home, None);
    profile.prepare(&auth).unwrap();
    assert_eq!(
        profile.adopt_goat1_sign_in("antigravity").unwrap().unwrap(),
        Adoption::Adopted
    );
    assert_eq!(
        std::fs::read_to_string(profile.acp_directory.join("antigravity-oauth-token")).unwrap(),
        "signed in"
    );
}

#[test]
fn antigravity_environment_forces_cli_file_token_storage_and_browser_ssh_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let profile = AntigravityProfile::new(dir.path(), String::new());
    let base_env = HashMap::from([
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "0".into()),
        ("GEMINI_API_KEY".into(), "leaked".into()),
    ]);
    for method in [
        AntigravityAuthMethod::OauthPersonal,
        AntigravityAuthMethod::OauthBusiness,
    ] {
        let auth = AntigravityAuthConfig {
            auth_method: method,
            ..Default::default()
        };
        let env = antigravity_environment(&profile, &base_env, &auth, None, None);
        assert!(
            env.remove
                .iter()
                .any(|k| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
        );
        let set: HashMap<_, _> = env.set.into_iter().collect();
        assert_eq!(
            set.get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
                .map(String::as_str),
            Some("1")
        );
        assert_eq!(
            set.get("AGY_ACP_FORCE_FILE_STORAGE").map(String::as_str),
            Some("1")
        );
        assert_eq!(
            set.get("SSH_CONNECTION").map(String::as_str),
            Some("127.0.0.1 0 127.0.0.1 0")
        );
    }
}

#[test]
fn clear_profile_sign_in_files_removes_local_tokens_and_ignores_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let acp = profile.join("antigravity-acp");
    let cache = acp.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let tok = acp.join("antigravity-oauth-token");
    let legacy = acp.join("acp_token.json");
    let state = cache.join("acp-auth-state.json");
    let keep = acp.join("settings.json");
    std::fs::write(&tok, "secret").unwrap();
    std::fs::write(&legacy, "legacy").unwrap();
    std::fs::write(&state, "{}").unwrap();
    std::fs::write(&keep, "{}").unwrap();
    #[cfg(unix)]
    {
        let outside = dir.path().join("outside");
        std::fs::write(&outside, "keep-me").unwrap();
        std::os::unix::fs::symlink(&outside, acp.join("acp_auth_state.json")).unwrap();
        assert_eq!(clear_profile_sign_in_files(&profile), 3);
        assert!(outside.exists());
        assert!(acp.join("acp_auth_state.json").symlink_metadata().is_ok());
    }
    #[cfg(not(unix))]
    assert_eq!(clear_profile_sign_in_files(&profile), 3);
    assert!(!tok.exists());
    assert!(!legacy.exists());
    assert!(!state.exists());
    assert!(keep.exists());
}

#[test]
fn system_cli_storage_omits_file_storage_overrides_and_keeps_isolated_for_non_google_or_extra() {
    let dir = tempfile::tempdir().unwrap();
    let profile = AntigravityProfile::new(dir.path(), String::new());
    let base_env = HashMap::from([
        ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "1".into()),
        ("GEMINI_API_KEY".into(), "leaked".into()),
    ]);
    let system_oauth = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::OauthPersonal,
        credential_storage: AntigravityCredentialStorage::SystemCli,
        ..Default::default()
    };
    assert_eq!(
        system_oauth.effective_storage(true, true),
        AntigravityCredentialStorage::SystemCli
    );
    // Extra accounts and managed harness runtimes always stay isolated.
    assert_eq!(
        system_oauth.effective_storage(false, true),
        AntigravityCredentialStorage::IsolatedProfile
    );
    assert_eq!(
        system_oauth.effective_storage(true, false),
        AntigravityCredentialStorage::IsolatedProfile
    );
    let api_key = AntigravityAuthConfig {
        auth_method: AntigravityAuthMethod::GeminiApiKey,
        api_key: "AIza-test".into(),
        credential_storage: AntigravityCredentialStorage::SystemCli,
        ..Default::default()
    };
    assert_eq!(
        api_key.effective_storage(true, true),
        AntigravityCredentialStorage::IsolatedProfile
    );

    let env = antigravity_environment(&profile, &base_env, &system_oauth, None, None);
    let set: HashMap<_, _> = env.set.into_iter().collect();
    assert!(
        !set.contains_key("AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
        "SystemCli must share OS keyring instead of forcing file token storage"
    );
    assert!(!set.contains_key("AGY_ACP_FORCE_FILE_STORAGE"));
    assert!(!set.contains_key("SSH_CONNECTION"));
    assert!(
        env.remove
            .iter()
            .any(|k| k == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
    );
}

#[test]
fn clear_stale_override_auth_state_removes_only_non_google_overrides_and_ignores_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let acp_dir = dir.path().join("antigravity-acp");
    let cache = acp_dir.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let state = cache.join("acp-auth-state.json");

    std::fs::write(&state, r#"{"methodId":"gemini-api-key"}"#).unwrap();
    assert!(clear_stale_override_auth_state(&acp_dir));
    assert!(!state.exists());

    std::fs::write(&state, r#"{"methodId":"agent-platform"}"#).unwrap();
    assert!(clear_stale_override_auth_state(&acp_dir));
    assert!(!state.exists());

    std::fs::write(&state, r#"{"methodId":"oauth-personal"}"#).unwrap();
    assert!(!clear_stale_override_auth_state(&acp_dir));
    assert!(state.exists());

    #[cfg(unix)]
    {
        std::fs::remove_file(&state).unwrap();
        let outside = dir.path().join("outside.json");
        std::fs::write(&outside, r#"{"methodId":"gemini-api-key"}"#).unwrap();
        std::os::unix::fs::symlink(&outside, &state).unwrap();
        assert!(!clear_stale_override_auth_state(&acp_dir));
        assert!(outside.exists());
    }
}

#[test]
fn parse_login_status_output_reads_email_and_plan_cleanly() {
    let with_plan = parse_login_status_output("Signed in as alice@example.com (Google AI Pro).\n")
        .expect("signed in with plan");
    assert_eq!(with_plan.email.as_deref(), Some("alice@example.com"));
    assert_eq!(with_plan.plan.as_deref(), Some("Google AI Pro"));

    let email_only =
        parse_login_status_output("Signed in as bob@corp.example.\n").expect("email only");
    assert_eq!(email_only.email.as_deref(), Some("bob@corp.example"));
    assert_eq!(email_only.plan, None);

    let payg = parse_login_status_output("Signed in as Pay-as-you-go.\n").expect("payg");
    assert_eq!(payg.email, None);
    assert_eq!(payg.plan.as_deref(), Some("Pay-as-you-go"));

    assert_eq!(
        parse_login_status_output("Error: not signed in; run 'agy login' to sign in"),
        None
    );
}

#[test]
fn system_login_sync_does_not_overwrite_a_refreshed_profile_token() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let system = home.join(".gemini/antigravity-cli");
    let profile = dir.path().join("profile");
    std::fs::create_dir_all(&system).unwrap();
    std::fs::create_dir_all(&profile).unwrap();
    let source = system.join("antigravity-oauth-token");
    let dest = profile.join("antigravity-oauth-token");
    std::fs::write(
        &source,
        r#"{"access_token":"old","refresh_token":"same","expiry_date":1000}"#,
    )
    .unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&profile, &home),
        Ok(true)
    );
    let fresh = r#"{"access_token":"new","refresh_token":"same","expiry_date":2000}"#;
    std::fs::write(&dest, fresh).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&profile, &home),
        Ok(false)
    );
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), fresh);
    let system_fresh = r#"{"access_token":"system-new","refresh_token":"same","expiry_date":3000}"#;
    std::fs::write(&source, system_fresh).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&profile, &home),
        Ok(true)
    );
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), system_fresh);
    let switched = r#"{"access_token":"switched","refresh_token":"other","expiry_date":500}"#;
    std::fs::write(&source, switched).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&profile, &home),
        Ok(true)
    );
    assert_eq!(std::fs::read_to_string(&dest).unwrap(), switched);
}

#[test]
fn sync_system_login_file_into_profile_copies_atomically_and_removes_when_signed_out() {
    let dir = tempfile::tempdir().unwrap();
    let user_home = dir.path().join("user");
    let source_dir = user_home.join(".gemini").join("antigravity-cli");
    std::fs::create_dir_all(&source_dir).unwrap();
    let profile = dir.path().join("profile");
    let acp_dir = profile.join("antigravity-acp");
    std::fs::create_dir_all(&acp_dir).unwrap();

    let source = source_dir.join("antigravity-oauth-token");
    let dest = acp_dir.join("antigravity-oauth-token");
    std::fs::write(&source, r#"{"access_token":"tok-a"}"#).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&acp_dir, &user_home),
        Ok(true)
    );
    assert_eq!(
        std::fs::read_to_string(&dest).unwrap(),
        r#"{"access_token":"tok-a"}"#
    );
    assert!(!dest.symlink_metadata().unwrap().file_type().is_symlink());

    // Switching account updates the copy atomically.
    std::fs::write(&source, r#"{"access_token":"tok-b"}"#).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&acp_dir, &user_home),
        Ok(true)
    );
    assert_eq!(
        std::fs::read_to_string(&dest).unwrap(),
        r#"{"access_token":"tok-b"}"#
    );

    // Removing the system token clears the stale copy.
    std::fs::remove_file(&source).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&acp_dir, &user_home),
        Ok(true)
    );
    assert!(!dest.exists());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Re-sync writes a 0600 regular file and ignores a symlink planted at the old
        // predictable temp path; concurrent callers succeed without clobbering each other.
        let trap_target = dir.path().join("trap.txt");
        std::fs::write(&trap_target, "untouched").unwrap();
        let predictable = acp_dir.join(format!(
            ".antigravity-oauth-token.tmp.{}",
            std::process::id()
        ));
        std::os::unix::fs::symlink(&trap_target, &predictable).unwrap();
        std::fs::write(&source, r#"{"access_token":"tok-c"}"#).unwrap();

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let acp = acp_dir.clone();
                let home = user_home.clone();
                std::thread::spawn(move || sync_system_login_file_into_profile(&acp, &home))
            })
            .collect();
        for handle in handles {
            assert!(handle.join().unwrap().is_ok());
        }
        assert_eq!(std::fs::read_to_string(&trap_target).unwrap(), "untouched");
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            r#"{"access_token":"tok-c"}"#
        );
        let mode = std::fs::symlink_metadata(&dest)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        // Symlink at source is refused fail-closed and does not delete existing dest.
        std::fs::remove_file(&source).unwrap();
        std::os::unix::fs::symlink(&trap_target, &source).unwrap();
        assert_eq!(
            sync_system_login_file_into_profile(&acp_dir, &user_home),
            Err(SyncSystemLoginError::UnsafePath(LEGACY_OAUTH_TOKEN_FILE))
        );
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            r#"{"access_token":"tok-c"}"#
        );
    }
}

#[test]
fn unified_token_is_authoritative_removes_legacy_sibling_and_fails_closed_when_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let user_home = dir.path().join("user");
    let source_dir = user_home.join(".gemini").join("antigravity-cli");
    std::fs::create_dir_all(&source_dir).unwrap();
    let profile = dir.path().join("profile");
    let acp_dir = profile.join("antigravity-acp");
    std::fs::create_dir_all(&acp_dir).unwrap();

    let legacy_src = source_dir.join(LEGACY_OAUTH_TOKEN_FILE);
    let unified_src = source_dir.join(UNIFIED_OAUTH_TOKEN_FILE);
    let legacy_dst = acp_dir.join(LEGACY_OAUTH_TOKEN_FILE);
    let unified_dst = acp_dir.join(UNIFIED_OAUTH_TOKEN_FILE);

    // Start with legacy token only.
    std::fs::write(&legacy_src, r#"{"access_token":"old-acct"}"#).unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&acp_dir, &user_home),
        Ok(true)
    );
    assert!(legacy_dst.is_file());
    assert!(!unified_dst.exists());

    // Upgrade to agy 1.5.30+ unified token while legacy still exists: unified wins and legacy
    // sibling in profile is deleted so conflicting accounts can never coexist.
    std::fs::write(
        &unified_src,
        r#"{"auth_method":"oauth","token":"new-acct","unified":true}"#,
    )
    .unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&acp_dir, &user_home),
        Ok(true)
    );
    assert!(unified_dst.is_file());
    assert!(!legacy_dst.exists());

    // GOAT 1 adoption must recognize the unified token as already signed in and NEVER copy a
    // legacy token alongside it.
    let goat1_acp = user_home
        .join(".goat")
        .join("userdata")
        .join("providers")
        .join("antigravity")
        .join(instance_key("antigravity"))
        .join("antigravity-acp");
    std::fs::create_dir_all(&goat1_acp).unwrap();
    std::fs::write(
        goat1_acp.join(LEGACY_OAUTH_TOKEN_FILE),
        r#"{"access_token":"goat1-legacy"}"#,
    )
    .unwrap();
    assert_eq!(
        crate::agents::antigravity_goat1_sign_in::adopt(
            &acp_dir,
            &[user_home.join(".goat")],
            &instance_key("antigravity"),
        )
        .unwrap(),
        crate::agents::antigravity_goat1_sign_in::Adoption::AlreadySignedIn
    );
    assert!(unified_dst.is_file());
    assert!(!legacy_dst.exists());

    // Corrupt unified source fails closed without falling back to legacy.
    std::fs::write(&unified_src, "not-json").unwrap();
    assert_eq!(
        sync_system_login_file_into_profile(&acp_dir, &user_home),
        Err(SyncSystemLoginError::CorruptToken(UNIFIED_OAUTH_TOKEN_FILE))
    );
    assert!(unified_dst.is_file());
    assert!(!legacy_dst.exists());

    // Isolated logout removes both token filenames.
    std::fs::write(&legacy_dst, r#"{"access_token":"stray"}"#).unwrap();
    assert_eq!(clear_profile_sign_in_files(&profile), 2);
    assert!(!unified_dst.exists());
    assert!(!legacy_dst.exists());
}
