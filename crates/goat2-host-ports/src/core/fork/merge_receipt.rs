//! Async coordination and fenced recovery of durable merge-back receipts.
#![allow(dead_code)] // The merge-back command will consume this component.

use std::sync::Arc;

use crate::store::ThreadStore;
use goat2_contracts::{Epoch, InputKind, LogEvent, LogLine, ThreadCursor, ThreadId};

use crate::mcp::{
    key_domains::merge_back::{self as domain, Boundary, Receipt, Rejection, Reservation, State},
    keys::{KeyStore, KeysHandle},
};

#[derive(Debug)]
pub enum ReceiptError {
    DurableUnavailable,
    Store(rusqlite::Error),
    Worker(tokio::task::JoinError),
    Stale,
}

#[derive(Debug)]
pub struct Reserved(Receipt);
#[derive(Debug)]
pub struct Admitting(Receipt);

#[derive(Debug, PartialEq, Eq)]
pub enum Replay {
    Accepted { target_id: String, input_id: String },
    Rejected { code: Rejection },
}

#[derive(Debug)]
pub enum ReserveResult {
    Fresh(Reserved),
    Replay(Replay),
    Conflict,
    /// An active receipt cannot authorize another admission, regardless of its boot.
    Unknown,
}

fn durable(keys: &KeysHandle) -> Result<Arc<KeyStore>, ReceiptError> {
    keys.durable()
        .cloned()
        .ok_or(ReceiptError::DurableUnavailable)
}

async fn run<T: Send + 'static>(
    store: Arc<KeyStore>,
    operation: impl FnOnce(&KeyStore) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T, ReceiptError> {
    tokio::task::spawn_blocking(move || operation(&store))
        .await
        .map_err(ReceiptError::Worker)?
        .map_err(ReceiptError::Store)
}

// A previous boot is fenced by host restart. A checked scan also verifies the log incarnation
// and its complete range; errors or mismatched epochs leave the receipt unknown.
fn reconcile_row(
    keys: &KeyStore,
    threads: &dyn ThreadStore,
    row: &Receipt,
    target: Option<&ThreadId>,
    now: i64,
) -> rusqlite::Result<()> {
    if row.boot == keys.boot() {
        return Ok(());
    }
    if matches!(row.state, State::Reserved) {
        domain::release_prior(keys, row, false)?;
        return Ok(());
    }
    let boundary = match &row.state {
        State::Admitting { boundary } | State::Unresolved { boundary } => boundary,
        _ => return Ok(()),
    };
    let Some(target) = target else {
        return Ok(());
    };
    match threads.card_checked(target) {
        Ok(None) => {
            domain::release_prior(keys, row, true)?;
        }
        Ok(Some(card)) if card.epoch.as_str() == boundary.epoch => {
            let lower = ThreadCursor {
                epoch: Epoch::new(boundary.epoch.clone()),
                seq: boundary.lower_seq,
            };
            let Ok((_, lines)) = threads.recovery_scan(target, &lower) else {
                return Ok(());
            };
            let mut found = None;
            for raw in lines {
                let Ok(line) = serde_json::from_slice::<LogLine>(&raw) else {
                    return Ok(());
                };
                if let LogEvent::InputAccepted(input) = line.event
                    && input.kind == Some(InputKind::MergeBack)
                    && domain::key(&input.client_request_id) == row.key
                {
                    found = Some(input.input_id.to_string());
                    break;
                }
            }
            if let Some(input_id) = found {
                domain::accept(keys, row, target.to_string(), input_id, now)?;
            } else {
                domain::release_prior(keys, row, true)?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub async fn reconcile_retry(
    keys: &KeysHandle,
    threads: Arc<dyn ThreadStore>,
    request: String,
    source: String,
    target: String,
    run_id: Option<String>,
    now: i64,
) -> Result<(), ReceiptError> {
    run(durable(keys)?, move |store| {
        let Some(row) = domain::lookup(store, &domain::key(&request))? else {
            return Ok(());
        };
        if row.digest == domain::digest(store, &source, &target, run_id.as_deref()) {
            reconcile_row(
                store,
                threads.as_ref(),
                &row,
                Some(&ThreadId::new(target)),
                now,
            )?;
        }
        Ok(())
    })
    .await
}

pub async fn reconcile_startup(
    keys: &KeysHandle,
    threads: Arc<dyn ThreadStore>,
    now: i64,
) -> Result<(), ReceiptError> {
    let Some(store) = keys.durable().cloned() else {
        return Ok(());
    };
    run(store, move |store| {
        for row in domain::active(store)? {
            let target = match &row.state {
                State::Admitting { boundary } | State::Unresolved { boundary } => {
                    let mut candidates = threads
                        .cards()
                        .into_iter()
                        .filter(|c| c.epoch.as_str() == boundary.epoch);
                    let first = candidates.next();
                    if candidates.next().is_none() {
                        first.map(|c| c.id)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            reconcile_row(store, threads.as_ref(), &row, target.as_ref(), now)?;
        }
        Ok(())
    })
    .await
}

pub async fn reserve(
    keys: &KeysHandle,
    request_id: String,
    source: String,
    target: String,
    run_id: Option<String>,
    now: i64,
) -> Result<ReserveResult, ReceiptError> {
    run(durable(keys)?, move |store| {
        let key = domain::key(&request_id);
        let digest = domain::digest(store, &source, &target, run_id.as_deref());
        Ok(match domain::reserve_digest(store, key, digest, now)? {
            Reservation::Fresh(row) => ReserveResult::Fresh(Reserved(row)),
            Reservation::Conflict => ReserveResult::Conflict,
            Reservation::Existing(row) => match row.state {
                State::Accepted {
                    target_id,
                    input_id,
                    ..
                } => ReserveResult::Replay(Replay::Accepted {
                    target_id,
                    input_id,
                }),
                State::Rejected { code, .. } => ReserveResult::Replay(Replay::Rejected { code }),
                State::Reserved | State::Admitting { .. } | State::Unresolved { .. } => {
                    ReserveResult::Unknown
                }
            },
        })
    })
    .await
}

/// Only a successful durable CAS yields a token authorizing the checked append.
pub async fn admit(
    keys: &KeysHandle,
    reserved: Reserved,
    boundary: Boundary,
) -> Result<Admitting, ReceiptError> {
    run(durable(keys)?, move |store| {
        if !domain::admit(store, &reserved.0, boundary.clone())? {
            return Ok(None);
        }
        let mut row = reserved.0;
        row.state = State::Admitting { boundary };
        Ok(Some(Admitting(row)))
    })
    .await?
    .ok_or(ReceiptError::Stale)
}

/// Call only after a verified append; a failure leaves the durable outcome uncertain.
pub async fn accept(
    keys: &KeysHandle,
    admitting: Admitting,
    target_id: String,
    input_id: String,
    now: i64,
) -> Result<(), ReceiptError> {
    let changed = run(durable(keys)?, move |store| {
        domain::accept(store, &admitting.0, target_id, input_id, now)
    })
    .await?;
    if changed {
        Ok(())
    } else {
        Err(ReceiptError::Stale)
    }
}

/// Call only when no append has been proven, before admission or after a refusal.
pub async fn reject_reserved(
    keys: &KeysHandle,
    reserved: Reserved,
    code: Rejection,
    now: i64,
) -> Result<(), ReceiptError> {
    reject(keys, reserved.0, code, now).await
}

/// Release the exact reservation only when the caller has not attempted admission.
pub async fn release(keys: &KeysHandle, reserved: Reserved) -> Result<(), ReceiptError> {
    let changed = run(durable(keys)?, move |store| {
        domain::release(store, &reserved.0)
    })
    .await?;
    if changed {
        Ok(())
    } else {
        Err(ReceiptError::Stale)
    }
}

/// Release after the actor proves that a passing refusal applied nothing.
pub async fn release_admitting(
    keys: &KeysHandle,
    admitting: Admitting,
) -> Result<(), ReceiptError> {
    let changed = run(durable(keys)?, move |store| {
        domain::release_admitting(store, &admitting.0)
    })
    .await?;
    if changed {
        Ok(())
    } else {
        Err(ReceiptError::Stale)
    }
}

pub async fn reject_admitting(
    keys: &KeysHandle,
    admitting: Admitting,
    code: Rejection,
    now: i64,
) -> Result<(), ReceiptError> {
    reject(keys, admitting.0, code, now).await
}

async fn reject(
    keys: &KeysHandle,
    row: Receipt,
    code: Rejection,
    now: i64,
) -> Result<(), ReceiptError> {
    let changed = run(durable(keys)?, move |store| {
        domain::reject(store, &row, code, now)
    })
    .await?;
    if changed {
        Ok(())
    } else {
        Err(ReceiptError::Stale)
    }
}

/// Preserve uncertainty after an append whose outcome could not be verified.
pub async fn unresolved(keys: &KeysHandle, admitting: Admitting) -> Result<(), ReceiptError> {
    let changed = run(durable(keys)?, move |store| {
        domain::unresolved(store, &admitting.0)
    })
    .await?;
    if changed {
        Ok(())
    } else {
        Err(ReceiptError::Stale)
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use crate::mcp::keys::{KeyStore, Keys};

    #[tokio::test]
    async fn merge_receipt_recovers_prior_boot_with_checked_log() {
        use crate::store::LaneAStore;
        use goat2_contracts::{
            FollowUpMode, InputAccepted, InputMode, InputSource, ThreadCreated, ThreadKind,
        };
        let dir = tempfile::tempdir().unwrap();
        let (threads, _) = LaneAStore::open(dir.path()).unwrap();
        let threads = Arc::new(threads);
        let example: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
            "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        let target = ThreadId::new("target");
        threads
            .create(
                &target,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "target".into(),
                    project_id: None,
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: example.engine,
                    follow_up_mode: FollowUpMode::Followup,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let cursor = threads.recovery_boundary(&target).unwrap();
        let keys = handle(dir.path());
        for id in ["found", "absent"] {
            let ReserveResult::Fresh(row) = request(&keys, id, "target").await else {
                panic!()
            };
            admit(
                &keys,
                row,
                Boundary {
                    epoch: cursor.epoch.to_string(),
                    lower_seq: cursor.seq,
                    incarnation: cursor.epoch.to_string(),
                },
            )
            .await
            .unwrap();
        }
        let ReserveResult::Fresh(_reserved) = request(&keys, "reserved", "target").await else {
            panic!()
        };
        reconcile_startup(&keys, threads.clone(), 9).await.unwrap();
        assert!(matches!(
            request(&keys, "absent", "target").await,
            ReserveResult::Unknown
        ));
        assert!(matches!(
            request(&keys, "reserved", "target").await,
            ReserveResult::Unknown
        ));
        threads
            .append(
                &target,
                vec![LogEvent::InputAccepted(InputAccepted {
                    input_id: "input".into(),
                    from: InputSource::System,
                    mode: InputMode::Followup,
                    text: "merge".into(),
                    attachments: vec![],
                    context_records: vec![],
                    client_request_id: "found".into(),
                    created_by: None,
                    sender_thread_id: None,
                    creation_source: None,
                    kind: Some(InputKind::MergeBack),
                    source: Some(goat2_contracts::MergeBackSource {
                        thread_id: "source".into(),
                        epoch: cursor.epoch.clone(),
                        seq: cursor.seq,
                        run_id: None,
                    }),
                    request_hash: Some(domain::digest(
                        keys.durable().unwrap(),
                        "source",
                        "target",
                        None,
                    )),
                    starts_run: false,
                    model_override: None,
                    quoted_message: None,
                    trigger: None,
                })],
            )
            .unwrap();
        drop(keys);
        let keys = handle(dir.path());
        reconcile_retry(
            &keys,
            threads.clone(),
            "absent".into(),
            "source".into(),
            "wrong-target".into(),
            None,
            10,
        )
        .await
        .unwrap();
        assert!(matches!(
            request(&keys, "absent", "wrong-target").await,
            ReserveResult::Conflict
        ));
        reconcile_retry(
            &keys,
            threads.clone(),
            "found".into(),
            "source".into(),
            "target".into(),
            None,
            10,
        )
        .await
        .unwrap();
        assert!(
            matches!(request(&keys, "found", "target").await, ReserveResult::Replay(Replay::Accepted { input_id, .. }) if input_id == "input")
        );
        reconcile_startup(&keys, threads.clone(), 10).await.unwrap();
        assert!(
            matches!(request(&keys, "found", "target").await, ReserveResult::Replay(Replay::Accepted { input_id, .. }) if input_id == "input")
        );
        assert!(matches!(
            request(&keys, "absent", "target").await,
            ReserveResult::Fresh(_)
        ));
        assert!(matches!(
            request(&keys, "reserved", "target").await,
            ReserveResult::Fresh(_)
        ));
    }

    fn handle(path: &std::path::Path) -> KeysHandle {
        KeysHandle(Keys::Durable(Arc::new(KeyStore::open(path, 0).unwrap())))
    }
    fn boundary() -> Boundary {
        let epoch = "123e4567-e89b-42d3-a456-426614174000".to_string();
        Boundary {
            epoch: epoch.clone(),
            lower_seq: 1,
            incarnation: epoch,
        }
    }
    async fn request(keys: &KeysHandle, id: &str, target: &str) -> ReserveResult {
        reserve(keys, id.into(), "source".into(), target.into(), None, 1)
            .await
            .unwrap()
    }
    #[tokio::test]
    async fn merge_receipt_replay_conflict_and_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let keys = handle(dir.path());
        let ReserveResult::Fresh(first) = request(&keys, "one", "target").await else {
            panic!()
        };
        let active = admit(&keys, first, boundary()).await.unwrap();
        accept(&keys, active, "target".into(), "input".into(), 2)
            .await
            .unwrap();
        assert!(matches!(
            request(&keys, "one", "other").await,
            ReserveResult::Conflict
        ));
        drop(keys);
        let keys = handle(dir.path());
        assert!(
            matches!(request(&keys, "one", "target").await, ReserveResult::Replay(Replay::Accepted { target_id, input_id }) if target_id == "target" && input_id == "input")
        );
        let ReserveResult::Fresh(second) = request(&keys, "two", "target").await else {
            panic!()
        };
        let active = admit(&keys, second, boundary()).await.unwrap();
        unresolved(&keys, active).await.unwrap();
        assert!(matches!(
            request(&keys, "two", "target").await,
            ReserveResult::Unknown
        ));
        drop(keys);
        let keys = handle(dir.path());
        assert!(matches!(
            request(&keys, "two", "target").await,
            ReserveResult::Unknown
        ));
        let ReserveResult::Fresh(third) = request(&keys, "three", "target").await else {
            panic!()
        };
        reject_reserved(&keys, third, Rejection::InvalidSource, 3)
            .await
            .unwrap();
        assert!(matches!(
            request(&keys, "three", "target").await,
            ReserveResult::Replay(Replay::Rejected {
                code: Rejection::InvalidSource
            })
        ));
        let memory = KeysHandle(Keys::Memory);
        assert!(matches!(
            reserve(&memory, "id".into(), "s".into(), "t".into(), None, 0).await,
            Err(ReceiptError::DurableUnavailable)
        ));
    }

    #[tokio::test]
    async fn merge_receipt_release_retries_and_expiry_is_checked() {
        let dir = tempfile::tempdir().unwrap();
        let keys = handle(dir.path());
        let ReserveResult::Fresh(first) = request(&keys, "retry", "target").await else {
            panic!()
        };
        release(&keys, first).await.unwrap();
        let ReserveResult::Fresh(retry) = request(&keys, "retry", "target").await else {
            panic!()
        };
        let admitting = admit(&keys, retry, boundary()).await.unwrap();
        accept(&keys, admitting, "target".into(), "input".into(), 10)
            .await
            .unwrap();
        let reserve_at = |now| {
            reserve(
                &keys,
                "retry".into(),
                "source".into(),
                "target".into(),
                None,
                now,
            )
        };
        let week = 7 * 24 * 60 * 60 * 1000;
        assert!(matches!(
            reserve_at(10 + week - 1).await.unwrap(),
            ReserveResult::Replay(_)
        ));
        assert!(matches!(
            reserve_at(10 + week).await.unwrap(),
            ReserveResult::Fresh(_)
        ));
    }
}
