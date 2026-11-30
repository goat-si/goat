//! Async coordination of durable merge-back receipts. No recovery claim is made here:
//! an older boot's active receipt needs fencing and thread-store evidence first.
#![allow(dead_code)] // The merge-back command will consume this component.

use std::sync::Arc;

use crate::mcp::{
    key_domains::merge_back::{self as domain, Boundary, Receipt, Rejection, Reservation, State},
    keys::{KeyStore, KeysHandle},
};

#[derive(Debug)]
pub(crate) enum ReceiptError {
    DurableUnavailable,
    Store(rusqlite::Error),
    Worker(tokio::task::JoinError),
    Stale,
}

#[derive(Debug)]
pub(crate) struct Reserved(Receipt);
#[derive(Debug)]
pub(crate) struct Admitting(Receipt);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Replay {
    Accepted { target_id: String, input_id: String },
    Rejected { code: Rejection },
}

#[derive(Debug)]
pub(crate) enum ReserveResult {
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

pub(crate) async fn reserve(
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
pub(crate) async fn admit(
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
pub(crate) async fn accept(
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
pub(crate) async fn reject_reserved(
    keys: &KeysHandle,
    reserved: Reserved,
    code: Rejection,
    now: i64,
) -> Result<(), ReceiptError> {
    reject(keys, reserved.0, code, now).await
}

/// Release the exact reservation only when the caller has not attempted admission.
pub(crate) async fn release(keys: &KeysHandle, reserved: Reserved) -> Result<(), ReceiptError> {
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
pub(crate) async fn release_admitting(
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

pub(crate) async fn reject_admitting(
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
pub(crate) async fn unresolved(
    keys: &KeysHandle,
    admitting: Admitting,
) -> Result<(), ReceiptError> {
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
