//! Independent checks for the real-host mesh observer.

use serde::Deserialize;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dial {
    pub started_ms: u64,
    pub connected_ms: Option<u64>,
    pub failed_ms: Option<u64>,
    /// The host dial gate's order (goat2 7751d5cb066, goat2-mesh link.rs `DialRecord`): one counter
    /// for the whole host; a dial holds a slot over [started_seq, released_seq).
    #[serde(default)]
    pub started_seq: Option<u64>,
    #[serde(default)]
    pub ended_seq: Option<u64>,
    #[serde(default)]
    pub released_seq: Option<u64>,
}

/// The exact most slots held at once from the gate's order, when every dial carries it: `None`
/// when no dial does (fall back to the millisecond bounds), an error for mixed or impossible order.
/// A dial without `released_seq` still holds its slot at the end of the history.
/// Since goat2 b95bf1705fd the host writes `releasedSeq` as soon as its gate frees the slot (also by
/// the 5 s hold while the open is pending), before `endedSeq` if need be, and every start, end and
/// release value comes from one host-wide counter: a dial without `releasedSeq` still holds its slot,
/// and a repeated value is impossible evidence (it could hide an overlap), so it fails.
pub fn exact_slots<'a>(dials: impl IntoIterator<Item = &'a Dial>) -> Option<Result<usize, String>> {
    let dials: Vec<&Dial> = dials.into_iter().collect();
    let carries = dials
        .iter()
        .filter(|d| d.started_seq.is_some() || d.ended_seq.is_some() || d.released_seq.is_some())
        .count();
    if carries == 0 {
        return None;
    }
    let with = dials.iter().filter(|d| d.started_seq.is_some()).count();
    if with != dials.len() {
        return Some(Err(format!(
            "{with} of {} dials carry startedSeq ({carries} carry some gate order)",
            dials.len()
        )));
    }
    let mut events = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for d in &dials {
        let start = d.started_seq.unwrap_or_default();
        for v in [Some(start), d.ended_seq, d.released_seq]
            .into_iter()
            .flatten()
        {
            if !seen.insert(v) {
                return Some(Err(format!(
                    "gate order value {v} appears twice (one host-wide counter)"
                )));
            }
        }
        if d.ended_seq.is_some_and(|e| e <= start) || d.released_seq.is_some_and(|r| r <= start) {
            return Some(Err(format!(
                "a dial ends or is released before seq {start}"
            )));
        }
        if d.ended_seq.is_some() && d.released_seq.is_none() {
            return Some(Err(format!(
                "the dial started at seq {start} ended but has no releasedSeq"
            )));
        }
        // Releases sort before starts at the same value: the slot is held over [start, release).
        events.push((start, 1_i64));
        if let Some(r) = d.released_seq {
            events.push((r, -1));
        }
    }
    events.sort_unstable();
    let (mut held, mut most) = (0_i64, 0_i64);
    for (_, delta) in events {
        held += delta;
        most = most.max(held);
    }
    Some(Ok(most as usize))
}

/// The exact check: the host's own maximum and the recount from the gate order, both <= 4.
pub fn check_exact_dial_limit(reported_max: u64, exact: usize) -> Result<(), String> {
    if reported_max > 4 || exact > 4 {
        return Err(format!(
            "dial limit exceeded (host {reported_max}, gate order {exact})"
        ));
    }
    Ok(())
}

/// Minimum and maximum overlap consistent with millisecond timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialBounds {
    pub lower: usize,
    pub upper: usize,
}

pub fn check_dial_limit(reported_max: u64, bounds: DialBounds) -> Result<(), String> {
    if reported_max > 4 || bounds.lower > 4 {
        return Err(format!(
            "dial limit exceeded (host {reported_max}, lower {}, upper {})",
            bounds.lower, bounds.upper
        ));
    }
    if bounds.upper > 4 {
        return Err(format!(
            "inconclusive at 1 ms resolution (lower {}, upper {})",
            bounds.lower, bounds.upper
        ));
    }
    Ok(())
}

/// Bounds include zero-duration dials and expire pending slots after five seconds.
pub fn dial_overlap<'a>(
    dials: impl IntoIterator<Item = &'a Dial>,
    now: u64,
) -> Result<DialBounds, String> {
    let mut times = std::collections::BTreeMap::<u64, (usize, usize, usize)>::new();
    let mut count = 0;
    for dial in dials {
        count += 1;
        if dial.started_ms > now {
            return Err("dial starts after observation time".into());
        }
        if dial.connected_ms.is_some() && dial.failed_ms.is_some() {
            return Err("dial has both a connection and a failure".into());
        }
        let end = dial.connected_ms.or(dial.failed_ms).unwrap_or(now);
        if end < dial.started_ms || end > now {
            return Err("dial end is outside observation window".into());
        }
        let end = end.min(dial.started_ms.saturating_add(5_000));
        if end == dial.started_ms {
            times.entry(end).or_default().2 += 1;
        } else {
            times.entry(dial.started_ms).or_default().0 += 1;
            times.entry(end).or_default().1 += 1;
        }
    }
    if count == 0 {
        return Err("empty dial history".into());
    }
    let (mut active, mut lower, mut upper) = (0_usize, 0_usize, 0_usize);
    for (_, (starts, ends, instant)) in times {
        upper = upper.max(active + starts + instant);
        lower = lower.max(active);
        active = active.checked_sub(ends).ok_or("invalid dial events")?;
        lower = lower.max(active + starts.max(usize::from(instant > 0)));
        active += starts;
    }
    Ok(DialBounds { lower, upper })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(started_ms: u64) -> Dial {
        Dial {
            started_ms,
            connected_ms: None,
            failed_ms: None,
            ..Default::default()
        }
    }

    #[test]
    fn four_pass_and_five_fail() {
        let dials: Vec<_> = (0..5).map(|_| pending(1)).collect();
        assert_eq!(
            dial_overlap(&dials[..4], 100),
            Ok(DialBounds { lower: 4, upper: 4 })
        );
        assert_eq!(
            dial_overlap(&dials, 100),
            Ok(DialBounds { lower: 5, upper: 5 })
        );
        assert!(dial_overlap(&dials, 100).unwrap().lower > 4);
        assert_eq!(
            check_dial_limit(4, dial_overlap(&dials[..4], 100).unwrap()),
            Ok(())
        );
        assert!(check_dial_limit(5, dial_overlap(&dials[..4], 100).unwrap()).is_err());
        assert!(check_dial_limit(4, dial_overlap(&dials, 100).unwrap()).is_err());
    }

    #[test]
    fn pending_dial_releases_slot_after_five_seconds() {
        let mut dials = vec![pending(0)];
        dials.extend((0..4).map(|_| pending(6_000)));
        assert_eq!(
            dial_overlap(&dials, 8_000),
            Ok(DialBounds { lower: 4, upper: 4 })
        );
        for dial in &mut dials[1..] {
            dial.started_ms = 4_000;
        }
        assert_eq!(
            dial_overlap(&dials, 8_000),
            Ok(DialBounds { lower: 5, upper: 5 })
        );
    }

    #[test]
    fn missing_or_invalid_history_fails() {
        assert!(dial_overlap(&[], 10).is_err());
        assert!(dial_overlap(&[pending(11)], 10).is_err());
        assert!(
            dial_overlap(
                &[Dial {
                    started_ms: 5,
                    connected_ms: Some(4),
                    failed_ms: None,
                    ..Default::default()
                }],
                10
            )
            .is_err()
        );
    }

    #[test]
    fn millisecond_ties_never_hide_a_possible_fifth_dial() {
        let dial = |start, end| Dial {
            started_ms: start,
            connected_ms: Some(end),
            failed_ms: None,
            ..Default::default()
        };
        let zero: Vec<_> = (0..5).map(|_| dial(1, 1)).collect();
        let bounds = dial_overlap(&zero, 30).unwrap();
        assert_eq!(bounds, DialBounds { lower: 1, upper: 5 });
        assert!(check_dial_limit(4, bounds).is_err());
        let mut dials: Vec<_> = (0..4).map(|_| dial(1, 10)).collect();
        dials.push(dial(10, 20));
        let bounds = dial_overlap(&dials, 30).unwrap();
        assert_eq!(bounds, DialBounds { lower: 4, upper: 5 });
        assert_eq!(
            check_dial_limit(4, bounds).unwrap_err(),
            "inconclusive at 1 ms resolution (lower 4, upper 5)"
        );
        dials[4] = dial(11, 20);
        assert!(check_dial_limit(4, dial_overlap(&dials, 30).unwrap()).is_ok());
        dials[4] = dial(1, 10);
        assert_eq!(dial_overlap(&dials, 30).unwrap().lower, 5);
        assert!(
            check_dial_limit(4, dial_overlap(&dials, 30).unwrap())
                .unwrap_err()
                .contains("exceeded")
        );
    }

    /// goat2 7751d5cb066: with the gate's order on every dial the recount is exact, so a
    /// millisecond tie no longer makes the result inconclusive.
    #[test]
    fn the_gate_order_gives_an_exact_count() {
        let seq = |start, release: Option<u64>| Dial {
            started_ms: 1,
            connected_ms: Some(1),
            started_seq: Some(start),
            released_seq: release,
            ..Default::default()
        };
        // Four slots, then a handover: the fifth starts after one is released. Same ms, exact 4.
        let mut dials: Vec<_> = (0..4).map(|i| seq(i, Some(10 + i))).collect();
        dials.push(seq(14, Some(20)));
        assert_eq!(exact_slots(&dials), Some(Ok(4)));
        assert!(check_exact_dial_limit(4, 4).is_ok());
        // The fifth starts before any release: 5.
        dials[4] = seq(5, Some(20));
        assert_eq!(exact_slots(&dials), Some(Ok(5)));
        assert!(check_exact_dial_limit(4, 5).is_err());
        assert!(check_exact_dial_limit(5, 4).is_err());
        // A pending dial (never released) keeps its slot.
        let pending: Vec<_> = (0..5).map(|i| seq(i, None)).collect();
        assert_eq!(exact_slots(&pending), Some(Ok(5)));
        // Mixed or impossible order is an error, never a count.
        let mut mixed: Vec<_> = (0..2).map(|i| seq(i, Some(10 + i))).collect();
        mixed.push(Dial {
            started_ms: 1,
            connected_ms: Some(2),
            ..Default::default()
        });
        assert!(matches!(exact_slots(&mixed), Some(Err(_))));
        assert!(matches!(exact_slots(&[seq(5, Some(5))]), Some(Err(_))));
        // No order at all: the millisecond bounds apply.
        assert_eq!(exact_slots(&[pending_ms()]), None);
        // Review of 1f76dd6: an end or release without a start is not "no order" (it never falls
        // back to the millisecond bounds); an end without its release is inconsistent.
        let release_only = Dial {
            started_ms: 1,
            released_seq: Some(3),
            ..Default::default()
        };
        assert!(matches!(exact_slots(&[release_only]), Some(Err(_))));
        let ended_unreleased = Dial {
            started_ms: 1,
            started_seq: Some(1),
            ended_seq: Some(2),
            ..Default::default()
        };
        assert!(matches!(exact_slots(&[ended_unreleased]), Some(Err(_))));
        // Since goat2 b95bf1705fd: a dial without releasedSeq holds its slot however long it has
        // been pending (the host writes the release when the 5 s hold frees it), and the release
        // may come before the end.
        let pending_long = Dial {
            started_ms: 1,
            started_seq: Some(1),
            ..Default::default()
        };
        assert_eq!(exact_slots(&[pending_long]), Some(Ok(1)));
        let held_then_ended = Dial {
            started_ms: 1,
            started_seq: Some(1),
            released_seq: Some(2),
            ended_seq: Some(3),
            ..Default::default()
        };
        assert_eq!(exact_slots(&[held_then_ended]), Some(Ok(1)));
        // Review of 83b987c: one host-wide counter, so a repeated value is impossible evidence. Here
        // the 5th dial's start reuses a release value; deduplicated, it would read as a handover.
        let mut dup: Vec<_> = (0..4).map(|i| seq(i, Some(10 + i))).collect();
        dup.push(seq(10, Some(20)));
        assert!(matches!(exact_slots(&dup), Some(Err(e)) if e.contains("twice")));
    }

    fn pending_ms() -> Dial {
        pending(1)
    }
}

/// Inputs collected by the observer. The map holds its latest value for each card.
#[derive(Debug, Default)]
pub struct Observation {
    pub cards: std::collections::HashMap<String, Option<String>>,
    pub frames_seen: u64,
    pub resets: u64,
    pub churn_changes: u64,
    pub churn_start_ms: Option<u64>,
    pub churn_end_ms: Option<u64>,
    pub drop_start_ms: Option<u64>,
    pub drop_end_ms: Option<u64>,
    pub drop_frames: u64,
    pub drop_resets: u64,
    pub drop_changes: u64,
    /// Each post-recovery change the runner counted: (machine node id, the card's updatedAt as the
    /// fake remote stamped it). The gate keeps only those generated after that machine's own drop.
    pub drop_change_stamps: Vec<(String, String)>,
}

/// Evaluate independently against raw host and remote metrics. Missing data always fails.
pub fn evaluate(
    host: Option<&serde_json::Value>,
    remotes: Option<&serde_json::Value>,
    obs: &Observation,
    now: u64,
) -> super::gate::Evaluation {
    use super::gate::{Evaluation, Gate};
    use std::collections::{BTreeMap, BTreeSet};
    let ids: BTreeSet<String> = (1..=30).map(|n| format!("mesh30-machine-{n:02}")).collect();
    let machines = host
        .and_then(|h| h.get("machines"))
        .and_then(|v| v.as_array());
    let valid_machines = machines.filter(|m| m.len() == 30).is_some_and(|m| {
        let found: BTreeSet<_> = m
            .iter()
            .filter_map(|v| v.get("nodeId")?.as_str())
            .map(str::to_owned)
            .collect();
        found == ids
            && m.iter()
                .all(|v| v.get("synced").and_then(|v| v.as_bool()) == Some(true))
    });
    let mut counts = BTreeMap::<String, usize>::new();
    for machine in obs.cards.values().flatten() {
        *counts.entry(machine.clone()).or_default() += 1;
    }
    // The fake remotes have a reserved thread-id prefix; it lets us distinguish a malformed
    // unstamped remote card from a legitimate local host card.
    let unstamped_remote = obs
        .cards
        .iter()
        .filter(|(id, machine)| id.starts_with("mesh30-m") && machine.is_none())
        .count();
    let local_cards = obs
        .cards
        .iter()
        .filter(|(id, machine)| !id.starts_with("mesh30-m") && machine.is_none())
        .count();
    let remote_cards: usize = counts.values().sum();
    let cards_ok = remote_cards == 10_000
        && unstamped_remote == 0
        && counts.keys().cloned().collect::<BTreeSet<_>>() == ids
        && counts.values().all(|n| *n == 333 || *n == 334);
    let churn_ok = obs.churn_changes > 0
        && matches!((obs.churn_start_ms, obs.churn_end_ms), (Some(a), Some(b)) if b > a);
    let resets_ok = obs.frames_seen > 0 && obs.resets == 0;
    let histories: Option<Vec<Dial>> = machines.and_then(|ms| {
        let mut all = Vec::new();
        for m in ms {
            let history = m.get("history")?.as_array()?;
            if history.is_empty() {
                return None;
            }
            for dial in history {
                all.push(serde_json::from_value(dial.clone()).ok()?);
            }
        }
        Some(all)
    });
    // R-D: each machine reports `dials` (total since its link started) beside the last 32 in
    // `history`. A shorter history has lost its oldest dials, so an overlap among them can't be
    // recounted: the gate says so and fails rather than recount a partial history.
    let truncated: Vec<String> = machines
        .map(|ms| {
            ms.iter()
                .filter_map(|m| {
                    let kept = m.get("history")?.as_array()?.len() as u64;
                    match m.get("dials").and_then(|v| v.as_u64()) {
                        Some(total) if total == kept => None,
                        total => Some(format!(
                            "{} dials {} history {kept}",
                            m.get("nodeId").and_then(|v| v.as_str()).unwrap_or("?"),
                            total.map_or("missing".to_owned(), |t| t.to_string())
                        )),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let reported = host
        .and_then(|h| h.get("maxDialsInFlight"))
        .and_then(|v| v.as_u64());
    let overlap_checked = histories.as_ref().map(|d| dial_overlap(d, now));
    let overlap = overlap_checked
        .as_ref()
        .and_then(|r| r.as_ref().ok().copied());
    // The exact count still needs valid timestamps (review of 83b987c): an invalid history is
    // refused on either path.
    let exact = histories.as_deref().and_then(exact_slots).map(|r| {
        r.and_then(|n| match &overlap_checked {
            Some(Err(e)) => Err(format!("invalid dial timestamps: {e}")),
            _ => Ok(n),
        })
    });
    let dial_result = match (reported, &exact) {
        _ if !truncated.is_empty() => Err(format!(
            "dial history incomplete, can't recount: {}",
            truncated.join(", ")
        )),
        (None, _) => Err("missing host maximum".to_owned()),
        (Some(max), Some(Ok(n))) => check_exact_dial_limit(max, *n),
        (Some(_), Some(Err(e))) => Err(e.clone()),
        (Some(max), None) => overlap
            .ok_or_else(|| "missing dial history".to_owned())
            .and_then(|bounds| check_dial_limit(max, bounds)),
    };
    let dial_ok = valid_machines && dial_result.is_ok();
    let events = remotes
        .and_then(|v| v.get("events"))
        .and_then(|v| v.as_array());
    let first_ok = events.is_some_and(|events| {
        let mut first = BTreeMap::new();
        for event in events {
            if event.get("kind").and_then(|x| x.as_str()) == Some("subscribe")
                && let Some(id) = event.get("nodeId").and_then(|x| x.as_str())
            {
                first
                    .entry(id.to_owned())
                    .or_insert_with(|| event.get("after"));
            }
        }
        first.keys().cloned().collect::<BTreeSet<_>>() == ids
            && first.values().all(|v| v.is_some_and(|v| v.is_null()))
    });
    let gate = |name: &str, pass, detail: String| Gate {
        name: name.into(),
        pass,
        detail,
    };
    let gates = vec![
        gate(
            "machines synced",
            valid_machines,
            format!("{} machine records", machines.map_or(0, Vec::len)),
        ),
        gate(
            "observer cards",
            cards_ok,
            format!(
                "{remote_cards} remote cards, {local_cards} local cards, {unstamped_remote} unstamped remote cards, {} machines",
                counts.len()
            ),
        ),
        gate(
            "live churn",
            churn_ok,
            format!("{} changes", obs.churn_changes),
        ),
        gate(
            "no resets",
            resets_ok,
            format!("{} frames, {} resets", obs.frames_seen, obs.resets),
        ),
        gate(
            "dial limit",
            dial_ok,
            dial_result
                .err()
                .unwrap_or_else(|| format!("reported {reported:?}, bounds {overlap:?}")),
        ),
        gate(
            "first subscribe has no cursor",
            first_ok,
            "every machine must have a first subscribe with null after".into(),
        ),
    ];
    Evaluation {
        pass: gates.iter().all(|g| g.pass),
        gates,
        numbers: serde_json::json!({"hostMaxDialsInFlight": reported, "dialSlotsExact": exact.as_ref().and_then(|r| r.as_ref().ok()), "dialOverlapLower": overlap.map(|b| b.lower), "dialOverlapUpper": overlap.map(|b| b.upper), "cardsPerMachine": counts, "remoteCards": remote_cards, "localCards": local_cards, "unstampedRemoteCards": unstamped_remote}),
    }
}

/// An event's time in whole ms. The fake remotes write fractional ms (`metrics::now_ms` is an
/// f64); reading them as integers made every real event look timeless (review of ead4e95).
fn event_ms(e: &serde_json::Value) -> Option<u64> {
    e.get("at")
        .and_then(|v| v.as_f64())
        .filter(|f| f.is_finite() && *f >= 0.0)
        .map(|f| f as u64)
}

/// Add the drop-phase gates to the A1 evaluation; both snapshots independently recount dials.
pub fn evaluate_drop(
    boot: Option<&serde_json::Value>,
    final_host: Option<&serde_json::Value>,
    remotes: Option<&serde_json::Value>,
    obs: &Observation,
    now: u64,
) -> super::gate::Evaluation {
    use super::gate::Gate;
    let require_order = |host: Option<&serde_json::Value>,
                         evaluation: &mut super::gate::Evaluation| {
        let missing_order = host
            .and_then(|h| h.get("machines"))
            .and_then(|v| v.as_array())
            .is_some_and(|machines| {
                machines
                    .iter()
                    .filter_map(|m| m.get("history").and_then(|v| v.as_array()))
                    .flatten()
                    .any(|d| d.get("startedSeq").and_then(|v| v.as_u64()).is_none())
            });
        if missing_order {
            let gate = evaluation
                .gates
                .iter_mut()
                .find(|g| g.name == "dial limit")
                .expect("dial gate");
            gate.pass = false;
            gate.detail = format!("no gate order: {}", gate.detail);
        }
    };
    let mut result = evaluate(final_host, remotes, obs, now);
    require_order(final_host, &mut result);
    let mut boot_eval = evaluate(boot, remotes, obs, obs.drop_start_ms.unwrap_or(now));
    require_order(boot, &mut boot_eval);
    let boot_dial = boot_eval
        .gates
        .iter()
        .find(|g| g.name == "dial limit")
        .expect("dial gate");
    result.gates.push(Gate {
        name: "boot dial limit".into(),
        pass: boot_dial.pass,
        detail: boot_dial.detail.clone(),
    });
    let events = remotes
        .and_then(|r| r.get("events"))
        .and_then(|v| v.as_array());
    let mut connected = 0;
    let mut resumed = 0;
    // Each machine's own drop time, from the fake remote's log (review of 183bd7e): the runner's
    // time before it sent POST /drop is earlier than the links actually closing.
    let mut drop_stamps = std::collections::HashMap::<String, String>::new();
    if let (Some(events), Some(start), Some(end)) = (events, obs.drop_start_ms, obs.drop_end_ms) {
        for n in 1..=30 {
            let id = format!("mesh30-machine-{n:02}");
            let own: Vec<_> = events
                .iter()
                .filter(|e| e.get("nodeId").and_then(|v| v.as_str()) == Some(id.as_str()))
                .collect();
            let Some(drop_pos) = own
                .iter()
                .position(|e| e.get("kind").and_then(|v| v.as_str()) == Some("drop"))
            else {
                continue;
            };
            let drop_event = own[drop_pos];
            if let Some(at) = event_ms(drop_event) {
                drop_stamps.insert(id.clone(), super::metrics::rfc3339_ms(at as f64));
            }
            let Some(dropped_id) = drop_event.get("connectionId").and_then(|v| v.as_u64()) else {
                continue;
            };
            let Some(open_pos) = own[drop_pos + 1..]
                .iter()
                .position(|e| e.get("kind").and_then(|v| v.as_str()) == Some("open"))
            else {
                continue;
            };
            let open_pos = drop_pos + 1 + open_pos;
            let Some(next_id) = own[open_pos].get("connectionId").and_then(|v| v.as_u64()) else {
                continue;
            };
            if next_id == dropped_id {
                continue;
            }
            let Some(sub) = own[open_pos + 1..].iter().find(|e| {
                e.get("kind").and_then(|v| v.as_str()) == Some("subscribe")
                    && e.get("connectionId").and_then(|v| v.as_u64()) == Some(next_id)
            }) else {
                continue;
            };
            let drop_at = event_ms(drop_event);
            let open_at = event_ms(own[open_pos]);
            let sub_at = event_ms(sub);
            if !matches!((drop_at, open_at, sub_at), (Some(d), Some(o), Some(t)) if d >= start && o >= d && t >= o && t <= end && t - d <= 60_000)
            {
                continue;
            }
            connected += 1;
            let pre = &own[..drop_pos];
            let opened = pre.iter().any(|e| {
                e.get("kind").and_then(|v| v.as_str()) == Some("open")
                    && e.get("connectionId").and_then(|v| v.as_u64()) == Some(dropped_id)
            });
            let cursor = pre
                .iter()
                .rev()
                .find(|e| {
                    e.get("kind").and_then(|v| v.as_str()) == Some("caught_up")
                        && e.get("connectionId").and_then(|v| v.as_u64()) == Some(dropped_id)
                })
                .and_then(|e| e.get("cursor"))
                .filter(|v| v.is_object());
            if opened && cursor.is_some() && cursor == sub.get("after") {
                resumed += 1;
            }
        }
    }
    let duration_ok = matches!((obs.drop_start_ms, obs.drop_end_ms), (Some(a), Some(b)) if b > a);
    // Same fixed-width UTC format and clock as the fake remote's updatedAt stamps, so a later string
    // is a later time; the same millisecond as the drop doesn't count.
    let after_own_drop = obs
        .drop_change_stamps
        .iter()
        .filter(|(machine, updated)| {
            drop_stamps
                .get(machine)
                .is_some_and(|stamp| updated.as_str() > stamp.as_str())
        })
        .count();
    for (name, pass, detail) in [
        (
            "remotes reconnected",
            connected == 30,
            format!("{connected}/30 within bound"),
        ),
        (
            "resume from the delivered cursor",
            resumed == 30,
            format!("{resumed}/30 match last pre-drop caught_up"),
        ),
        (
            "no cards_reset across the drop",
            duration_ok && obs.drop_resets == 0 && obs.drop_frames > 0,
            format!("{} resets", obs.drop_resets),
        ),
        (
            "churn after the drop",
            duration_ok && after_own_drop > 0,
            format!(
                "{after_own_drop} remote card changes generated after their machine's drop ({} seen after recovery)",
                obs.drop_changes
            ),
        ),
    ] {
        result.gates.push(Gate {
            name: name.into(),
            pass,
            detail,
        });
    }
    result.pass = result.gates.iter().all(|g| g.pass);
    result
}

#[cfg(test)]
mod evaluation_tests {
    use super::*;
    use serde_json::{Value, json};

    fn inputs() -> (Value, Value, Observation) {
        let mut machines = Vec::new();
        let mut events = Vec::new();
        let mut obs = Observation {
            frames_seen: 10_000,
            churn_changes: 1,
            churn_start_ms: Some(1),
            churn_end_ms: Some(2),
            ..Observation::default()
        };
        for n in 1..=30 {
            let id = format!("mesh30-machine-{n:02}");
            machines.push(json!({"nodeId": id, "synced": true, "dials": 1, "history": [{"startedMs": 1, "connectedMs": 2, "failedMs": null}]}));
            events.push(json!({"nodeId": id, "kind": "subscribe", "after": null}));
            for j in 0..if n <= 10 { 334 } else { 333 } {
                obs.cards
                    .insert(format!("mesh30-m{n:02}-t{j:04}"), Some(id.clone()));
            }
        }
        // Do not overlap the handmade dial intervals.
        for (i, m) in machines.iter_mut().enumerate() {
            m["history"][0]["startedMs"] = json!(i * 2 + 1);
            m["history"][0]["connectedMs"] = json!(i * 2 + 2);
        }
        (
            json!({"machines": machines, "maxDialsInFlight": 4}),
            json!({"events": events}),
            obs,
        )
    }

    #[test]
    fn a2_refuses_snapshots_without_gate_order() {
        let (host, remotes, obs) = inputs();
        let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
        for name in ["boot dial limit", "dial limit"] {
            let gate = result.gates.iter().find(|g| g.name == name).unwrap();
            assert!(
                !gate.pass && gate.detail.contains("no gate order"),
                "{gate:?}"
            );
        }
    }

    /// Review of ead4e95: the fake remotes log fractional-ms times (`now_ms` is an f64); the gate
    /// read them as integers and reported 0/30 on real logs that matched. These events go through
    /// serde_json text, as the runner reads them.
    #[test]
    fn fractional_event_times_from_a_real_log_are_read() {
        let (host, mut remotes, mut obs) = inputs();
        obs.drop_start_ms = Some(100);
        obs.drop_end_ms = Some(200);
        let events = remotes["events"].as_array_mut().unwrap();
        for n in 1..=30 {
            let id = format!("mesh30-machine-{n:02}");
            let cursor = json!({"epoch":"remote", "cardSeq":n});
            events.extend([
                json!({"nodeId":id,"kind":"open","connectionId":1,"at":90.25}),
                json!({"nodeId":id,"kind":"caught_up","connectionId":1,"cursor":cursor,"at":99.5}),
                json!({"nodeId":id,"kind":"drop","connectionId":1,"at":100.75}),
                json!({"nodeId":id,"kind":"open","connectionId":2,"at":105.125}),
                json!({"nodeId":id,"kind":"subscribe","connectionId":2,"after":cursor,"at":110.9}),
            ]);
        }
        let remotes: Value = serde_json::from_str(&remotes.to_string()).unwrap();
        let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
        for name in ["remotes reconnected", "resume from the delivered cursor"] {
            let g = result.gates.iter().find(|g| g.name == name).unwrap();
            assert!(g.pass, "{name}: {}", g.detail);
        }
    }

    #[test]
    fn resume_rejects_cursor_from_a_different_connection() {
        let (host, mut remotes, mut obs) = inputs();
        obs.drop_start_ms = Some(100);
        obs.drop_end_ms = Some(200);
        let events = remotes["events"].as_array_mut().unwrap();
        for n in 1..=30 {
            let id = format!("mesh30-machine-{n:02}");
            let cursor = json!({"epoch":"remote", "cardSeq":n});
            events.extend([
                json!({"nodeId":id,"kind":"open","connectionId":1,"at":90}),
                json!({"nodeId":id,"kind":"caught_up","connectionId":if n == 1 { 7 } else { 1 },"cursor":cursor,"at":99}),
                json!({"nodeId":id,"kind":"drop","connectionId":1,"at":100}),
                json!({"nodeId":id,"kind":"open","connectionId":2,"at":105}),
                json!({"nodeId":id,"kind":"subscribe","connectionId":2,"after":cursor,"at":110}),
            ]);
        }
        let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
        let gate = result
            .gates
            .iter()
            .find(|g| g.name == "resume from the delivered cursor")
            .unwrap();
        assert!(!gate.pass, "{gate:?}");
        let events = remotes["events"].as_array_mut().unwrap();
        let caught = events
            .iter_mut()
            .find(|e| e["kind"] == "caught_up" && e["nodeId"] == "mesh30-machine-01")
            .unwrap();
        caught["connectionId"] = json!(1);
        let good = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
        assert!(
            good.gates
                .iter()
                .find(|g| g.name == "resume from the delivered cursor")
                .unwrap()
                .pass
        );
        let events = remotes["events"].as_array_mut().unwrap();
        let index = events
            .iter()
            .position(|e| {
                e["kind"] == "subscribe" && e["nodeId"] == "mesh30-machine-01" && e["at"] == 110
            })
            .unwrap();
        events[index]["connectionId"] = json!(3);
        events.insert(
            index,
            json!({"nodeId":"mesh30-machine-01", "kind":"open", "connectionId":3, "at":108}),
        );
        let result = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
        assert!(
            !result
                .gates
                .iter()
                .find(|g| g.name == "resume from the delivered cursor")
                .unwrap()
                .pass
        );
    }

    /// Review of 183bd7e: the runner's cutoff is taken before it sends POST /drop, so a change a
    /// remote generated between that and its own link closing isn't churn after the drop. Each
    /// machine's cutoff is its own drop event in the remotes' log.
    #[test]
    fn churn_after_the_drop_uses_each_machines_own_drop_time() {
        let (host, mut remotes, mut obs) = inputs();
        obs.drop_start_ms = Some(100);
        obs.drop_end_ms = Some(500);
        obs.drop_frames = 1;
        let events = remotes["events"].as_array_mut().unwrap();
        for n in 1..=30 {
            let id = format!("mesh30-machine-{n:02}");
            let cursor = json!({"epoch": "remote", "cardSeq": n});
            // Machine 01's link closes at 120.4 ms, 20 ms after the runner's cutoff.
            let drop_at = if n == 1 { 120.4 } else { 100.2 };
            events.extend([
                json!({"nodeId": id, "kind": "open", "connectionId": 0, "at": 90.0}),
                json!({"nodeId": id, "kind": "caught_up", "connectionId": 0, "cursor": cursor, "at": 99.0}),
                json!({"nodeId": id, "kind": "drop", "connectionId": 0, "at": drop_at}),
                json!({"nodeId": id, "kind": "open", "connectionId": 1, "at": 130.0}),
                json!({"nodeId": id, "kind": "subscribe", "connectionId": 1, "after": cursor, "at": 131.0}),
            ]);
        }
        let stamp = |ms: f64| super::super::metrics::rfc3339_ms(ms);
        let churn = |obs: &Observation| {
            evaluate_drop(Some(&host), Some(&host), Some(&remotes), obs, 500)
                .gates
                .into_iter()
                .find(|g| g.name == "churn after the drop")
                .unwrap()
        };
        // Generated at 110 ms: after the runner's cutoff, before machine 01's own drop.
        obs.drop_changes = 1;
        obs.drop_change_stamps = vec![("mesh30-machine-01".into(), stamp(110.0))];
        assert!(!churn(&obs).pass, "a change from before its link closed");
        // Same millisecond as the drop doesn't count either.
        obs.drop_change_stamps = vec![("mesh30-machine-01".into(), stamp(120.0))];
        assert!(!churn(&obs).pass);
        // After its own drop: counted.
        obs.drop_change_stamps = vec![("mesh30-machine-01".into(), stamp(140.0))];
        assert!(churn(&obs).pass);
        // A machine without a drop event in the log never counts.
        obs.drop_change_stamps = vec![("mesh30-machine-99".into(), stamp(140.0))];
        assert!(!churn(&obs).pass);
    }

    #[test]
    fn drop_gates_refuse_missing_or_wrong_evidence() {
        let (mut host, mut remotes, mut obs) = inputs();
        for (i, machine) in host["machines"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let seq = (i as u64) * 3;
            machine["history"][0]["startedSeq"] = json!(seq);
            machine["history"][0]["endedSeq"] = json!(seq + 1);
            machine["history"][0]["releasedSeq"] = json!(seq + 2);
        }
        obs.drop_start_ms = Some(100);
        obs.drop_end_ms = Some(200);
        obs.drop_changes = 1;
        obs.drop_frames = 1;
        obs.drop_change_stamps = vec![(
            "mesh30-machine-01".into(),
            super::super::metrics::rfc3339_ms(150.0),
        )];
        let events = remotes["events"].as_array_mut().unwrap();
        for n in 1..=30 {
            let id = format!("mesh30-machine-{n:02}");
            let cursor = json!({"epoch": "remote", "cardSeq": n});
            events.push(json!({"nodeId": id, "kind": "open", "connectionId": 0, "at": 90}));
            events.push(json!({"nodeId": id, "kind": "caught_up", "connectionId": 0, "cursor": cursor, "at": 99}));
            events.push(json!({"nodeId": id, "kind": "drop", "connectionId": 0, "at": 100}));
            events.push(json!({"nodeId": id, "kind": "open", "connectionId": 1, "at": 105}));
            events.push(json!({"nodeId": id, "kind": "subscribe", "connectionId": 1, "after": cursor, "at": 110}));
        }
        let gate = |boot: Option<&Value>,
                    final_host: Option<&Value>,
                    r: Option<&Value>,
                    o: &Observation,
                    name: &str| {
            evaluate_drop(boot, final_host, r, o, 200)
                .gates
                .into_iter()
                .find(|g| g.name == name)
                .unwrap()
                .pass
        };
        let good = evaluate_drop(Some(&host), Some(&host), Some(&remotes), &obs, 200);
        assert!(good.pass, "{:?}", good.gates);
        assert!(!gate(
            None,
            Some(&host),
            Some(&remotes),
            &obs,
            "boot dial limit"
        ));
        let mut bad_host = host.clone();
        bad_host["machines"][0]["dials"] = json!(40);
        assert!(!gate(
            Some(&bad_host),
            Some(&host),
            Some(&remotes),
            &obs,
            "boot dial limit"
        ));
        assert!(!gate(
            Some(&host),
            Some(&bad_host),
            Some(&remotes),
            &obs,
            "dial limit"
        ));
        assert!(!gate(
            Some(&host),
            Some(&host),
            None,
            &obs,
            "remotes reconnected"
        ));
        let mut bad = remotes.clone();
        let events = bad["events"].as_array_mut().unwrap();
        let sub = events
            .iter_mut()
            .find(|e| e["kind"] == "subscribe" && e["at"] == 110)
            .unwrap();
        sub["at"] = json!(201);
        assert!(!gate(
            Some(&host),
            Some(&host),
            Some(&bad),
            &obs,
            "remotes reconnected"
        ));
        let sub = bad["events"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|e| e["kind"] == "subscribe" && e["at"] == 201)
            .unwrap();
        sub["at"] = json!(110);
        sub["after"]["cardSeq"] = json!(999);
        assert!(!gate(
            Some(&host),
            Some(&host),
            Some(&bad),
            &obs,
            "resume from the delivered cursor"
        ));
        obs.drop_resets = 1;
        assert!(!gate(
            Some(&host),
            Some(&host),
            Some(&remotes),
            &obs,
            "no cards_reset across the drop"
        ));
        obs.drop_resets = 0;
        obs.drop_changes = 0;
        obs.drop_change_stamps.clear();
        assert!(!gate(
            Some(&host),
            Some(&host),
            Some(&remotes),
            &obs,
            "churn after the drop"
        ));
        obs.drop_end_ms = None;
        assert!(!gate(
            Some(&host),
            Some(&host),
            Some(&remotes),
            &obs,
            "no cards_reset across the drop"
        ));
    }

    /// goat2 7751d5cb066 adds startedSeq/endedSeq/releasedSeq to every dial: the gate counts from
    /// them exactly. Before, a history carrying them was refused, so every real run failed.
    #[test]
    fn a_history_with_the_gate_order_is_counted_exactly() {
        let (mut host, remotes, obs) = inputs();
        // All 30 dials at the same millisecond (inconclusive by time), but the order shows
        // at most 4 slots held: each dial is released before the 5th after it starts.
        for (i, m) in host["machines"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let s = (i as u64) * 3;
            m["history"][0] = json!({"startedMs": 1, "connectedMs": 1, "failedMs": null,
                "startedSeq": s, "endedSeq": s + 1, "releasedSeq": s + 2});
        }
        let result = evaluate(Some(&host), Some(&remotes), &obs, 100);
        assert!(result.pass, "{:?}", result.gates);
        assert_eq!(result.numbers["dialSlotsExact"], 1);
        // Five slots held at once by the order fails, whatever the times say.
        for (i, m) in host["machines"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            m["history"][0]["startedSeq"] = json!(i as u64);
            m["history"][0]["endedSeq"] = json!(100 + i as u64);
            m["history"][0]["releasedSeq"] = json!(200 + i as u64);
        }
        let gate = |r: &super::super::gate::Evaluation| {
            r.gates
                .iter()
                .find(|g| g.name == "dial limit")
                .unwrap()
                .pass
        };
        assert!(!gate(&evaluate(Some(&host), Some(&remotes), &obs, 100)));
        // One dial without the order beside the others: refused, never counted.
        host["machines"][0]["history"][0]
            .as_object_mut()
            .unwrap()
            .retain(|k, _| !k.ends_with("Seq"));
        assert!(!gate(&evaluate(Some(&host), Some(&remotes), &obs, 100)));
        // Every dial with endedSeq/releasedSeq but no startedSeq: refused, not the millisecond
        // fallback (review of 1f76dd6).
        // Non-overlapping times, so the millisecond fallback alone would pass these.
        for (i, m) in host["machines"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let h = m["history"][0].as_object_mut().unwrap();
            h.insert("startedMs".into(), json!(i * 2 + 1));
            h.insert("connectedMs".into(), json!(i * 2 + 2));
            h.remove("startedSeq");
            h.insert("endedSeq".into(), json!(5));
            h.insert("releasedSeq".into(), json!(6));
        }
        assert!(!gate(&evaluate(Some(&host), Some(&remotes), &obs, 100)));
    }

    /// R-D: history keeps the last 32 dials, `dials` counts them all. A machine whose history
    /// is shorter than its count can't be recounted, so the gate fails instead of trusting it.
    /// Review of 83b987c: the exact path still needs valid timestamps. A dial connected before it
    /// started, with an otherwise valid gate order, fails instead of being counted.
    #[test]
    fn the_exact_count_refuses_invalid_timestamps() {
        let (mut host, remotes, obs) = inputs();
        for (i, m) in host["machines"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            let s = (i as u64) * 3;
            m["history"][0] = json!({"startedMs": i * 2 + 1, "connectedMs": i * 2 + 2, "failedMs": null,
                "startedSeq": s, "endedSeq": s + 1, "releasedSeq": s + 2});
        }
        let gate = |h: &Value| {
            evaluate(Some(h), Some(&remotes), &obs, 100)
                .gates
                .into_iter()
                .find(|g| g.name == "dial limit")
                .unwrap()
        };
        assert!(gate(&host).pass);
        host["machines"][7]["history"][0]["connectedMs"] = json!(0);
        let g = gate(&host);
        assert!(!g.pass && g.detail.contains("timestamps"), "{}", g.detail);
    }

    #[test]
    fn a_truncated_dial_history_is_not_recounted() {
        let (mut host, remotes, obs) = inputs();
        let gate = |h: &Value| {
            evaluate(Some(h), Some(&remotes), &obs, 100)
                .gates
                .into_iter()
                .find(|g| g.name == "dial limit")
                .unwrap()
        };
        assert!(gate(&host).pass);
        host["machines"][3]["dials"] = json!(40);
        let g = gate(&host);
        assert!(!g.pass && g.detail.contains("incomplete"), "{}", g.detail);
        host["machines"][3].as_object_mut().unwrap().remove("dials");
        assert!(
            !gate(&host).pass,
            "a missing dial count is not a complete history"
        );
    }

    #[test]
    fn remote_cards_are_gated_and_local_cards_are_reported() {
        let (host, remotes, mut obs) = inputs();
        obs.cards.insert("local-goat-bot".into(), None);
        let evaluate_cards = |obs: &Observation| evaluate(Some(&host), Some(&remotes), obs, 100);
        let result = evaluate_cards(&obs);
        assert!(result.pass);
        assert_eq!(result.numbers["localCards"], 1);
        let key = "mesh30-m01-t0000";
        obs.cards.remove(key);
        assert!(!evaluate_cards(&obs).pass);
        obs.cards.insert(key.into(), None);
        assert!(!evaluate_cards(&obs).pass);
        obs.cards.insert(key.into(), Some("unknown-machine".into()));
        assert!(!evaluate_cards(&obs).pass);
    }

    #[test]
    fn each_gate_rejects_its_own_missing_or_bad_evidence() {
        let (host, remotes, obs) = inputs();
        assert!(evaluate(Some(&host), Some(&remotes), &obs, 100).pass);
        let fails = |h: Option<&Value>, r: Option<&Value>, o: &Observation, name: &str| {
            assert!(
                !evaluate(h, r, o, 100)
                    .gates
                    .iter()
                    .find(|g| g.name == name)
                    .unwrap()
                    .pass,
                "{name}"
            );
        };
        fails(None, Some(&remotes), &obs, "machines synced");
        fails(
            Some(&host),
            Some(&remotes),
            &Observation::default(),
            "observer cards",
        );
        fails(
            Some(&host),
            Some(&remotes),
            &Observation::default(),
            "live churn",
        );
        fails(
            Some(&host),
            Some(&remotes),
            &Observation::default(),
            "no resets",
        );
        fails(None, Some(&remotes), &obs, "dial limit");
        fails(Some(&host), None, &obs, "first subscribe has no cursor");
        let mut bad = host.clone();
        bad["maxDialsInFlight"] = json!(5);
        fails(Some(&bad), Some(&remotes), &obs, "dial limit");
        let mut bad = remotes.clone();
        bad["events"][0]["after"] = json!({"epoch": "old", "cardSeq": 1});
        fails(
            Some(&host),
            Some(&bad),
            &obs,
            "first subscribe has no cursor",
        );
        let mut obs = obs;
        obs.resets = 1;
        fails(Some(&host), Some(&remotes), &obs, "no resets");
    }
}
