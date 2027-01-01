//! The rest of a connection's frame path: usage, settings, keybindings, appearance, fleet, storage and memory feeds.

use super::*;

// The arms keep the text they had inside the connection's select! loop, where rustfmt does not reach.
#[rustfmt::skip]
#[expect(
    clippy::needless_borrow,
    reason = "the arms keep the text they had in the connection loop, where tx and the other locals were owned"
)]
pub(super) async fn dispatch_rest(frame: ClientFrame, cx: FrameCx<'_>) {
    let FrameCx { app, tx, subs, push_policy, phone, local_window, .. } = cx;
    match frame {
        ClientFrame::QueryUsage { req_id, refresh, machine, fleet } => {
            let host = app.host.clone();
            let tx = tx.clone();
            let refresh = refresh.unwrap_or(false);
            let fleet = fleet == Some(true);
            if fleet && machine.is_some() {
                send(&tx, HostFrame::command_err(req_id, crate::api::command_error(crate::api::Reason::InvalidRequest, "query_usage takes machine or fleet, not both")));
                return;
            }
            tokio::spawn(async move {
                // The usage ledger starts once restart recovery ended (P4-B).
                let _ = host.wait_operational().await;
                // Another machine's ledger or the whole fleet's (host status remoteUsageLedger): read over Pen 2 and
                // answered with the report naming the machines it covers.
                if fleet || machine.is_some() {
                    let reply = match host.query_usage_scoped(machine, refresh).await {
                        Ok((snapshot, scope)) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                            usage_ledger: Some(Box::new(snapshot)),
                            usage_ledger_scope: Some(Box::new(scope)),
                            ..goat2_contracts::CommandValue::default()
                        }),
                        Err(error) => HostFrame::command_err(req_id, error),
                    };
                    send(&tx, reply);
                    return;
                }
                match host.query_usage(refresh).await {
                    Some(snapshot) => {
                        send(
                            &tx,
                            HostFrame::command_ok(
                                req_id,
                                goat2_contracts::CommandValue {
                                    usage_ledger: Some(Box::new(snapshot)),
                                    ..goat2_contracts::CommandValue::default()
                                },
                            ),
                        );
                    }
                    None => {
                        send(
                            &tx,
                            HostFrame::command_err(
                                req_id,
                                crate::api::command_error(
                                    crate::api::Reason::NotAvailable,
                                    "usage ledger is not available on this host",
                                ),
                            ),
                        );
                    }
                }
            });
        }
        ClientFrame::ClientSettingsGet { req_id, .. } => {
            // The main bot is loaded by restart recovery (P4-B).
            let host = app.host.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                let ready = host.wait_operational().await;
                let reply = match ready.map_err(|why| Box::new(crate::api::command_error(crate::api::Reason::NotAvailable, why))).and_then(|()| host.read_client_preferences()) {
                    Ok(value) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                        onboarding_started_at: value.onboarding_started_at,
                        onboarding_completed_at: value.onboarding_completed_at,
                        default_model_selection: value.default_model_selection,
                        main_bot_model_chosen_by_person: host.main_bot_model_chosen_by_person(),
                        ..Default::default()
                    }),
                    Err(error) => HostFrame::command_err(req_id, *error),
                };
                send(&tx, reply);
            });
        }
        ClientFrame::MeasureStorage { req_id, .. } => {
            let host = app.host.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                let reply = match storage_measure::measure(host.storage_measure_dir()).await {
                    Ok(measurement) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                        storage_measurement: Some(Box::new(measurement)),
                        ..Default::default()
                    }),
                    Err(error) => HostFrame::command_err(req_id, error),
                };
                send(&tx, reply);
            });
        }
        ClientFrame::CompactStorage { req_id, dry_run, build_outputs: Some(true), .. } => {
            let host = app.host.clone();
            let tx = tx.clone();
            tokio::spawn(async move {
                let dry_run = dry_run.unwrap_or(false);
                let reply = match host.clean_build_outputs(dry_run).await {
                    Ok(cleaned) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                        storage_compaction: Some(Box::new(goat2_contracts::StorageCompaction {
                            dry_run,
                            build_outputs: Some(Box::new(cleaned)),
                            ..Default::default()
                        })),
                        ..Default::default()
                    }),
                    Err(error) => HostFrame::command_err(req_id, error),
                };
                send(&tx, reply);
            });
        }
        ClientFrame::CompactStorage { req_id, dry_run, min_idle_days, .. } => {
            let store = app.host.store();
            let search = app.host.search_index();
            let tx = tx.clone();
            tokio::spawn(async move {
                let reply = match storage_compact::compact(store, search, dry_run.unwrap_or(false), min_idle_days).await {
                    Ok(totals) => HostFrame::command_ok(req_id, goat2_contracts::CommandValue {
                        storage_compaction: Some(Box::new(totals)),
                        ..Default::default()
                    }),
                    Err(error) => HostFrame::command_err(req_id, error),
                };
                send(&tx, reply);
            });
        }
        ClientFrame::KeybindingsGet { req_id, .. } => {
            let reply = match (app.host.watch_keybindings(), app.host.keybindings_config_path()) {
                (Some(rx), path) => HostFrame::command_ok(
                    req_id,
                    goat2_contracts::CommandValue {
                        keybindings: Some(rx.borrow().clone()),
                        keybindings_config_path: path,
                        ..goat2_contracts::CommandValue::default()
                    },
                ),
                (None, _) => HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAvailable,
                        "keyboard shortcuts are not kept by this host",
                    ),
                ),
            };
            send(&tx, reply);
        }
        ClientFrame::KeybindingsSave { req_id, rules, if_absent, .. } => {
            // A whole-file write of at most 256 short rules: answered inline, in
            // arrival order, so two windows' saves land in the order they were sent.
            let reply = match app.host.save_keybindings(rules, if_absent.unwrap_or(false)) {
                Ok(saved) => HostFrame::command_ok(
                    req_id,
                    goat2_contracts::CommandValue {
                        keybindings: Some(saved),
                        keybindings_config_path: app.host.keybindings_config_path(),
                        ..goat2_contracts::CommandValue::default()
                    },
                ),
                Err(error) => HostFrame::command_err(req_id, *error),
            };
            send(&tx, reply);
        }
        ClientFrame::ReadAppearance { req_id, .. } => {
            let reply = match app.host.watch_appearance() {
                Some(rx) => HostFrame::command_ok(
                    req_id,
                    goat2_contracts::CommandValue {
                        appearance: Some(Box::new(rx.borrow().clone())),
                        ..goat2_contracts::CommandValue::default()
                    },
                ),
                None => HostFrame::command_err(
                    req_id,
                    crate::api::command_error(
                        crate::api::Reason::NotAvailable,
                        "appearance settings are not kept by this host",
                    ),
                ),
            };
            send(&tx, reply);
        }
        ClientFrame::UpdateAppearance { req_id, theme_mode, theme_id, custom_themes, theme_action, layout, .. } => {
            // One whole-file write, answered inline and in arrival order like
            // keybindings_save; appearance_updated reaches every local window
            // through the appearance watch above.
            let patch = goat2_contracts::ClientAppearancePatch { theme_mode, theme_id, custom_themes, theme_action, layout };
            let reply = match app.host.update_appearance(patch) {
                Ok(saved) => HostFrame::command_ok(
                    req_id,
                    goat2_contracts::CommandValue {
                        appearance: Some(Box::new(saved)),
                        ..goat2_contracts::CommandValue::default()
                    },
                ),
                Err(error) => HostFrame::command_err(req_id, *error),
            };
            send(&tx, reply);
        }
        ClientFrame::SubscribeFleet { sub_id } => {
            subs.remove(&sub_id);
            let rx = app.host.watch_host_status();
            let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
            let policy=push_policy.clone(); let cache=app.fleet_cache.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet(host,rx,tx,id,policy,cache).await }); subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeFleetSummary { sub_id } => {
            subs.remove(&sub_id);
            let rx = app.host.watch_host_status();
            let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
            let policy=push_policy.clone(); let cache=app.fleet_cache.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet_summary(host,rx,tx,id,policy,cache).await }); subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeFleetUsage { sub_id } => {
            subs.remove(&sub_id);
            if app.host.serves_fleet_usage() {
                let rx = app.host.watch_host_status();
                let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone(); let _obs=app.host.register_fleet_observer();
                let providers=app.host.watch_providers();
                let policy=push_policy.clone(); let handle=tokio::spawn(async move { let _obs=_obs; fleet_usage(host,rx,providers,tx,id,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
            } else { error(&tx,Some(sub_id),None,"not_available","this feed is not available on this host"); }
        }
        ClientFrame::SubscribeHostStatus { sub_id } => {
            subs.remove(&sub_id);
            let rx = app.host.watch_host_status();
            let host=app.host.clone(); let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
            let policy=push_policy.clone(); let scope = super::super::feeds_status::StatusScope { push: app.options.push, local: phone.is_none(), vault_items: super::super::feeds_status::takes_vault_items(phone.as_ref(), local_window), thread_groups: app.options.orchestration.is_some(), external_jobs: super::super::external_jobs::store(app.options.orchestration.as_deref()).is_ok(), phone_admits: phone.is_none().then(|| app.phone_admits.clone()).flatten() }; let handle=tokio::spawn(async move { host_status(host,rx,tx,id,scope,policy).await }); subs.insert(sub_id,Sub::new(handle,None,live));
        }
        ClientFrame::SubscribeArtifacts { sub_id, machine } => {
            subs.remove(&sub_id);
            if let Some(machine) = remote_thread::remote_machine(app.host.as_ref(), machine) {
                let tx = tx.for_subscription(); let live = tx.live.clone();
                let host = app.host.clone(); let id = sub_id.clone();
                let authority = phone.as_ref().map(phone::PhoneSession::authority);
                let handle = tokio::spawn(async move {
                    let fut = remote_artifacts::forward(host, tx, machine, id);
                    match authority {
                        Some(auth) => auth.scope(fut).await,
                        None => fut.await,
                    }
                });
                subs.insert(sub_id, Sub::new(handle, None, live));
                return;
            }
            match app.host.watch_artifacts() {
                Some(rx) => {
                    let tx=tx.for_subscription(); let live=tx.live.clone(); let id=sub_id.clone();
                    let handle=tokio::spawn(async move { artifacts_feed(rx,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                }
                None => error(&tx,Some(sub_id),None,"not_available","artifacts are not turned on on this host"),
            }
        }
        ClientFrame::SubscribeStorageCleanup { sub_id, .. } => {
            subs.remove(&sub_id);
            match app.host.watch_storage_cleanup() {
                Some(rx) => {
                    let runs = app.host.watch_storage_cleanup_run();
                    let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                    let handle=tokio::spawn(async move { storage_cleanup_feed(rx,runs,tx,id).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                }
                None => error(&tx,Some(sub_id),None,"not_available","storage cleanup is not available on this host yet"),
            }
        }
        ClientFrame::SubscribeMemory { sub_id, .. } => {
            subs.remove(&sub_id);
            match app.host.watch_memory_status() {
                Some(rx) => {
                    let tx = tx.tagged();
                    let live = tx.live.clone();
                    let id = sub_id.clone();
                    let handle = tokio::spawn(async move {
                        crate::memory::commands::serve_memory_subscription(
                            rx,
                            id,
                            move |frame| {
                                send(&tx, frame);
                                true
                            },
                        )
                        .await
                    });
                    subs.insert(sub_id, Sub::new(handle, None, live));
                }
                None => error(&tx, Some(sub_id), None, "not_available", "memory is not available on this host"),
            }
        }
        // R-D phones: the feed exists once this host serves phones (slices 3-4)
        ClientFrame::SubscribePhones { sub_id } => {
            subs.remove(&sub_id);
            match app.host.phones() {
                Some(phones) => {
                    let tx=tx.tagged(); let live=tx.live.clone(); let id=sub_id.clone();
                    let handle=tokio::spawn(async move { phones_feed(phones,tx,id,local_window).await }); subs.insert(sub_id,Sub::new(handle,None,live));
                }
                None => error(&tx,Some(sub_id),None,"not_available","this host does not serve phones"),
            }
        }
        ClientFrame::SubscribePullRequestRefreshes { sub_id } => {
            subs.remove(&sub_id);
            match app.host.forge() {
                Some(forge) => {
                    let mut rx = forge.subscribe_refreshes();
                    let tx = tx.tagged();
                    let live = tx.live.clone();
                    let id = sub_id.clone();
                    let handle = tokio::spawn(async move {
                        let initial = *rx.borrow_and_update();
                        send(
                            &tx,
                            HostFrame::PullRequestRefreshes {
                                sub_id: id.clone(),
                                epoch: initial,
                            },
                        );
                        while rx.changed().await.is_ok() {
                            let epoch = *rx.borrow_and_update();
                            send(
                                &tx,
                                HostFrame::PullRequestRefreshes {
                                    sub_id: id.clone(),
                                    epoch,
                                },
                            );
                        }
                    });
                    subs.insert(sub_id, Sub::new(handle, None, live));
                }
                None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
            }
        }
        // P3-G pull request surface lease + check/detail polling subscription.
        ClientFrame::SubscribePullRequest {
            sub_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => {
            subs.remove(&sub_id);
            match app.host.forge() {
                Some(forge) => {
                    let host = app.host.clone();
                    let tx = tx.tagged();
                    let live = tx.live.clone();
                    let id = sub_id.clone();
                    let cwd_path = std::path::PathBuf::from(cwd.as_str());
                    let handle = tokio::spawn(async move {
                        crate::forge::ws::serve_pull_request_subscription(
                            host,
                            forge,
                            id,
                            cwd_path,
                            pull_request,
                            thread_id,
                            move |frame| send(&tx, frame),
                        )
                        .await
                    });
                    subs.insert(sub_id, Sub::new(handle, None, live));
                }
                None => error(&tx, Some(sub_id), None, "not_available", "forge is not available on this host"),
            }
        }
        ClientFrame::SubscribeVcsStatus {
            sub_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            ..
        } => {
            subs.remove(&sub_id);
            match app.host.forge() {
                Some(forge) => {
                    let host = app.host.clone();
                    let tx = tx.tagged();
                    let live = tx.live.clone();
                    let id = sub_id.clone();
                    let cwd_wire = cwd.as_str().to_owned();
                    let cwd_path = std::path::PathBuf::from(&cwd_wire);
                    let handle = tokio::spawn(async move {
                        crate::forge::ws::serve_vcs_status_subscription(
                            host,
                            forge,
                            id,
                            cwd_path,
                            cwd_wire,
                            thread_id,
                            include_pr == Some(true),
                            include_branch_changes == Some(true),
                            move |frame| send(&tx, frame),
                        )
                        .await
                    });
                    subs.insert(sub_id, Sub::new(handle, None, live));
                }
                None => error(&tx, Some(sub_id), None, "not_available", "live VCS status is not available on this host"),
            }
        }
        ClientFrame::SubscribeVcsBranch {
            sub_id,
            cwd,
            thread_id,
            ..
        } => {
            subs.remove(&sub_id);
            match app.host.forge() {
                Some(forge) => {
                    let host = app.host.clone();
                    let tx = tx.tagged();
                    let live = tx.live.clone();
                    let id = sub_id.clone();
                    let cwd_wire = cwd.as_str().to_owned();
                    let cwd_path = std::path::PathBuf::from(&cwd_wire);
                    let handle = tokio::spawn(async move {
                        crate::forge::ws::serve_vcs_branch_subscription(
                            host,
                            forge,
                            id,
                            cwd_path,
                            cwd_wire,
                            thread_id,
                            move |frame| send(&tx, frame),
                        )
                        .await
                    });
                    subs.insert(sub_id, Sub::new(handle, None, live));
                }
                None => error(&tx, Some(sub_id), None, "not_available", "live VCS branch status is not available on this host"),
            }
        }
        _ => error(&tx,None,None,"bad_frame","unsupported frame"),
    }
}
