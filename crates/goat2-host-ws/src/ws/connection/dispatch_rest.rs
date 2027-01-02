//! The rest of a connection's frame path: usage, settings, keybindings, appearance, fleet, storage and memory feeds.

use std::path::PathBuf;

use super::dispatch::{
    command_reply, replace_sub_stream, replace_tagged, spawn_command, unavailable_sub,
};
use super::*;
use crate::api::{Reason, command_error};
use crate::forge::ws as forge_ws;
use goat2_contracts::{ClientAppearancePatch, CommandValue, StorageCompaction};

fn spawn_fleet_sub(cx: &mut FrameCx<'_>, sub_id: String, summary_only: bool) {
    let rx = cx.app.host.watch_host_status();
    let host = Arc::clone(&cx.app.host);
    let _obs = cx.app.host.register_fleet_observer();
    let policy = Arc::clone(cx.push_policy);
    let cache = Arc::clone(&cx.app.fleet_cache);
    replace_tagged(cx, sub_id, |tx, id| async move {
        let _obs = _obs;
        if summary_only {
            fleet_summary(host, rx, tx, id, policy, cache).await;
        } else {
            fleet(host, rx, tx, id, policy, cache).await;
        }
    });
}

pub(super) async fn dispatch_rest(frame: ClientFrame, mut cx: FrameCx<'_>) {
    match frame {
        ClientFrame::QueryUsage {
            req_id,
            refresh,
            machine,
            fleet,
        } => {
            let refresh = refresh.unwrap_or(false);
            let fleet = fleet == Some(true);
            if fleet && machine.is_some() {
                send(
                    cx.tx,
                    HostFrame::command_err(
                        req_id,
                        command_error(
                            Reason::InvalidRequest,
                            "query_usage takes machine or fleet, not both",
                        ),
                    ),
                );
                return;
            }
            let host = Arc::clone(&cx.app.host);
            spawn_command(cx.tx, req_id, async move {
                // The usage ledger starts once restart recovery completes.
                let _ = host.wait_operational().await;
                if fleet || machine.is_some() {
                    let (snapshot, scope) = host.query_usage_scoped(machine, refresh).await?;
                    return Ok(CommandValue {
                        usage_ledger: Some(Box::new(snapshot)),
                        usage_ledger_scope: Some(Box::new(scope)),
                        ..Default::default()
                    });
                }
                host.query_usage(refresh)
                    .await
                    .map(|snapshot| CommandValue {
                        usage_ledger: Some(Box::new(snapshot)),
                        ..Default::default()
                    })
                    .ok_or_else(|| {
                        command_error(
                            Reason::NotAvailable,
                            "usage ledger is not available on this host",
                        )
                    })
            });
        }
        ClientFrame::ClientSettingsGet { req_id, .. } => {
            let host = Arc::clone(&cx.app.host);
            spawn_command(cx.tx, req_id, async move {
                host.wait_operational()
                    .await
                    .map_err(|why| command_error(Reason::NotAvailable, why))?;
                let value = host.read_client_preferences().map_err(|e| *e)?;
                Ok(CommandValue {
                    onboarding_started_at: value.onboarding_started_at,
                    onboarding_completed_at: value.onboarding_completed_at,
                    default_model_selection: value.default_model_selection,
                    main_bot_model_chosen_by_person: host.main_bot_model_chosen_by_person(),
                    ..Default::default()
                })
            });
        }
        ClientFrame::MeasureStorage { req_id, .. } => {
            let host = Arc::clone(&cx.app.host);
            spawn_command(cx.tx, req_id, async move {
                let measurement = storage_measure::measure(host.storage_measure_dir()).await?;
                Ok(CommandValue {
                    storage_measurement: Some(Box::new(measurement)),
                    ..Default::default()
                })
            });
        }
        ClientFrame::CompactStorage {
            req_id,
            dry_run,
            build_outputs: Some(true),
            ..
        } => {
            let host = Arc::clone(&cx.app.host);
            let dry_run = dry_run.unwrap_or(false);
            spawn_command(cx.tx, req_id, async move {
                let cleaned = host.clean_build_outputs(dry_run).await?;
                Ok(CommandValue {
                    storage_compaction: Some(Box::new(StorageCompaction {
                        dry_run,
                        build_outputs: Some(Box::new(cleaned)),
                        ..Default::default()
                    })),
                    ..Default::default()
                })
            });
        }
        ClientFrame::CompactStorage {
            req_id,
            dry_run,
            min_idle_days,
            ..
        } => {
            let store = cx.app.host.store();
            let search = cx.app.host.search_index();
            let dry_run = dry_run.unwrap_or(false);
            spawn_command(cx.tx, req_id, async move {
                let totals =
                    storage_compact::compact(store, search, dry_run, min_idle_days).await?;
                Ok(CommandValue {
                    storage_compaction: Some(Box::new(totals)),
                    ..Default::default()
                })
            });
        }
        ClientFrame::KeybindingsGet { req_id, .. } => {
            let result = match (
                cx.app.host.watch_keybindings(),
                cx.app.host.keybindings_config_path(),
            ) {
                (Some(rx), path) => Ok(CommandValue {
                    keybindings: Some(rx.borrow().clone()),
                    keybindings_config_path: path,
                    ..Default::default()
                }),
                (None, _) => Err(command_error(
                    Reason::NotAvailable,
                    "keyboard shortcuts are not kept by this host",
                )),
            };
            send(cx.tx, command_reply(req_id, result));
        }
        ClientFrame::KeybindingsSave {
            req_id,
            rules,
            if_absent,
            ..
        } => {
            // Whole-file write answered inline in arrival order so concurrent saves stay serialized.
            let result = cx
                .app
                .host
                .save_keybindings(rules, if_absent.unwrap_or(false))
                .map(|saved| CommandValue {
                    keybindings: Some(saved),
                    keybindings_config_path: cx.app.host.keybindings_config_path(),
                    ..Default::default()
                })
                .map_err(|e| *e);
            send(cx.tx, command_reply(req_id, result));
        }
        ClientFrame::ReadAppearance { req_id, .. } => {
            let result = cx
                .app
                .host
                .watch_appearance()
                .map(|rx| CommandValue {
                    appearance: Some(Box::new(rx.borrow().clone())),
                    ..Default::default()
                })
                .ok_or_else(|| {
                    command_error(
                        Reason::NotAvailable,
                        "appearance settings are not kept by this host",
                    )
                });
            send(cx.tx, command_reply(req_id, result));
        }
        ClientFrame::UpdateAppearance {
            req_id,
            theme_mode,
            theme_id,
            custom_themes,
            theme_action,
            layout,
            ..
        } => {
            let patch = ClientAppearancePatch {
                theme_mode,
                theme_id,
                custom_themes,
                theme_action,
                layout,
            };
            let result = cx
                .app
                .host
                .update_appearance(patch)
                .map(|saved| CommandValue {
                    appearance: Some(Box::new(saved)),
                    ..Default::default()
                })
                .map_err(|e| *e);
            send(cx.tx, command_reply(req_id, result));
        }
        ClientFrame::SubscribeFleet { sub_id } => spawn_fleet_sub(&mut cx, sub_id, false),
        ClientFrame::SubscribeFleetSummary { sub_id } => spawn_fleet_sub(&mut cx, sub_id, true),
        ClientFrame::SubscribeFleetUsage { sub_id } => {
            if cx.app.host.serves_fleet_usage() {
                let rx = cx.app.host.watch_host_status();
                let host = Arc::clone(&cx.app.host);
                let _obs = cx.app.host.register_fleet_observer();
                let providers = cx.app.host.watch_providers();
                let policy = Arc::clone(cx.push_policy);
                replace_tagged(&mut cx, sub_id, |tx, id| async move {
                    let _obs = _obs;
                    fleet_usage(host, rx, providers, tx, id, policy).await
                });
            } else {
                unavailable_sub(&mut cx, sub_id, "this feed is not available on this host");
            }
        }
        ClientFrame::SubscribeHostStatus { sub_id } => {
            let rx = cx.app.host.watch_host_status();
            let host = Arc::clone(&cx.app.host);
            let policy = Arc::clone(cx.push_policy);
            let scope = super::super::feeds_status::StatusScope {
                push: cx.app.options.push,
                local: cx.phone.is_none(),
                vault_items: super::super::feeds_status::takes_vault_items(
                    cx.phone.as_ref(),
                    cx.local_window,
                ),
                thread_groups: cx.app.options.orchestration.is_some(),
                external_jobs: super::super::external_jobs::store(
                    cx.app.options.orchestration.as_deref(),
                )
                .is_ok(),
                phone_admits: cx
                    .phone
                    .is_none()
                    .then(|| cx.app.phone_admits.as_ref().map(Arc::clone))
                    .flatten(),
            };
            replace_tagged(&mut cx, sub_id, |tx, id| {
                host_status(host, rx, tx, id, scope, policy)
            });
        }
        ClientFrame::SubscribeArtifacts { sub_id, machine } => {
            if let Some(machine) = remote_thread::remote_machine(cx.app.host.as_ref(), machine) {
                let host = Arc::clone(&cx.app.host);
                let authority = cx.phone.as_ref().map(phone::PhoneSession::authority);
                replace_sub_stream(&mut cx, sub_id, |tx, id| async move {
                    let fut = remote_artifacts::forward(host, tx, machine, id);
                    match authority {
                        Some(auth) => auth.scope(fut).await,
                        None => fut.await,
                    }
                });
                return;
            }
            match cx.app.host.watch_artifacts() {
                Some(rx) => {
                    replace_sub_stream(&mut cx, sub_id, |tx, id| artifacts_feed(rx, tx, id))
                }
                None => {
                    unavailable_sub(&mut cx, sub_id, "artifacts are not turned on on this host")
                }
            }
        }
        ClientFrame::SubscribeStorageCleanup { sub_id, .. } => {
            match cx.app.host.watch_storage_cleanup() {
                Some(rx) => {
                    let runs = cx.app.host.watch_storage_cleanup_run();
                    replace_tagged(&mut cx, sub_id, |tx, id| {
                        storage_cleanup_feed(rx, runs, tx, id)
                    });
                }
                None => unavailable_sub(
                    &mut cx,
                    sub_id,
                    "storage cleanup is not available on this host yet",
                ),
            }
        }
        ClientFrame::SubscribeMemory { sub_id, .. } => match cx.app.host.watch_memory_status() {
            Some(rx) => replace_tagged(&mut cx, sub_id, |tx, id| async move {
                crate::memory::commands::serve_memory_subscription(rx, id, move |frame| {
                    send(&tx, frame);
                    true
                })
                .await
            }),
            None => unavailable_sub(&mut cx, sub_id, "memory is not available on this host"),
        },
        ClientFrame::SubscribePhones { sub_id } => match cx.app.host.phones() {
            Some(phones) => {
                let local_window = cx.local_window;
                replace_tagged(&mut cx, sub_id, |tx, id| {
                    phones_feed(phones, tx, id, local_window)
                });
            }
            None => unavailable_sub(&mut cx, sub_id, "this host does not serve phones"),
        },
        ClientFrame::SubscribePullRequestRefreshes { sub_id } => match cx.app.host.forge() {
            Some(forge) => {
                let mut rx = forge.subscribe_refreshes();
                replace_tagged(&mut cx, sub_id, |tx, id| async move {
                    loop {
                        let epoch = *rx.borrow_and_update();
                        send(
                            &tx,
                            HostFrame::PullRequestRefreshes {
                                sub_id: id.clone(),
                                epoch,
                            },
                        );
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                });
            }
            None => unavailable_sub(&mut cx, sub_id, "forge is not available on this host"),
        },
        ClientFrame::SubscribePullRequest {
            sub_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => match cx.app.host.forge() {
            Some(forge) => {
                let host = Arc::clone(&cx.app.host);
                let cwd_path = PathBuf::from(cwd.as_str());
                replace_tagged(&mut cx, sub_id, |tx, id| async move {
                    forge_ws::serve_pull_request_subscription(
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
            }
            None => unavailable_sub(&mut cx, sub_id, "forge is not available on this host"),
        },
        ClientFrame::SubscribeVcsStatus {
            sub_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            ..
        } => match cx.app.host.forge() {
            Some(forge) => {
                let host = Arc::clone(&cx.app.host);
                let cwd_wire = cwd.as_str().to_owned();
                let cwd_path = PathBuf::from(&cwd_wire);
                replace_tagged(&mut cx, sub_id, |tx, id| async move {
                    forge_ws::serve_vcs_status_subscription(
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
            }
            None => unavailable_sub(
                &mut cx,
                sub_id,
                "live VCS status is not available on this host",
            ),
        },
        ClientFrame::SubscribeVcsBranch {
            sub_id,
            cwd,
            thread_id,
            ..
        } => match cx.app.host.forge() {
            Some(forge) => {
                let host = Arc::clone(&cx.app.host);
                let cwd_wire = cwd.as_str().to_owned();
                let cwd_path = PathBuf::from(&cwd_wire);
                replace_tagged(&mut cx, sub_id, |tx, id| async move {
                    forge_ws::serve_vcs_branch_subscription(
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
            }
            None => unavailable_sub(
                &mut cx,
                sub_id,
                "live VCS branch status is not available on this host",
            ),
        },
        _ => error(cx.tx, None, None, "bad_frame", "unsupported frame"),
    }
}
