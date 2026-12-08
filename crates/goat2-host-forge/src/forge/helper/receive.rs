//! Response frame validation and routing to pending and late calls.

use super::*;

pub(super) fn receive_frame(generation: &Generation, bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let extras = usize::from(object.contains_key("pauses"))
        + usize::from(object.contains_key("quota"))
        + usize::from(object.contains_key("refusals"))
        + usize::from(object.contains_key("snapshotRevision"));
    if object.len() != 2 + extras || !object.contains_key("id") {
        return false;
    }
    let Some(id) = object
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0 && *id <= MAX_ID)
    else {
        return false;
    };
    let result = if let Some(result) = object.get("result") {
        Ok(result.clone())
    } else if let Some(error) = object.get("error").and_then(Value::as_object) {
        let code = error.get("code").and_then(Value::as_str);
        if error.get("message").and_then(Value::as_str).is_none()
            || !(error.len() == 2
                || (error.len() == 3
                    && code == Some("rate_limited")
                    && error.contains_key("retryAt"))
                || (error.len() == 3
                    && code == Some("result_unknown")
                    && error.contains_key("acceptedRuns")))
        {
            return false;
        }
        let retry_at = match error.get("retryAt") {
            None => None,
            Some(value) => match value
                .as_u64()
                .filter(|value| *value > 0 && *value <= MAX_ID)
            {
                Some(value) => Some(value),
                None => return false,
            },
        };
        let accepted_runs = match error.get("acceptedRuns") {
            None => None,
            Some(value) => match value.as_u64().filter(|value| *value <= 50) {
                Some(value) => Some(value as u8),
                None => return false,
            },
        };
        match code {
            Some("unavailable") => Err(ForgeError::Unavailable),
            Some("not_found") => Err(ForgeError::NotFound),
            Some("cancelled") => Err(ForgeError::Cancelled),
            Some("busy") => Err(ForgeError::Busy),
            Some("rate_limited") => Err(ForgeError::RateLimited { retry_at }),
            Some("unauthenticated") => Err(ForgeError::Unauthenticated),
            Some("forbidden") => Err(ForgeError::Forbidden),
            Some("write_precondition") => Err(ForgeError::WritePrecondition),
            Some("payload_too_large") => Err(ForgeError::PayloadTooLarge),
            Some("origin_viewer_unavailable") => Err(ForgeError::OriginViewerUnavailable),
            Some("checkout_unsupported") => Err(ForgeError::CheckoutUnsupported),
            Some("result_unknown") => Err(match accepted_runs {
                Some(accepted_runs) => ForgeError::PartialRerunUnknown { accepted_runs },
                None => ForgeError::Transport,
            }),
            Some("transport" | "bad_request") => Err(ForgeError::Transport),
            _ => return false,
        }
    } else {
        return false;
    };
    let answer = {
        let mut pending = generation.pending.lock().expect("forge pending poisoned");
        if let Some(call) = pending.calls.get(&id) {
            if !call.dispatched {
                return false;
            }
            let identity = call.identity.as_ref();
            let has_snapshot = object.contains_key("pauses")
                || object.contains_key("quota")
                || object.contains_key("snapshotRevision");
            let (apply_snapshot, revision) = if has_snapshot {
                let Some(identity) = identity else {
                    return false;
                };
                let Some(order) = snapshot_order(generation, identity, object) else {
                    return false;
                };
                order
            } else {
                (false, None)
            };
            if let Some(updates) = object.get("pauses") {
                let Some(identity) = call.identity.as_ref() else {
                    return false;
                };
                let Some(updates) = updates.as_array().filter(|items| items.len() <= 10) else {
                    return false;
                };
                let mut parsed = Vec::new();
                for update in updates {
                    let Some(update) = update.as_object().filter(|item| item.len() == 3) else {
                        return false;
                    };
                    if update.get("identity") != Some(&wire_identity(identity)) {
                        return false;
                    }
                    let Some(mechanism) = update
                        .get("mechanism")
                        .and_then(Value::as_str)
                        .and_then(PauseMechanism::parse)
                    else {
                        return false;
                    };
                    let Some(until) = update
                        .get("until")
                        .and_then(Value::as_u64)
                        .filter(|value| *value > 0 && *value <= MAX_ID)
                    else {
                        return false;
                    };
                    if parsed.iter().any(|(previous, _)| *previous == mechanism) {
                        return false;
                    }
                    parsed.push((mechanism, until));
                }
                if apply_snapshot {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut pauses = owner.pauses.lock().expect("forge pauses poisoned");
                    pauses.retain(|_, until| *until > epoch_ms());
                    if generation.retired.load(Ordering::SeqCst) {
                        return false;
                    }
                    let additional = parsed
                        .iter()
                        .filter(|(mechanism, until)| {
                            *until > epoch_ms()
                                && !pauses.contains_key(&(identity.clone(), *mechanism))
                        })
                        .count();
                    if pauses.len() + additional > 64 {
                        return false;
                    }
                    // The helper reports its whole current state for this credential: a pause it no
                    // longer reports was lifted (GitHub showed quota again). Requests sent before this
                    // answer carried the stored pauses, so the helper already applied them.
                    generation
                        .restored
                        .lock()
                        .expect("forge restored poisoned")
                        .insert(identity.clone());
                    pauses.retain(|(key, _), _| key != identity);
                    for (mechanism, until) in parsed {
                        if until > epoch_ms() {
                            pauses.insert((identity.clone(), mechanism), until);
                        }
                    }
                }
            }
            if let Some(report) = object.get("refusals") {
                let Some(identity) = call.identity.as_ref() else {
                    return false;
                };
                if !record_refusals(generation, identity, report) {
                    return false;
                }
            }
            if let Some(report) = object.get("quota") {
                let Some(identity) = call.identity.as_ref() else {
                    return false;
                };
                let Some(buckets) = parse_quota(report) else {
                    return false;
                };
                if apply_snapshot {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut quota = owner.quota.lock().expect("forge quota poisoned");
                    if quota.len() >= 64 && !quota.contains_key(identity) {
                        quota.clear();
                    }
                    quota.insert(
                        identity.clone(),
                        QuotaSeen {
                            buckets,
                            observed_at_ms: epoch_ms(),
                        },
                    );
                }
            }
            if apply_snapshot
                && has_snapshot
                && let Some(identity) = identity
                && !commit_snapshot_revision(generation, identity, revision, &pending)
            {
                return false;
            }
            Some(pending.calls.remove(&id).expect("pending call").answer)
        } else if let Some(late) = pending.late.remove(&id) {
            // Keep newly observed refusals from a canceled call. A repeated old report must not
            // resurrect a pause that a newer response has already cleared.
            if !late.dispatched {
                return false;
            }
            let has_snapshot = object.contains_key("pauses")
                || object.contains_key("quota")
                || object.contains_key("snapshotRevision");
            let (apply_snapshot, revision) = if has_snapshot {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let Some(order) = snapshot_order(generation, identity, object) else {
                    return false;
                };
                order
            } else {
                (false, None)
            };
            let mut fresh_refusal = false;
            if let Some(report) = object.get("refusals") {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let last = generation
                    .refusal_sequences
                    .lock()
                    .expect("forge refusal sequences poisoned")
                    .get(identity)
                    .copied()
                    .unwrap_or(0);
                fresh_refusal = report
                    .as_array()
                    .and_then(|items| items.last())
                    .and_then(|item| item.get("sequence"))
                    .and_then(Value::as_u64)
                    .is_some_and(|sequence| sequence > last);
                if !record_refusals(generation, identity, report) {
                    return false;
                }
            }
            if let Some(updates) = object.get("pauses") {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let Some(updates) = updates.as_array().filter(|items| items.len() <= 10) else {
                    return false;
                };
                let mut parsed = Vec::new();
                for update in updates {
                    let Some(update) = update.as_object().filter(|item| item.len() == 3) else {
                        return false;
                    };
                    if update.get("identity") != Some(&wire_identity(identity)) {
                        return false;
                    }
                    let Some(mechanism) = update
                        .get("mechanism")
                        .and_then(Value::as_str)
                        .and_then(PauseMechanism::parse)
                    else {
                        return false;
                    };
                    let Some(until) = update
                        .get("until")
                        .and_then(Value::as_u64)
                        .filter(|value| *value > 0 && *value <= MAX_ID)
                    else {
                        return false;
                    };
                    if parsed.iter().any(|(previous, _)| *previous == mechanism) {
                        return false;
                    }
                    parsed.push((mechanism, until));
                }
                if apply_snapshot && (revision.is_some() || fresh_refusal) {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut pauses = owner.pauses.lock().expect("forge pauses poisoned");
                    pauses.retain(|_, until| *until > epoch_ms());
                    if generation.retired.load(Ordering::SeqCst) {
                        return false;
                    }
                    let additional = parsed
                        .iter()
                        .filter(|(mechanism, until)| {
                            *until > epoch_ms()
                                && !pauses.contains_key(&(identity.clone(), *mechanism))
                        })
                        .count();
                    if pauses.len() + additional > 64 {
                        return false;
                    }
                    if revision.is_some() {
                        generation
                            .restored
                            .lock()
                            .expect("forge restored poisoned")
                            .insert(identity.clone());
                        pauses.retain(|(key, _), _| key != identity);
                    }
                    for (mechanism, until) in parsed {
                        if until > epoch_ms() {
                            let entry = pauses.entry((identity.clone(), mechanism)).or_default();
                            *entry = (*entry).max(until);
                        }
                    }
                }
            }
            if let Some(report) = object.get("quota") {
                let Some(identity) = late.identity.as_ref() else {
                    return false;
                };
                let Some(buckets) = parse_quota(report) else {
                    return false;
                };
                if apply_snapshot {
                    let Some(owner) = generation.owner.upgrade() else {
                        return false;
                    };
                    let mut quota = owner.quota.lock().expect("forge quota poisoned");
                    if quota.len() >= 64 && !quota.contains_key(identity) {
                        quota.clear();
                    }
                    quota.insert(
                        identity.clone(),
                        QuotaSeen {
                            buckets,
                            observed_at_ms: epoch_ms(),
                        },
                    );
                }
            }
            if apply_snapshot
                && has_snapshot
                && let Some(identity) = late.identity.as_ref()
                && !commit_snapshot_revision(generation, identity, revision, &pending)
            {
                return false;
            }
            if matches!(late.kind, LateKind::Cancel)
                && !matches!(&result, Ok(value) if value.as_object().is_some_and(|object| object.is_empty()))
            {
                return false;
            }
            None
        } else {
            return false;
        }
    };
    if let Some(answer) = answer {
        let _ = answer.send(result);
    }
    true
}
