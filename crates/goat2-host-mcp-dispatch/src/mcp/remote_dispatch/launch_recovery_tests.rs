//! Lane AT PR 1 review r2: a keyed local `thread.launch` has a thread id of its key and a
//! reservation on disk before anything is made, so a retry after a crash finishes the same thread
//! and a reservation that cannot reach the disk makes nothing.

use super::*;
use crate::HostMcp as _;
use crate::api::McpHost;
use crate::api::SurfaceResult;
use crate::api::ThreadLaunchArgs;
use crate::core::Host;
use crate::core::bot_work_kind_tests::{launch, make_host, person_caller, started_card};
use crate::core::commands::NewThread;
use goat2_contracts::LogEvent;
use goat2_contracts::ThreadId;
use goat2_contracts::ThreadKind;
use serde_json::json;
use sha2::Digest as _;
use sha2::Sha256;

fn keyed(cwd: &std::path::Path, key: &str) -> ThreadLaunchArgs {
    let mut args = launch("Keyed", cwd, None);
    args.client_request_id = Some(key.into());
    args
}

fn first_inputs(host: &Host, thread: &ThreadId, key: &str) -> usize {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .iter()
        .filter(|l| matches!(&l.event, LogEvent::InputAccepted(i) if i.client_request_id.ends_with(&format!(":launch:{key}"))))
        .count()
}

#[tokio::test]
async fn a_retry_after_a_crash_before_the_receipt_finishes_the_same_thread() {
    let (host, dir) = make_host().await;
    let me = person_caller(&host, dir.path(), "launcher", false);
    let first = host
        .mcp()
        .thread_launch(&me, keyed(dir.path(), "k-crash"))
        .await;
    let card = started_card(&host, &first);
    assert_eq!(first_inputs(&host, &card.id, "k-crash"), 1);

    // The process died after the thread took its first input, before the receipt was final.
    let key = format!("local:{}:k-crash", me.thread_id);
    {
        let mut guard = host.mesh_state().remote_dispatch().state.lock().unwrap();
        let receipt = guard
            .persisted
            .launch_receipts
            .get_mut(&key)
            .expect("receipt");
        receipt.response = json!({ "pending": true });
    }
    let cards_before = host.store().cards().len();
    let retry = host
        .mcp()
        .thread_launch(&me, keyed(dir.path(), "k-crash"))
        .await;
    let again = started_card(&host, &retry);
    assert_eq!(again.id, card.id, "the same thread");
    assert_eq!(host.store().cards().len(), cards_before, "no second thread");
    assert_eq!(first_inputs(&host, &card.id, "k-crash"), 1, "its task once");
    // Now final: a further retry is a plain duplicate answer.
    let third = host
        .mcp()
        .thread_launch(&me, keyed(dir.path(), "k-crash"))
        .await;
    let SurfaceResult::Ok { value, .. } = &third else {
        panic!("{third:?}")
    };
    assert_eq!(value["deduplicated"], json!(true));
    assert_eq!(value["threadId"], json!(card.id));
}

#[tokio::test]
async fn a_retry_after_a_crash_before_the_first_input_sends_it_once() {
    let (host, dir) = make_host().await;
    let me = person_caller(&host, dir.path(), "launcher-2", false);
    let args = keyed(dir.path(), "k-early");
    // What a first attempt that died after making its thread (before its input) leaves behind:
    // the reservation and the thread under the key's id.
    let key = format!("local:{}:k-early", me.thread_id);
    let fingerprint = {
        let mut unkeyed = args.clone();
        unkeyed.client_request_id = None;
        let json = serde_json::to_string(&unkeyed).unwrap();
        Sha256::digest(json.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let digest: String = Sha256::digest(format!("local-launch\n{key}").as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let id = ThreadId::new(format!("thr_{}", &digest[..32]));
    crate::core::commands::create_thread(
        &host,
        Some(id.clone()),
        NewThread {
            kind: ThreadKind::User,
            title: "Keyed".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &crate::core::bot_work_kind_tests::selection(),
                goat2_contracts::RuntimeMode::FullAccess,
                dir.path().display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    {
        let mut guard = host.mesh_state().remote_dispatch().state.lock().unwrap();
        guard.persisted.launch_receipts.insert(
            key,
            LaunchReceipt {
                fingerprint,
                response: json!({ "pending": true }),
                attachments: None,
            },
        );
    }
    assert_eq!(first_inputs(&host, &id, "k-early"), 0);
    let cards_before = host.store().cards().len();
    let retry = host.mcp().thread_launch(&me, args).await;
    assert_eq!(
        started_card(&host, &retry).id,
        id,
        "the thread the first attempt made"
    );
    assert_eq!(host.store().cards().len(), cards_before, "no second thread");
    assert_eq!(first_inputs(&host, &id, "k-early"), 1, "its task, once");
}

#[cfg(unix)]
#[tokio::test]
async fn a_reservation_that_cannot_be_written_makes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let (host, dir) = make_host().await;
    let me = person_caller(&host, dir.path(), "launcher-3", false);
    let state_dir = dir.path().join("remote-dispatch");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let cards_before = host.store().cards().len();
    let refused = host
        .mcp()
        .thread_launch(&me, keyed(dir.path(), "k-disk"))
        .await;
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let error = refused.error().unwrap_or_else(|| panic!("{refused:?}"));
    assert_eq!(error.reason, "not_available");
    assert!(error.retryable);
    assert_eq!(host.store().cards().len(), cards_before, "nothing was made");
    // With the disk back, the same key launches once.
    let ok = host
        .mcp()
        .thread_launch(&me, keyed(dir.path(), "k-disk"))
        .await;
    let card = started_card(&host, &ok);
    assert_eq!(first_inputs(&host, &card.id, "k-disk"), 1);
}
/// 2026-12-10 review r1: a keyed remote launch an origin from before the folder check reserved and
/// sent without a folder is retried toward the peer (which may hold its thread), never refused as if
/// nothing ran; a fresh key with the same arguments is refused before anything leaves.
#[tokio::test]
async fn a_folderless_remote_launch_reserved_before_the_check_is_still_reconciled() {
    let (host, dir) = make_host().await;
    let me = person_caller(&host, dir.path(), "launcher", false);
    let mut args = keyed(dir.path(), "k-old");
    args.host = Some("peer-elsewhere".into());
    args.cwd = None;
    let reason = |result: &SurfaceResult| match result {
        SurfaceResult::Error { error } => error.reason.clone(),
        other => panic!("expected an error, got {other:?}"),
    };
    let fresh = host.mcp().thread_launch(&me, args.clone()).await;
    assert_eq!(reason(&fresh), "remote_target_folder_required");

    let mut unkeyed = args.clone();
    unkeyed.client_request_id = None;
    host.mesh_state()
        .remote_dispatch()
        .state
        .lock()
        .unwrap()
        .persisted
        .launch_receipts
        .insert(
            format!("sent:{}:k-old", me.thread_id),
            LaunchReceipt {
                fingerprint: args_fingerprint(&unkeyed),
                response: json!({ "pending": true }),
                attachments: None,
            },
        );
    // No peer answers in this test: the retry got past the check and tried to reach it.
    let retry = host.mcp().thread_launch(&me, args).await;
    assert_ne!(reason(&retry), "remote_target_folder_required", "{retry:?}");
}
