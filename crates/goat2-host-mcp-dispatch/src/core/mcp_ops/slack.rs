//! Resolve Slack discovery and execution against the same accepted conversation.
//! The GOAT host owns the selection. A tool request can narrow it only on desktop.

use goat2_contracts::SlackToolGate;
use goat2_host_channels::slack::tools::{
    SlackCaller, SlackToolError, accepted_target, pick_connections, take_connection,
    workspace_mismatch,
};
use goat2_host_channels::slack_agent::Target;
use goat2_host_kit::fenced_files::FencedCaller;
use goat2_host_ports::core::slack_origin::{self, SlackOrigin};
use serde_json::{Value, json};

use super::{Caller, Host, workspace_caller};
use crate::channels::slack_runtime::runtime;

fn context(host: &Host, caller: &Caller) -> Result<(SlackCaller, Option<Target>), SlackToolError> {
    let id = &caller.thread_id;
    let mut who = workspace_caller(host, id);
    match slack_origin::resolve(host.store().as_ref(), id) {
        SlackOrigin::Conversation(input) => {
            let target = accepted_target(&input).ok_or_else(workspace_mismatch)?;
            if who
                .lineage_connections
                .iter()
                .any(|c| *c != target.connection_id)
            {
                return Err(workspace_mismatch());
            }
            who.owner &= target.is_dm
                && crate::bot::capabilities::effective_thread_capabilities(host, id)
                    .personal_vaults;
            who.search_ok &= who.owner;
            Ok((who, Some(target)))
        }
        SlackOrigin::Local
            if who.owner
                && who.lineage_connections.is_empty()
                && crate::bot::capabilities::effective_thread_capabilities(host, id)
                    .personal_vaults =>
        {
            Ok((who, None))
        }
        _ => Err(workspace_mismatch()),
    }
}

pub(super) fn gate(host: &Host, caller: &Caller) -> SlackToolGate {
    let Ok((who, target)) = context(host, caller) else {
        return SlackToolGate::default();
    };
    let socket = runtime(host);
    let unified = host.bot_channels();
    let mut gate = if let Some(t) = &target {
        let managed = unified
            .as_ref()
            .map_or_else(SlackToolGate::default, |m| m.managed_slack_gate_for(t));
        let byob = socket
            .as_ref()
            .map_or_else(SlackToolGate::default, |rt| rt.tools().gate_for(t));
        managed.union(byob)
    } else {
        let managed = unified
            .as_ref()
            .map_or_else(SlackToolGate::default, |m| m.managed_slack_gate());
        managed.union(
            socket
                .as_ref()
                .map_or_else(SlackToolGate::default, |rt| rt.tools().gate()),
        )
    };
    gate.search &= who.search_ok;
    gate
}

pub(super) async fn run(
    host: &Host,
    caller: &Caller,
    path: &str,
    mut args: Value,
) -> Result<Value, SlackToolError> {
    // P0-05: internal board work reaches no connected channel.
    if goat2_host_bot::bot::board_collab::is_internal_run(host, &caller.run_id) {
        return Err(SlackToolError::refused(
            "internal_board_run",
            "This run is internal board work between bots: it does not use connected channels.",
        ));
    }
    let (mut who, target) = context(host, caller)?;
    who.fenced = FencedCaller::of(caller.thread_id.as_str());
    let requested = take_connection(&mut args)?;
    let socket = runtime(host);
    let unified = host.bot_channels();
    let tid = caller.thread_id.as_str();
    if let Some(t) = target {
        if requested.as_ref().is_some_and(|id| *id != t.connection_id) {
            return Err(workspace_mismatch());
        }
        if let Some(m) = unified.as_ref()
            && m.managed_slack_gate_for(&t).connected
        {
            return m.managed_slack_run(&t, &who, path, args).await;
        }
        let rt = socket.as_ref().ok_or_else(SlackToolError::not_connected)?;
        return rt.tools().run_bound(tid, &who, path, args, Some(&t)).await;
    }

    let managed = unified
        .as_ref()
        .map(|m| m.managed_slack_running())
        .unwrap_or_default();
    let mut running = managed.clone();
    if let Some(rt) = &socket {
        running.extend(rt.tools().running);
    }
    running.sort_by(|a, b| a.connection_id.cmp(&b.connection_id));
    let chosen = pick_connections(&running, path, requested.as_deref(), None, &[], || {
        running
            .iter()
            .map(|c| c.connection_id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    })?;
    let mut results = Vec::new();
    for connection in &chosen {
        let id = &connection.connection_id;
        let out = if managed.contains(connection) {
            unified
                .as_ref()
                .ok_or_else(SlackToolError::not_connected)?
                .managed_slack_run_owner(id, &who, path, args.clone())
                .await?
        } else {
            let rt = socket.as_ref().ok_or_else(SlackToolError::not_connected)?;
            let mut selected = args.clone();
            selected
                .as_object_mut()
                .ok_or_else(|| SlackToolError::invalid("Slack arguments must be an object"))?
                .insert("connectionId".into(), json!(id));
            rt.tools().run(tid, &who, path, selected).await?
        };
        if chosen.len() == 1 {
            return Ok(out);
        }
        results.push(json!({"connectionId":id,"result":out}));
    }
    Ok(json!({"connections":results}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::bot_work_kind_tests::{active, make_host, person_caller, selection};
    use crate::core::commands::{NewThread, create_thread, engine_config};
    use goat2_contracts::{InputSource, ItemId, LogEvent, ParentRef, RuntimeMode, ThreadKind};

    #[tokio::test]
    async fn slack_scope_follows_unlinked_ancestry_and_refuses_mixed_workspaces() {
        let (host, dir) = make_host().await;
        let local = person_caller(&host, dir.path(), "thr_local", false);
        assert!(matches!(
            context(&host, &local),
            Ok((SlackCaller { owner: true, .. }, None))
        ));
        let caller = person_caller(&host, dir.path(), "thr_slack_unlinked_demo", false);
        assert!(context(&host, &caller).is_err());
        let append = |conn: &str, team: &str| {
            let mut accepted: goat2_contracts::InputAccepted = serde_json::from_value(json!({
                "inputId":conn, "from":{"kind":"user"}, "mode":"followup",
                "text":"test", "clientRequestId":conn
            }))
            .unwrap();
            accepted.from = InputSource::Slack {
                connection_id: conn.into(),
                team_id: team.into(),
                team_name: None,
                channel_id: "C000ALPHA".into(),
                channel_name: None,
                user_id: "U000ALICE".into(),
                user_name: None,
                is_direct_message: Some(false),
                thread_ts: None,
                message_ts: "1.000001".into(),
                reply_address: goat2_contracts::ReplyAddress {
                    channel_id: "C000ALPHA".into(),
                    team_id: Some(team.into()),
                    thread_ts: None,
                    reply_broadcast: false,
                },
            };
            host.append(&caller.thread_id, vec![LogEvent::InputAccepted(accepted)])
                .unwrap();
        };
        append("slack-alpha", "T000ALPHA");
        let child = create_thread(
            &host,
            None,
            NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                title: "child".into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: caller.thread_id.clone(),
                    by_item_id: ItemId::new("child"),
                    wake_policy: Default::default(),
                }),
                launched_by: None,
                side_chat_of: None,
                bot_work_kind: None,
                engine: engine_config(
                    &selection(),
                    RuntimeMode::FullAccess,
                    dir.path().display().to_string(),
                ),
            },
        )
        .unwrap();
        let worker = active(&host, &child.id, ThreadKind::Worker);
        for current in [&caller, &worker] {
            let (who, bound) = context(&host, current).unwrap();
            assert!(!who.owner && !who.search_ok);
            let target = bound.unwrap();
            assert_eq!(target.connection_id, "slack-alpha");
            assert_eq!(target.team_id, "T000ALPHA");
            assert_eq!(target.thread_ts(), Some("1.000001"));
            let wrong = run(
                &host,
                current,
                "slack.reply",
                json!({"connectionId":"slack-beta","text":"no"}),
            )
            .await
            .unwrap_err();
            assert_eq!(wrong.code, "slack_workspace_mismatch");
        }
        append("slack-beta", "T0000BETA");
        assert!(context(&host, &caller).is_err());
        assert!(context(&host, &worker).is_err());
        host.shutdown().await;
    }
}
