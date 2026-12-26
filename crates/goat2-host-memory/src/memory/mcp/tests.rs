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
                "{label}: expected PermissionDenied, got {error:?}"
            );
            assert_eq!(
                error.reason, "capability_denied",
                "{label}: expected capability_denied, got {error:?}"
            );
        }
        other => panic!("{label}: expected PermissionDenied error, got {other:?}"),
    }
}

#[tokio::test]
async fn isolated_bot_blocks_every_shared_memory_mcp_op_and_cross_bot_access() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-iso", true, false)
        .expect("open service");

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
    let alpha_isolated = BotMemoryScope::for_bot("bot-alpha", true);

    // 1. memory.search returns ONLY bots/bot-alpha/* (zero shared, zero bot-beta).
    let search_res = handle_search_with_scope(
        &svc,
        &alpha_caller,
        MemorySearchArgs {
            query: "omega_token".into(),
            scope_environment_id: None,
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(20),
        },
        &alpha_isolated,
    )
    .await;
    let SurfaceResult::Ok { value, .. } = search_res else {
        panic!("expected ok search result, got {search_res:?}");
    };
    let parsed: MemorySearchResult = serde_json::from_value(value).unwrap();
    assert_eq!(parsed.hits.len(), 1);
    assert_eq!(parsed.hits[0].path, "bots/bot-alpha/MEMORY.md");

    // 2. memory.read refuses shared paths and other bots, allows own bot path.
    for forbidden in [
        "USER.md",
        "MEMORY.md",
        "projects/alpha.md",
        "bots/bot-beta/MEMORY.md",
    ] {
        let r = handle_read_with_scope(
            &svc,
            &alpha_caller,
            MemoryReadArgs {
                path: forbidden.into(),
                include_history: Some(false),
            },
            &alpha_isolated,
        )
        .await;
        assert_denied(&r, &format!("read {forbidden}"));
    }
    let own_read = handle_read_with_scope(
        &svc,
        &alpha_caller,
        MemoryReadArgs {
            path: "bots/bot-alpha/MEMORY.md".into(),
            include_history: Some(false),
        },
        &alpha_isolated,
    )
    .await;
    assert!(matches!(own_read, SurfaceResult::Ok { .. }));

    // 3. memory.edit refuses shared paths and other bots, allows own bot path.
    for forbidden in ["MEMORY.md", "projects/alpha.md", "bots/bot-beta/MEMORY.md"] {
        let e = handle_edit_with_scope(
            &svc,
            &alpha_caller,
            MemoryEditArgs {
                path: forbidden.into(),
                content: "# Hacked\n".into(),
                base_revision: None,
                allow_shrink: None,
                source_id: None,
                client_request_id: None,
            },
            &alpha_isolated,
        )
        .await;
        assert_denied(&e, &format!("edit {forbidden}"));
    }
    let own_edit = handle_edit_with_scope(
        &svc,
        &alpha_caller,
        MemoryEditArgs {
            path: "bots/bot-alpha/routines/nightly.md".into(),
            content: "## Current\n- Nightly routine.\n".into(),
            base_revision: None,
            allow_shrink: None,
            source_id: None,
            client_request_id: None,
        },
        &alpha_isolated,
    )
    .await;
    assert!(matches!(own_edit, SurfaceResult::Ok { .. }));

    // 4. memory.remember refuses shared User and Project scopes, allows Thread scope.
    let rem_user = handle_remember_with_scope(
        &svc,
        &alpha_caller,
        MemoryRememberArgs {
            scope: MemoryScope::User,
            text: "Attempt shared user write".into(),
            memory_id: None,
            project_key: None,
            source_id: None,
            provenance: None,
            client_request_id: None,
            category: None,
            subject: None,
            entity_kind: None,
            due: None,
            status: None,
        },
        None,
        &alpha_isolated,
    )
    .await;
    assert_denied(&rem_user, "remember user");

    let rem_proj = handle_remember_with_scope(
        &svc,
        &alpha_caller,
        MemoryRememberArgs {
            scope: MemoryScope::Project,
            text: "Attempt shared project write".into(),
            memory_id: None,
            project_key: Some("alpha".into()),
            source_id: None,
            provenance: None,
            client_request_id: None,
            category: None,
            subject: None,
            entity_kind: None,
            due: None,
            status: None,
        },
        None,
        &alpha_isolated,
    )
    .await;
    assert_denied(&rem_proj, "remember project");

    let rem_thread = handle_remember_with_scope(
        &svc,
        &alpha_caller,
        MemoryRememberArgs {
            scope: MemoryScope::Thread,
            text: "Isolated thread-local omega_token note.".into(),
            memory_id: None,
            project_key: None,
            source_id: None,
            provenance: None,
            client_request_id: None,
            category: None,
            subject: None,
            entity_kind: None,
            due: None,
            status: None,
        },
        None,
        &alpha_isolated,
    )
    .await;
    assert!(
        matches!(rem_thread, SurfaceResult::Ok { .. }),
        "thread-scope remember from an isolated bot: {rem_thread:?}"
    );

    // 5. memory.source refuses shared paths and other bots, allows own bot path.
    assert_denied(
        &handle_source_with_scope(
            &svc,
            &alpha_caller,
            MemorySourceArgs {
                path: "projects/alpha.md".into(),
            },
            &alpha_isolated,
        )
        .await,
        "source shared",
    );
    assert_denied(
        &handle_source_with_scope(
            &svc,
            &alpha_caller,
            MemorySourceArgs {
                path: "bots/bot-beta/MEMORY.md".into(),
            },
            &alpha_isolated,
        )
        .await,
        "source other bot",
    );
    assert!(matches!(
        handle_source_with_scope(
            &svc,
            &alpha_caller,
            MemorySourceArgs {
                path: "bots/bot-alpha/MEMORY.md".into(),
            },
            &alpha_isolated,
        )
        .await,
        SurfaceResult::Ok { .. }
    ));

    // 6. memory.forget refuses unscoped forget, shared paths, and other bots; allows own path.
    assert_denied(
        &handle_forget_with_scope(
            &svc,
            &alpha_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("omega_token".into()),
                source_id: None,
                path: None,
                client_request_id: None,
            },
            &alpha_isolated,
        )
        .await,
        "unscoped forget",
    );
    assert_denied(
        &handle_forget_with_scope(
            &svc,
            &alpha_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some("projects/alpha.md".into()),
                client_request_id: None,
            },
            &alpha_isolated,
        )
        .await,
        "forget shared path",
    );
    assert_denied(
        &handle_forget_with_scope(
            &svc,
            &alpha_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some("bots/bot-beta/MEMORY.md".into()),
                client_request_id: None,
            },
            &alpha_isolated,
        )
        .await,
        "forget other bot path",
    );
    assert!(matches!(
        handle_forget_with_scope(
            &svc,
            &alpha_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some("bots/bot-alpha/routines/nightly.md".into()),
                client_request_id: None,
            },
            &alpha_isolated,
        )
        .await,
        SurfaceResult::Ok { .. }
    ));
    // Shared files must remain completely untouched!
    assert!(
        fs::read_to_string(root.join("projects/alpha.md"))
            .unwrap()
            .contains("Shared project omega_token")
    );

    // 7. Non-bot User thread also cannot read/search/edit/forget private bots/<id>/*.
    let user_caller = make_caller("thr-user-1", "run-u1", ThreadKind::User);
    let user_scope = BotMemoryScope::default();
    assert_denied(
        &handle_read_with_scope(
            &svc,
            &user_caller,
            MemoryReadArgs {
                path: "bots/bot-beta/MEMORY.md".into(),
                include_history: Some(false),
            },
            &user_scope,
        )
        .await,
        "user read private bot",
    );
    let user_search = handle_search_with_scope(
        &svc,
        &user_caller,
        MemorySearchArgs {
            query: "omega_token".into(),
            scope_environment_id: None,
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(20),
        },
        &user_scope,
    )
    .await;
    let SurfaceResult::Ok {
        value: user_val, ..
    } = user_search
    else {
        panic!("expected ok user search");
    };
    let user_parsed: MemorySearchResult = serde_json::from_value(user_val).unwrap();
    assert!(
        user_parsed
            .hits
            .iter()
            .all(|h| !h.path.starts_with("bots/")),
        "user search must never leak private bots/* files: {:?}",
        user_parsed.hits
    );

    // 8. MCP handlers automatically persisted turn receipts to `.receipts/<slug>.json`.
    let reloaded = crate::memory::receipts::TurnMemoryReceiptStore::with_memory_root(
        svc.memory_root().to_path_buf(),
    );
    let alpha_receipt = reloaded
        .receipt_for_turn(&alpha_caller.thread_id, "run-a1")
        .expect("persisted receipt reloaded from disk");
    assert!(!alpha_receipt.entries.is_empty());
}

#[tokio::test]
async fn memory_search_mcp_uses_v2_hybrid_search_with_2char_korean_and_zero_noise() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc =
        MemoryService::open(dir.path().to_path_buf(), "dev-v2", true, false).expect("open service");

    let root = svc.memory_root();
    fs::create_dir_all(root.join("people")).unwrap();
    fs::write(
        root.join("people/jun.md"),
        "---\nid: 01JE9MCPV20000000000000001\nkind: people\n---\n\n## Current\n<!-- fact:people.jun observed:2026-12-01 src:user -->\n- 병준은 서울 타임존에서 작업한다.\n",
    )
    .unwrap();
    svc.rebuild_index().await.unwrap();

    let caller = make_caller("thr-v2-search", "run-v2", ThreadKind::User);

    // 2-char Korean name with particle hits via Memory v2 hybrid search.
    let ko_res = handle_search(
        &svc,
        &caller,
        MemorySearchArgs {
            query: "병준님".into(),
            scope_environment_id: None,
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(5),
        },
    )
    .await;
    let SurfaceResult::Ok { value, .. } = ko_res else {
        panic!("expected ok ko search, got {ko_res:?}");
    };
    let parsed: MemorySearchResult = serde_json::from_value(value).unwrap();
    assert_eq!(parsed.hits.len(), 1);
    assert_eq!(parsed.hits[0].path, "people/jun.md");

    // Stopword-only filler query produces 0 hits under Memory v2 zero-noise gate.
    let filler = handle_search(
        &svc,
        &caller,
        MemorySearchArgs {
            query: "hi ok".into(),
            scope_environment_id: None,
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(5),
        },
    )
    .await;
    let SurfaceResult::Ok {
        value: filler_val, ..
    } = filler
    else {
        panic!("expected ok filler search");
    };
    let filler_parsed: MemorySearchResult = serde_json::from_value(filler_val).unwrap();
    assert!(filler_parsed.hits.is_empty());
}

#[tokio::test]
async fn isolated_bot_status_redacts_pending_l1_and_unscoped_bot_forget_preserves_other_bots() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-iso-status", true, false)
        .expect("open service");

    // Stage a pending MEMORY.md approval containing sensitive global rules.
    let shard_dir = svc.memory_root().join("episodic/2026-12-02");
    fs::create_dir_all(&shard_dir).unwrap();
    fs::write(
        shard_dir.join("dev-iso-status.md"),
        "# Episodic Log — 2026-12-02 (device: dev-iso-status)\n\n## 10:00 UTC · thread:t1 · project:goat2\n<!-- e:01JE9ISOSTATUS000000000001 src:user observed:2026-12-02 scope:shared -->\n- Always rotate SECRET_SHARED_RULE_999 before release.\n",
    )
    .unwrap();
    let _ = svc
        .run_transactional_dream_now(crate::memory::dream::TransactionalDreamOptions {
            force: true,
            model_policy: Some(crate::memory::dream::DreamModelPolicy::DeterministicOnly),
            require_l1_approval: true,
            episodic_retention: goat2_contracts::MemoryEpisodicRetention::Never,
            ..crate::memory::dream::TransactionalDreamOptions::default()
        })
        .await
        .expect("stage pending l1");
    assert!(svc.pending_l1_approval().unwrap().is_some());

    // 1. Non-isolated caller sees pendingL1Approval in memory.status.
    let user_caller = make_caller("thr-user", "run-u", ThreadKind::User);
    let user_status =
        handle_status_with_scope(&svc, &user_caller, &BotMemoryScope::default()).await;
    let SurfaceResult::Ok {
        value: user_val, ..
    } = user_status
    else {
        panic!("expected ok user status");
    };
    assert!(user_val.get("pendingL1Approval").is_some());
    assert!(!user_val["memoryRootPath"].as_str().unwrap_or("").is_empty());

    // 2. Isolated bot caller (exclude_shared_memory=true) NEVER sees pendingL1Approval or
    //    memoryRootPath in memory.status.
    let bot_caller = make_caller("thr-bot-iso", "run-b", ThreadKind::Bot);
    let iso_scope = BotMemoryScope::for_bot("bot-alpha", true);
    let iso_status = handle_status_with_scope(&svc, &bot_caller, &iso_scope).await;
    let SurfaceResult::Ok { value: iso_val, .. } = iso_status else {
        panic!("expected ok isolated bot status");
    };
    assert!(
        iso_val.get("pendingL1Approval").is_none(),
        "isolated bot memory.status must not leak pendingL1Approval: {iso_val}"
    );
    assert!(
        iso_val.get("memoryRootPath").is_none() || iso_val["memoryRootPath"].as_str() == Some(""),
        "isolated bot memory.status must not leak memoryRootPath: {iso_val}"
    );

    // 3. Non-isolated bot-alpha calling unscoped memory.forget {sentence} is refused so it
    //    cannot emit a global tombstone that scrubs bot-beta locally OR on Pen 2 peers;
    //    explicitly scoping path to bots/bot-alpha/MEMORY.md succeeds and leaves bot-beta intact.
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

    let shared_alpha_scope = BotMemoryScope::for_bot("bot-alpha", false);
    let unscoped_forget = handle_forget_with_scope(
        &svc,
        &bot_caller,
        MemoryForgetArgs {
            memory_id: None,
            sentence: Some("ALPHA_BETA_PHRASE_77".into()),
            source_id: None,
            path: None,
            client_request_id: None,
        },
        &shared_alpha_scope,
    )
    .await;
    assert!(
        matches!(
            unscoped_forget,
            SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
        ),
        "unscoped bot forget must be refused to prevent cross-bot tombstone replication: {unscoped_forget:?}"
    );

    let scoped_forget = handle_forget_with_scope(
        &svc,
        &bot_caller,
        MemoryForgetArgs {
            memory_id: None,
            sentence: Some("ALPHA_BETA_PHRASE_77".into()),
            source_id: None,
            path: Some("bots/bot-alpha/MEMORY.md".into()),
            client_request_id: None,
        },
        &shared_alpha_scope,
    )
    .await;
    assert!(matches!(scoped_forget, SurfaceResult::Ok { .. }));
    let beta_after = fs::read_to_string(&beta_path).unwrap();
    assert!(
        beta_after.contains("ALPHA_BETA_PHRASE_77"),
        "bot-alpha path-scoped forget must never mutate bots/bot-beta/*: {beta_after}"
    );
    let alpha_after = fs::read_to_string(&alpha_path).unwrap();
    assert!(
        !alpha_after.contains("ALPHA_BETA_PHRASE_77"),
        "bot-alpha's own file should be scrubbed: {alpha_after}"
    );

    // A non-bot caller retains the base's global bot purge locally. Before this regression
    // check, local None scope preserved this line while the emitted Forget op removed it on
    // peers, leaving the stores permanently divergent.
    let user_forget = handle_forget_with_scope(
        &svc,
        &user_caller,
        MemoryForgetArgs {
            memory_id: None,
            sentence: Some("ALPHA_BETA_PHRASE_77".into()),
            source_id: None,
            path: None,
            client_request_id: None,
        },
        &BotMemoryScope::default(),
    )
    .await;
    assert!(matches!(user_forget, SurfaceResult::Ok { .. }));
    let beta_after_user = fs::read_to_string(&beta_path).unwrap();
    assert!(
        !beta_after_user.contains("ALPHA_BETA_PHRASE_77"),
        "ordinary-user forget must use the same bot scope as its replicated op: {beta_after_user}"
    );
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

fn ok_value(res: SurfaceResult, label: &str) -> Value {
    match res {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("{label}: expected ok, got {other:?}"),
    }
}

#[cfg(unix)]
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

#[tokio::test]
async fn v3_remember_files_taxonomy_facts_for_a_regular_thread() {
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v3", true, false).expect("open");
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
    let page = fs::read_to_string(svc.memory_root().join("tasks/open.md")).unwrap();
    assert!(
        page.contains("- [ ] Submit the grant report (due 2026-12-20)"),
        "{page}"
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
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v3b", true, false).expect("open");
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
        !svc.memory_root().join("entities").exists(),
        "nothing shared written"
    );
    assert!(
        !svc.memory_root().join("TAXONOMY.md").exists(),
        "no shared filing guide"
    );

    for (label, category) in [
        ("no category", None),
        ("rules", Some(goat2_contracts::MemoryCategory::Rules)),
    ] {
        let res = handle_remember_with_scope(
            &svc,
            &caller,
            remember_args("Dana Kim is my thesis advisor.", category),
            None,
            &isolated,
        )
        .await;
        assert_denied(&res, label);
    }
    // A non-isolated bot writes the shared folders like a regular thread.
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
    let dir = tempfile::tempdir().expect("tempdir");
    let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v3e", true, false).expect("open");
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
        .expect("add");
    assert_eq!(added.sources.len(), 1);
    let src = &added.sources[0];
    assert_eq!(src.file_count, 1);
    let ext_path = format!("external/{}/travel.md", src.id);

    let caller = make_caller("thr-user-2", "run-2", ThreadKind::User);
    let scope = BotMemoryScope::default();
    let parsed: MemorySearchResult = serde_json::from_value(ok_value(
        handle_search_with_scope(
            &svc,
            &caller,
            search_args("passport renewal photos", None),
            &scope,
        )
        .await,
        "search",
    ))
    .unwrap();
    let hit = parsed
        .hits
        .iter()
        .find(|h| h.path == ext_path)
        .expect("external hit");
    assert_eq!(hit.external_source.as_ref().unwrap().label, "Notes");

    let project_scoped: MemorySearchResult = serde_json::from_value(ok_value(
        handle_search_with_scope(
            &svc,
            &caller,
            search_args("passport renewal photos", Some(MemoryScope::Project)),
            &scope,
        )
        .await,
        "project search",
    ))
    .unwrap();
    assert!(
        project_scoped
            .hits
            .iter()
            .all(|h| !h.path.starts_with("external/"))
    );

    let bot_caller = make_caller("thr-bot-alpha", "run-a2", ThreadKind::Bot);
    let isolated = BotMemoryScope::for_bot("bot-alpha", true);
    let bot_search: MemorySearchResult = serde_json::from_value(ok_value(
        handle_search_with_scope(
            &svc,
            &bot_caller,
            search_args("passport renewal photos", None),
            &isolated,
        )
        .await,
        "bot search",
    ))
    .unwrap();
    assert!(
        bot_search
            .hits
            .iter()
            .all(|h| !h.path.starts_with("external/")),
        "{bot_search:?}"
    );
    assert_denied(
        &handle_read_with_scope(
            &svc,
            &bot_caller,
            MemoryReadArgs {
                path: ext_path.clone(),
                include_history: None,
            },
            &isolated,
        )
        .await,
        "isolated bot reads external",
    );

    let doc = ok_value(
        handle_read_with_scope(
            &svc,
            &caller,
            MemoryReadArgs {
                path: ext_path.clone(),
                include_history: None,
            },
            &scope,
        )
        .await,
        "read external",
    );
    assert_eq!(doc["kind"], "external");
    assert!(doc["content"].as_str().unwrap().contains("two photos"));

    let forgot = ok_value(
        handle_forget_with_scope(
            &svc,
            &caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some(ext_path.clone()),
                client_request_id: None,
            },
            &scope,
        )
        .await,
        "forget external",
    );
    assert_eq!(forgot["externalUntouched"][0], ext_path.as_str());
    assert!(
        vault.join("travel.md").exists(),
        "the file on disk is untouched"
    );
    let after: MemorySearchResult = serde_json::from_value(ok_value(
        handle_search_with_scope(
            &svc,
            &caller,
            search_args("passport renewal photos", None),
            &scope,
        )
        .await,
        "search after forget",
    ))
    .unwrap();
    assert!(after.hits.iter().all(|h| h.path != ext_path));

    let removed = svc
        .external_source_remove(src.id.clone())
        .await
        .expect("remove");
    assert!(removed.sources.is_empty());
    assert_eq!(
        fs::read_to_string(vault.join("travel.md")).unwrap(),
        "# Travel\n\nPassport renewal needs two photos.\n"
    );
}

#[test]
fn derive_project_key_disambiguates_colliding_cwd_basenames() {
    let tid = ThreadId::new("thr-proj-key");

    // Distinct directories whose basenames normalize identically MUST NOT collide.
    let key_a = derive_project_key(None, Some("/repos/team-a/foo bar"), &tid);
    let key_b = derive_project_key(None, Some("/repos/team-b/foo-bar"), &tid);
    assert_ne!(
        key_a, key_b,
        "distinct workspaces with colliding basenames must produce distinct project keys"
    );
    assert!(key_a.starts_with("local-foo-bar-"), "got {key_a}");
    assert!(key_b.starts_with("local-foo-bar-"), "got {key_b}");

    // Deterministic across trailing slashes and dot/dotdot segments.
    let base = derive_project_key(None, Some("/repos/team-a/app"), &tid);
    assert_eq!(
        base,
        derive_project_key(None, Some("/repos/team-a/app/"), &tid)
    );
    assert_eq!(
        base,
        derive_project_key(None, Some("/repos/team-a/./app/sub/.."), &tid)
    );
    assert!(base.starts_with("local-app-"), "got {base}");

    // Real directories with identical basenames and symlink canonicalization.
    let dir = tempfile::tempdir().unwrap();
    let dir_a = dir.path().join("team-a").join("shared-repo");
    let dir_b = dir.path().join("team-b").join("shared-repo");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    let real_a = derive_project_key(None, Some(dir_a.to_str().unwrap()), &tid);
    let real_b = derive_project_key(None, Some(dir_b.to_str().unwrap()), &tid);
    assert_ne!(real_a, real_b);
    assert!(real_a.starts_with("local-shared-repo-"), "got {real_a}");
    #[cfg(unix)]
    {
        let alias = dir.path().join("alias-link");
        std::os::unix::fs::symlink(&dir_a, &alias).unwrap();
        let real_alias = derive_project_key(None, Some(alias.to_str().unwrap()), &tid);
        assert_eq!(real_a, real_alias, "symlink must resolve to same key");

        // Distinct real Unix directories with literal backslash or trailing whitespace MUST NOT collide.
        let bs_dir = dir.path().join(r"a\b");
        let nested_dir = dir.path().join("a").join("b");
        fs::create_dir_all(&bs_dir).unwrap();
        fs::create_dir_all(&nested_dir).unwrap();
        let key_bs = derive_project_key(None, Some(bs_dir.to_str().unwrap()), &tid);
        let key_nested = derive_project_key(None, Some(nested_dir.to_str().unwrap()), &tid);
        assert_ne!(
            key_bs, key_nested,
            "Unix directory containing literal backslash must not collide with nested slash directory"
        );

        let plain_ws = dir.path().join("ws-space");
        let trailing_ws = dir.path().join("ws-space ");
        fs::create_dir_all(&plain_ws).unwrap();
        fs::create_dir_all(&trailing_ws).unwrap();
        let key_plain = derive_project_key(None, Some(plain_ws.to_str().unwrap()), &tid);
        let key_trailing = derive_project_key(None, Some(trailing_ws.to_str().unwrap()), &tid);
        assert_ne!(
            key_plain, key_trailing,
            "Unix directory with trailing whitespace must not collide with trimmed sibling"
        );

        // Two valid UTF-8 symlinks targeting distinct directories whose names differ only by
        // non-UTF-8 bytes (0x80 vs 0x81) MUST NOT collide via lossy U+FFFD replacement.
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;
        let non_utf8_a = dir.path().join(OsStr::from_bytes(b"target-\x80"));
        let non_utf8_b = dir.path().join(OsStr::from_bytes(b"target-\x81"));
        fs::create_dir_all(&non_utf8_a).unwrap();
        fs::create_dir_all(&non_utf8_b).unwrap();
        let link_a = dir.path().join("utf8-link-a");
        let link_b = dir.path().join("utf8-link-b");
        std::os::unix::fs::symlink(&non_utf8_a, &link_a).unwrap();
        std::os::unix::fs::symlink(&non_utf8_b, &link_b).unwrap();
        let key_non_utf8_a = derive_project_key(None, Some(link_a.to_str().unwrap()), &tid);
        let key_non_utf8_b = derive_project_key(None, Some(link_b.to_str().unwrap()), &tid);
        assert_ne!(
            key_non_utf8_a, key_non_utf8_b,
            "distinct non-UTF-8 canonical targets behind UTF-8 symlinks must not collide"
        );
    }

    // Explicit project_id remains backward-compatible.
    assert_eq!(
        derive_project_key(Some("My_Project-1"), Some("/repos/team-a/foo"), &tid),
        "my_project-1"
    );

    // Very long basename stays within sanitize_slug's 128-byte cap without truncating the hash.
    let long_name = "a".repeat(120);
    let long_a = derive_project_key(None, Some(&format!("/repos/one/{long_name}")), &tid);
    let long_b = derive_project_key(None, Some(&format!("/repos/two/{long_name}")), &tid);
    assert_ne!(long_a, long_b);
    assert!(long_a.len() <= 128);
    assert_eq!(goat2_memory::paths::sanitize_slug(&long_a), long_a);
    assert_ne!(
        goat2_memory::paths::sanitize_slug(&long_a),
        goat2_memory::paths::sanitize_slug(&long_b)
    );

    // Windows verbatim UNC/drive lexical normalization stays consistent and preserves drive roots.
    assert_eq!(
        derive_project_key(None, Some(r"\\?\C:\Repos\Team-A\App\"), &tid),
        derive_project_key(None, Some("c:/Repos/Team-A/App"), &tid)
    );
    assert_eq!(
        derive_project_key(None, Some(r"\\?\UNC\server\share\App"), &tid),
        derive_project_key(None, Some(r"\\server\share\App\"), &tid)
    );
    let root_key = derive_project_key(None, Some("/"), &tid);
    assert!(root_key.starts_with("local-workspace-"), "got {root_key}");
    let drive_root_key = derive_project_key(None, Some(r"C:\"), &tid);
    assert!(
        drive_root_key.starts_with("local-workspace-"),
        "got {drive_root_key}"
    );
    assert_ne!(root_key, drive_root_key);
}
