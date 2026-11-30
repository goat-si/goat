//! Independent checks for the real-host mesh observer.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dial {
    pub started_ms: u64,
    pub connected_ms: Option<u64>,
    pub failed_ms: Option<u64>,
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
                    failed_ms: None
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
                if dial.get("startedSeq").is_some() || dial.get("endedSeq").is_some() {
                    return None;
                }
                all.push(serde_json::from_value(dial.clone()).ok()?);
            }
        }
        Some(all)
    });
    let reported = host
        .and_then(|h| h.get("maxDialsInFlight"))
        .and_then(|v| v.as_u64());
    let overlap = histories.as_ref().and_then(|d| dial_overlap(d, now).ok());
    let dial_result = reported
        .zip(overlap)
        .ok_or_else(|| "missing dial history or host maximum".to_owned())
        .and_then(|(max, bounds)| check_dial_limit(max, bounds));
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
        numbers: serde_json::json!({"hostMaxDialsInFlight": reported, "dialOverlapLower": overlap.map(|b| b.lower), "dialOverlapUpper": overlap.map(|b| b.upper), "cardsPerMachine": counts, "remoteCards": remote_cards, "localCards": local_cards, "unstampedRemoteCards": unstamped_remote}),
    }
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
            machines.push(json!({"nodeId": id, "synced": true, "history": [{"startedMs": 1, "connectedMs": 2, "failedMs": null}]}));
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
