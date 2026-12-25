//! Item ids that repeat across runs (owner P1): an ACP agent relaunched on its resumed session
//! numbers its turns from 1 again (engine-acp `acp-turn-<session>-<n>:<kind>:<k>`), so later runs
//! reuse ids of earlier ones. Lookups by item id must stay with their own run.

use super::*;
use goat2_contracts::{ItemId, ProviderRequestKind, TurnItemBody};
use goat2_host::engine::{EngineEvent, TurnOutcome, fake::assistant_item};

/// The decision history (closed requests) shows each request's own approval card, also when a
/// later run's request points at an item with the same id.
#[tokio::test]
async fn decision_history_keeps_each_requests_own_card_when_item_ids_repeat() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "reuse-request", Some("go")).await;
    let reused = ItemId::new("acp-turn-s-1:permission:1");
    for (n, prompt) in [(1, "echo FIRST"), (2, "echo SECOND")] {
        if n > 1 {
            send(&t, &id, "reuse-request-2", "again", InputMode::Followup).await;
        }
        eventually("running", || running(&t, &id)).await;
        let turn = t.fake.active_turn(&id).unwrap();
        let mut item = assistant_item(&id, &reused, &turn, "");
        item.body = TurnItemBody::ApprovalRequest {
            request_id: format!("native-{n}").into(),
            request_kind: ProviderRequestKind::Command,
            prompt: Some(prompt.into()),
            reason: None,
            options: None,
            exact: false,
        };
        assert!(t.fake.emit(
            &id,
            EngineEvent::RequestOpened {
                turn_id: turn.clone(),
                key: format!("key-{n}"),
                item_id: None,
                kind: RequestKind::Approval,
                summary: format!("Run {prompt}?"),
                item: Some(Box::new(item)),
            }
        ));
        let open = || {
            t.host
                .store()
                .fold(&id)
                .unwrap()
                .open_requests
                .iter()
                .find(|r| r.kind == RequestKind::Approval)
                .map(|r| r.request_id.clone())
        };
        eventually("approval open", || open().is_some()).await;
        t.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: format!("resolve-{n}"),
                client_request_id: format!("resolve-{n}"),
                thread_id: id.clone(),
                request_id: open().unwrap(),
                outcome: RequestOutcome::Accept,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
        eventually("approval answered", || open().is_none()).await;
        assert!(t.fake.emit(
            &id,
            EngineEvent::TurnFinished {
                turn_id: turn,
                outcome: TurnOutcome::Done,
            }
        ));
        eventually("run finished", || count(&t, &id, "run.finished") == n).await;
    }
    let card = t.host.store().card(&id).unwrap();
    let prompts: Vec<Option<String>> = goat2_host::bot::decisions::closed(&t.host, &card)
        .unwrap()
        .into_iter()
        .map(|d| d.pending.and_then(|p| p.approval).and_then(|a| a.prompt))
        .collect();
    // Newest first.
    assert_eq!(
        prompts,
        [
            Some("echo SECOND".to_owned()),
            Some("echo FIRST".to_owned())
        ]
    );
}
