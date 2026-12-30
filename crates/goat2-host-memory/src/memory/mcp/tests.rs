use super::*;
use goat2_contracts::{MemorySearchResult, RunId, ThreadKind};
use std::fs;

fn make_caller(thread_id: &str, run_id: &str, kind: ThreadKind) -> Caller {
    Caller {
        thread_id: ThreadId::new(thread_id),
        run_id: RunId::new(run_id),
        process_generation: 1,
        kind,
    }
}

fn assert_denied(res: &SurfaceResult, label: &str) {
    match res {
        SurfaceResult::Error { error } => {
            assert_eq!(
                error.code,
                ErrorCode::PermissionDenied,
                "{label}: {error:?}"
            );
            assert_eq!(error.reason, "capability_denied", "{label}: {error:?}");
        }
        other => panic!("{label}: expected PermissionDenied, got {other:?}"),
    }
}

fn ok_value(res: SurfaceResult, label: &str) -> Value {
    match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{label}: expected ok, got {other:?}"),
    }
}

fn search_args(query: &str, scope: Option<MemoryScope>) -> MemorySearchArgs {
    MemorySearchArgs {
        query: query.into(),
        scope_environment_id: None,
        scope,
        project_key: None,
        thread_id: None,
        limit: Some(20),
    }
}

fn read_args(path: &str) -> MemoryReadArgs {
    MemoryReadArgs {
        path: path.into(),
        include_history: Some(false),
    }
}

fn edit_args(path: &str, content: &str) -> MemoryEditArgs {
    MemoryEditArgs {
        path: path.into(),
        content: content.into(),
        base_revision: None,
        allow_shrink: None,
        source_id: None,
        client_request_id: None,
    }
}

fn forget_args(path: Option<&str>, sentence: Option<&str>) -> MemoryForgetArgs {
    MemoryForgetArgs {
        memory_id: None,
        sentence: sentence.map(str::to_owned),
        source_id: None,
        path: path.map(str::to_owned),
        client_request_id: None,
    }
}

fn remember_args(
    text: &str,
    category: Option<goat2_contracts::MemoryCategory>,
) -> MemoryRememberArgs {
    MemoryRememberArgs {
        scope: MemoryScope::User,
        text: text.into(),
        memory_id: None,
        project_key: None,
        source_id: None,
        provenance: None,
        category,
        subject: None,
        entity_kind: None,
        due: None,
        status: None,
        client_request_id: None,
    }
}

async fn search_hits(
    svc: &MemoryService,
    caller: &Caller,
    query: &str,
    scope: Option<MemoryScope>,
    bot_scope: &BotMemoryScope,
) -> MemorySearchResult {
    let val = ok_value(
        handle_search_with_scope(svc, caller, search_args(query, scope), bot_scope).await,
        query,
    );
    serde_json::from_value(val).unwrap()
}

#[tokio::test]
async fn isolated_bot_blocks_every_shared_memory_mcp_op_and_cross_bot_access() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-iso", true, false).unwrap();

    let root = svc.memory_root();
    fs::create_dir_all(root.join("projects")).unwrap();
    fs::create_dir_all(root.join("bots/bot-alpha")).unwrap();
    fs::create_dir_all(root.join("bots/bot-beta")).unwrap();
    fs::write(root.join("USER.md"), "- Shared user secret omega_token.\n").unwrap();
    fs::write(
        root.join("MEMORY.md"),
        "- Shared global rule omega_token.\n",
    )
    .unwrap();
    fs::write(
        root.join("projects/alpha.md"),
        "## Current\n<!-- fact:alpha.secret observed:2026-12-01 src:user -->\n- Shared project omega_token.\n",
    )
    .unwrap();
    fs::write(
        root.join("bots/bot-alpha/MEMORY.md"),
        "## Current\n<!-- fact:alpha.bot observed:2026-12-01 src:user -->\n- Alpha bot own omega_token.\n",
    )
    .unwrap();
    fs::write(
        root.join("bots/bot-beta/MEMORY.md"),
        "## Current\n<!-- fact:beta.bot observed:2026-12-01 src:user -->\n- Beta bot secret omega_token.\n",
    )
    .unwrap();
    svc.rebuild_index().await.unwrap();

    let alpha_caller = make_caller("thr-bot-alpha", "run-a1", ThreadKind::Bot);
    let alpha_iso = BotMemoryScope::for_bot("bot-alpha", true);

    // 1. memory.search returns ONLY bots/bot-alpha/*.
    let parsed = search_hits(&svc, &alpha_caller, "omega_token", None, &alpha_iso).await;
    assert_eq!(parsed.hits.len(), 1);
    assert_eq!(parsed.hits[0].path, "bots/bot-alpha/MEMORY.md");

    // 2. memory.read refuses shared and other-bot paths, allows own.
    for path in [
        "USER.md",
        "MEMORY.md",
        "projects/alpha.md",
        "bots/bot-beta/MEMORY.md",
    ] {
        assert_denied(
            &handle_read_with_scope(&svc, &alpha_caller, read_args(path), &alpha_iso).await,
            path,
        );
    }
    assert!(matches!(
        handle_read_with_scope(
            &svc,
            &alpha_caller,
            read_args("bots/bot-alpha/MEMORY.md"),
            &alpha_iso
        )
        .await,
        SurfaceResult::Ok { .. }
    ));

    // 3. memory.edit refuses shared and other-bot paths, allows own.
    for path in ["MEMORY.md", "projects/alpha.md", "bots/bot-beta/MEMORY.md"] {
        assert_denied(
            &handle_edit_with_scope(
                &svc,
                &alpha_caller,
                edit_args(path, "# Hacked\n"),
                &alpha_iso,
            )
            .await,
            path,
        );
    }
    assert!(matches!(
        handle_edit_with_scope(
            &svc,
            &alpha_caller,
            edit_args(
                "bots/bot-alpha/routines/nightly.md",
                "## Current\n- Nightly routine.\n"
            ),
            &alpha_iso,
        )
        .await,
        SurfaceResult::Ok { .. }
    ));

    // 4. memory.remember refuses User & Project scopes, allows Thread scope.
    assert_denied(
        &handle_remember_with_scope(
            &svc,
            &alpha_caller,
            remember_args("Attempt shared user write", None),
            None,
            &alpha_iso,
        )
        .await,
        "remember user",
    );
    let mut proj_rem = remember_args("Attempt shared project write", None);
    proj_rem.scope = MemoryScope::Project;
    proj_rem.project_key = Some("alpha".into());
    assert_denied(
        &handle_remember_with_scope(&svc, &alpha_caller, proj_rem, None, &alpha_iso).await,
        "remember project",
    );
    let mut thread_rem = remember_args("Isolated thread-local omega_token note.", None);
    thread_rem.scope = MemoryScope::Thread;
    assert!(matches!(
        handle_remember_with_scope(&svc, &alpha_caller, thread_rem, None, &alpha_iso).await,
        SurfaceResult::Ok { .. }
    ));

    // 5. memory.source refuses shared & other-bot paths, allows own.
    for path in ["projects/alpha.md", "bots/bot-beta/MEMORY.md"] {
        assert_denied(
            &handle_source_with_scope(
                &svc,
                &alpha_caller,
                MemorySourceArgs { path: path.into() },
                &alpha_iso,
            )
            .await,
            path,
        );
    }
    assert!(matches!(
        handle_source_with_scope(
            &svc,
            &alpha_caller,
            MemorySourceArgs {
                path: "bots/bot-alpha/MEMORY.md".into()
            },
            &alpha_iso
        )
        .await,
        SurfaceResult::Ok { .. }
    ));

    // 6. memory.forget refuses unscoped, shared, and other-bot paths; allows own path.
    for (label, args) in [
        ("unscoped", forget_args(None, Some("omega_token"))),
        ("shared", forget_args(Some("projects/alpha.md"), None)),
        (
            "other bot",
            forget_args(Some("bots/bot-beta/MEMORY.md"), None),
        ),
    ] {
        assert_denied(
            &handle_forget_with_scope(&svc, &alpha_caller, args, &alpha_iso).await,
            label,
        );
    }
    assert!(matches!(
        handle_forget_with_scope(
            &svc,
            &alpha_caller,
            forget_args(Some("bots/bot-alpha/routines/nightly.md"), None),
            &alpha_iso
        )
        .await,
        SurfaceResult::Ok { .. }
    ));
    assert!(
        fs::read_to_string(root.join("projects/alpha.md"))
            .unwrap()
            .contains("Shared project omega_token")
    );

    // 7. Non-bot User thread cannot read/search private bots/<id>/*.
    let user_caller = make_caller("thr-user-1", "run-u1", ThreadKind::User);
    let user_scope = BotMemoryScope::default();
    assert_denied(
        &handle_read_with_scope(
            &svc,
            &user_caller,
            read_args("bots/bot-beta/MEMORY.md"),
            &user_scope,
        )
        .await,
        "user read private bot",
    );
    let user_parsed = search_hits(&svc, &user_caller, "omega_token", None, &user_scope).await;
    assert!(
        user_parsed
            .hits
            .iter()
            .all(|h| !h.path.starts_with("bots/"))
    );

    // 8. MCP handlers persist turn receipts to `.receipts/<slug>.json`.
    let reloaded = crate::memory::receipts::TurnMemoryReceiptStore::with_memory_root(
        svc.memory_root().to_path_buf(),
    );
    assert!(
        !reloaded
            .receipt_for_turn(&alpha_caller.thread_id, "run-a1")
            .unwrap()
            .entries
            .is_empty()
    );
}

#[tokio::test]
async fn memory_search_mcp_uses_v2_hybrid_search_with_2char_korean_and_zero_noise() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v2", true, false).unwrap();
    let root = svc.memory_root();
    fs::create_dir_all(root.join("people")).unwrap();
    fs::write(
        root.join("people/jun.md"),
        "---\nid: 01JE9MCPV20000000000000001\nkind: people\n---\n\n## Current\n<!-- fact:people.jun observed:2026-12-01 src:user -->\n- 병준은 서울 타임존에서 작업한다.\n",
    )
    .unwrap();
    svc.rebuild_index().await.unwrap();

    let caller = make_caller("thr-v2-search", "run-v2", ThreadKind::User);
    let scope = BotMemoryScope::default();
    let ko = search_hits(&svc, &caller, "병준님", None, &scope).await;
    assert_eq!(ko.hits.len(), 1);
    assert_eq!(ko.hits[0].path, "people/jun.md");

    let filler = search_hits(&svc, &caller, "hi ok", None, &scope).await;
    assert!(filler.hits.is_empty());
}

#[tokio::test]
async fn isolated_bot_status_redacts_pending_l1_and_unscoped_bot_forget_preserves_other_bots() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-iso-status", true, false).unwrap();

    let shard_dir = svc.memory_root().join("episodic/2026-12-02");
    fs::create_dir_all(&shard_dir).unwrap();
    fs::write(
        shard_dir.join("dev-iso-status.md"),
        "# Episodic Log — 2026-12-02 (device: dev-iso-status)\n\n## 10:00 UTC · thread:t1 · project:goat2\n<!-- e:01JE9ISOSTATUS000000000001 src:user observed:2026-12-02 scope:shared -->\n- Always rotate SECRET_SHARED_RULE_999 before release.\n",
    )
    .unwrap();
    svc.run_transactional_dream_now(crate::memory::dream::TransactionalDreamOptions {
        force: true,
        model_policy: Some(crate::memory::dream::DreamModelPolicy::DeterministicOnly),
        require_l1_approval: true,
        episodic_retention: goat2_contracts::MemoryEpisodicRetention::Never,
        ..Default::default()
    })
    .await
    .unwrap();
    assert!(svc.pending_l1_approval().unwrap().is_some());

    let user_caller = make_caller("thr-user", "run-u", ThreadKind::User);
    let user_val = ok_value(
        handle_status_with_scope(&svc, &user_caller, &BotMemoryScope::default()).await,
        "user status",
    );
    assert!(user_val.get("pendingL1Approval").is_some());
    assert!(!user_val["memoryRootPath"].as_str().unwrap_or("").is_empty());

    let bot_caller = make_caller("thr-bot-iso", "run-b", ThreadKind::Bot);
    let iso_val = ok_value(
        handle_status_with_scope(
            &svc,
            &bot_caller,
            &BotMemoryScope::for_bot("bot-alpha", true),
        )
        .await,
        "iso status",
    );
    assert!(iso_val.get("pendingL1Approval").is_none());
    assert!(
        iso_val.get("memoryRootPath").is_none() || iso_val["memoryRootPath"].as_str() == Some("")
    );

    let alpha_path = svc.memory_root().join("bots/bot-alpha/MEMORY.md");
    let beta_path = svc.memory_root().join("bots/bot-beta/MEMORY.md");
    fs::create_dir_all(alpha_path.parent().unwrap()).unwrap();
    fs::create_dir_all(beta_path.parent().unwrap()).unwrap();
    fs::write(
        &alpha_path,
        "- Shared phrase ALPHA_BETA_PHRASE_77.\n- Keep alpha.\n",
    )
    .unwrap();
    fs::write(
        &beta_path,
        "- Shared phrase ALPHA_BETA_PHRASE_77.\n- Keep beta.\n",
    )
    .unwrap();

    let shared_alpha = BotMemoryScope::for_bot("bot-alpha", false);
    assert_denied(
        &handle_forget_with_scope(
            &svc,
            &bot_caller,
            forget_args(None, Some("ALPHA_BETA_PHRASE_77")),
            &shared_alpha,
        )
        .await,
        "unscoped bot forget",
    );
    ok_value(
        handle_forget_with_scope(
            &svc,
            &bot_caller,
            forget_args(
                Some("bots/bot-alpha/MEMORY.md"),
                Some("ALPHA_BETA_PHRASE_77"),
            ),
            &shared_alpha,
        )
        .await,
        "scoped bot forget",
    );
    assert!(
        fs::read_to_string(&beta_path)
            .unwrap()
            .contains("ALPHA_BETA_PHRASE_77")
    );
    assert!(
        !fs::read_to_string(&alpha_path)
            .unwrap()
            .contains("ALPHA_BETA_PHRASE_77")
    );

    // Ordinary user unscoped forget retains global bot purge matching replicated Forget op.
    ok_value(
        handle_forget_with_scope(
            &svc,
            &user_caller,
            forget_args(None, Some("ALPHA_BETA_PHRASE_77")),
            &BotMemoryScope::default(),
        )
        .await,
        "user global forget",
    );
    assert!(
        !fs::read_to_string(&beta_path)
            .unwrap()
            .contains("ALPHA_BETA_PHRASE_77")
    );
}

#[tokio::test]
async fn v3_remember_files_taxonomy_facts_for_a_regular_thread() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v3", true, false).unwrap();
    let caller = make_caller("thr-user-1", "run-1", ThreadKind::User);
    let scope = BotMemoryScope::default();

    let entity = ok_value(
        handle_remember_with_scope(
            &svc,
            &caller,
            remember_args("Dana Kim is my thesis advisor.", None),
            None,
            &scope,
        )
        .await,
        "entity",
    );
    assert_eq!(entity["path"], "entities/dana-kim.md");
    assert_eq!(entity["category"], "entity");

    let mut task = remember_args(
        "Submit the grant report",
        Some(goat2_contracts::MemoryCategory::Task),
    );
    task.due = Some("2026-12-20".into());
    let task = ok_value(
        handle_remember_with_scope(&svc, &caller, task, None, &scope).await,
        "task",
    );
    assert_eq!(task["path"], "tasks/open.md");
    assert!(
        fs::read_to_string(svc.memory_root().join("tasks/open.md"))
            .unwrap()
            .contains("- [ ] Submit the grant report (due 2026-12-20)")
    );

    let rule = ok_value(
        handle_remember_with_scope(
            &svc,
            &caller,
            remember_args("Prefer concise status summaries.", None),
            None,
            &scope,
        )
        .await,
        "rule",
    );
    assert_eq!(rule["path"], "MEMORY.md");
    assert_eq!(rule["category"], "rules");

    let again = ok_value(
        handle_remember_with_scope(
            &svc,
            &caller,
            remember_args("dana kim is my thesis advisor", None),
            None,
            &scope,
        )
        .await,
        "dedup",
    );
    assert_eq!(again["memoryId"], entity["memoryId"]);
}

#[tokio::test]
async fn v3_isolated_bot_files_only_into_its_own_taxonomy_folders() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v3b", true, false).unwrap();
    let caller = make_caller("thr-bot-alpha", "run-a1", ThreadKind::Bot);
    let isolated = BotMemoryScope::for_bot("bot-alpha", true);

    let filed = ok_value(
        handle_remember_with_scope(
            &svc,
            &caller,
            remember_args(
                "Dana Kim is my thesis advisor.",
                Some(goat2_contracts::MemoryCategory::Entity),
            ),
            None,
            &isolated,
        )
        .await,
        "bot entity",
    );
    assert_eq!(filed["path"], "bots/bot-alpha/entities/dana-kim.md");
    assert!(
        !svc.memory_root().join("entities").exists()
            && !svc.memory_root().join("TAXONOMY.md").exists()
    );

    for (label, cat) in [
        ("no category", None),
        ("rules", Some(goat2_contracts::MemoryCategory::Rules)),
    ] {
        assert_denied(
            &handle_remember_with_scope(
                &svc,
                &caller,
                remember_args("Dana Kim is my thesis advisor.", cat),
                None,
                &isolated,
            )
            .await,
            label,
        );
    }
    let shared = ok_value(
        handle_remember_with_scope(
            &svc,
            &make_caller("thr-bot-beta", "run-b1", ThreadKind::Bot),
            remember_args("Hanbit University is where I study design.", None),
            None,
            &BotMemoryScope::for_bot("bot-beta", false),
        )
        .await,
        "shared bot",
    );
    assert_eq!(shared["path"], "entities/hanbit-university.md");
}

#[cfg(unix)]
#[tokio::test]
async fn v3_external_folder_joins_search_read_and_forget_without_touching_files() {
    let dir = tempfile::tempdir().unwrap();
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v3e", true, false).unwrap();
    let vault_base = tempfile::Builder::new()
        .prefix("memv3-vault-")
        .tempdir()
        .unwrap();
    let vault = vault_base.path().join("notes");
    fs::create_dir_all(&vault).unwrap();
    fs::write(
        vault.join("travel.md"),
        "# Travel\n\nPassport renewal needs two photos.\n",
    )
    .unwrap();

    let added = svc
        .external_source_add(vault.to_string_lossy().into_owned(), Some("Notes".into()))
        .await
        .unwrap();
    assert_eq!(added.sources.len(), 1);
    let src = &added.sources[0];
    assert_eq!(src.file_count, 1);
    let ext_path = format!("external/{}/travel.md", src.id);

    let caller = make_caller("thr-user-2", "run-2", ThreadKind::User);
    let scope = BotMemoryScope::default();
    let parsed = search_hits(&svc, &caller, "passport renewal photos", None, &scope).await;
    let hit = parsed.hits.iter().find(|h| h.path == ext_path).unwrap();
    assert_eq!(hit.external_source.as_ref().unwrap().label, "Notes");

    let proj = search_hits(
        &svc,
        &caller,
        "passport renewal photos",
        Some(MemoryScope::Project),
        &scope,
    )
    .await;
    assert!(proj.hits.iter().all(|h| !h.path.starts_with("external/")));

    let bot_caller = make_caller("thr-bot-alpha", "run-a2", ThreadKind::Bot);
    let isolated = BotMemoryScope::for_bot("bot-alpha", true);
    let bot_res = search_hits(
        &svc,
        &bot_caller,
        "passport renewal photos",
        None,
        &isolated,
    )
    .await;
    assert!(
        bot_res
            .hits
            .iter()
            .all(|h| !h.path.starts_with("external/"))
    );
    assert_denied(
        &handle_read_with_scope(&svc, &bot_caller, read_args(&ext_path), &isolated).await,
        "isolated bot read",
    );

    let doc = ok_value(
        handle_read_with_scope(&svc, &caller, read_args(&ext_path), &scope).await,
        "read external",
    );
    assert_eq!(doc["kind"], "external");
    assert!(doc["content"].as_str().unwrap().contains("two photos"));

    let forgot = ok_value(
        handle_forget_with_scope(&svc, &caller, forget_args(Some(&ext_path), None), &scope).await,
        "forget external",
    );
    assert_eq!(forgot["externalUntouched"][0], ext_path.as_str());
    assert!(vault.join("travel.md").exists());
    let after = search_hits(&svc, &caller, "passport renewal photos", None, &scope).await;
    assert!(after.hits.iter().all(|h| h.path != ext_path));

    assert!(
        svc.external_source_remove(src.id.clone())
            .await
            .unwrap()
            .sources
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(vault.join("travel.md")).unwrap(),
        "# Travel\n\nPassport renewal needs two photos.\n"
    );
}

#[test]
fn derive_project_key_disambiguates_colliding_cwd_basenames() {
    let tid = ThreadId::new("thr-proj-key");
    let key = |p: &str| derive_project_key(None, Some(p), &tid);

    let (ka, kb) = (key("/repos/team-a/foo bar"), key("/repos/team-b/foo-bar"));
    assert_ne!(ka, kb);
    assert!(ka.starts_with("local-foo-bar-") && kb.starts_with("local-foo-bar-"));

    let base = key("/repos/team-a/app");
    assert_eq!(base, key("/repos/team-a/app/"));
    assert_eq!(base, key("/repos/team-a/./app/sub/.."));
    assert!(base.starts_with("local-app-"));

    let dir = tempfile::tempdir().unwrap();
    let (dir_a, dir_b) = (
        dir.path().join("team-a/shared-repo"),
        dir.path().join("team-b/shared-repo"),
    );
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let (real_a, real_b) = (key(dir_a.to_str().unwrap()), key(dir_b.to_str().unwrap()));
    assert_ne!(real_a, real_b);
    assert!(real_a.starts_with("local-shared-repo-"));

    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;
        let alias = dir.path().join("alias-link");
        std::os::unix::fs::symlink(&dir_a, &alias).unwrap();
        assert_eq!(real_a, key(alias.to_str().unwrap()));

        let (bs, nested) = (dir.path().join(r"a\b"), dir.path().join("a/b"));
        fs::create_dir_all(&bs).unwrap();
        fs::create_dir_all(&nested).unwrap();
        assert_ne!(key(bs.to_str().unwrap()), key(nested.to_str().unwrap()));

        let (plain_ws, trail_ws) = (dir.path().join("ws-space"), dir.path().join("ws-space "));
        fs::create_dir_all(&plain_ws).unwrap();
        fs::create_dir_all(&trail_ws).unwrap();
        assert_ne!(
            key(plain_ws.to_str().unwrap()),
            key(trail_ws.to_str().unwrap())
        );

        let (nu_a, nu_b) = (
            dir.path().join(OsStr::from_bytes(b"target-\x80")),
            dir.path().join(OsStr::from_bytes(b"target-\x81")),
        );
        match fs::create_dir(&nu_a) {
            // APFS rejects non-UTF-8 filenames with EILSEQ before a symlink can target them.
            #[cfg(target_os = "macos")]
            Err(e) if e.raw_os_error() == Some(92) => {
                assert_ne!(
                    lossless_canonical_path_bytes(&nu_a),
                    lossless_canonical_path_bytes(&nu_b)
                );
            }
            Err(e) => panic!("create non-UTF-8 directory: {e}"),
            Ok(()) => {
                fs::create_dir(&nu_b).unwrap();
                let linked_key = |name: &str, target: &std::path::Path| {
                    let link = dir.path().join(name);
                    std::os::unix::fs::symlink(target, &link).unwrap();
                    key(link.to_str().unwrap())
                };
                assert_ne!(
                    linked_key("utf8-link-a", &nu_a),
                    linked_key("utf8-link-b", &nu_b)
                );
            }
        }
    }

    assert_eq!(
        derive_project_key(Some("My_Project-1"), Some("/repos/team-a/foo"), &tid),
        "my_project-1"
    );

    let long_name = "a".repeat(120);
    let (long_a, long_b) = (
        key(&format!("/repos/one/{long_name}")),
        key(&format!("/repos/two/{long_name}")),
    );
    assert_ne!(long_a, long_b);
    assert!(long_a.len() <= 128);
    assert_eq!(goat2_memory::paths::sanitize_slug(&long_a), long_a);
    assert_ne!(
        goat2_memory::paths::sanitize_slug(&long_a),
        goat2_memory::paths::sanitize_slug(&long_b)
    );

    assert_eq!(key(r"\\?\C:\Repos\Team-A\App\"), key("c:/Repos/Team-A/App"));
    assert_eq!(
        key(r"\\?\UNC\server\share\App"),
        key(r"\\server\share\App\")
    );
    let (root_k, drive_k) = (key("/"), key(r"C:\"));
    assert!(root_k.starts_with("local-workspace-") && drive_k.starts_with("local-workspace-"));
    assert_ne!(root_k, drive_k);
}
