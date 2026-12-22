//! Runs the guard against a simulated host: requests commit in order or are refused, every commit
//! and unrelated log line publishes a card, cards may be skipped or repeated, and RPC answers
//! arrive at any time after the host handled the request.

use std::collections::VecDeque;

use super::*;

/// Deterministic generator, so a failing seed reproduces.
struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % limit
    }

    fn pick(&mut self, values: &[&'static str]) -> Option<&'static str> {
        usize::try_from(self.below(values.len() as u64 + 1))
            .ok()
            .and_then(|index| values.get(index).copied())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct State {
    model: &'static str,
    mode: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct Request {
    model: Option<&'static str>,
    mode: Option<&'static str>,
    refused: bool,
    refusal_known: bool,
}

impl Request {
    fn apply(&self, state: State) -> State {
        State {
            model: self.model.unwrap_or(state.model),
            mode: self.mode.unwrap_or(state.mode),
        }
    }

    fn json(&self) -> String {
        let mut parts = Vec::new();
        if let Some(model) = self.model {
            parts.push(format!(
                r#""modelSelection":{{"instanceId":"i-{model}","model":"{model}"}}"#
            ));
        }
        if let Some(mode) = self.mode {
            parts.push(format!(r#""interactionMode":"{mode}""#));
        }
        format!("{{{}}}", parts.join(","))
    }
}

fn card(state: State) -> String {
    let State { model, mode } = state;
    format!(
        r#"{{"modelSelection":{{"instanceId":"i-{model}","model":"{model}"}},"runtimeMode":"auto","interactionMode":"{mode}","cwd":"/w"}}"#
    )
}

fn shown(guard: &ModelSwitchGuard) -> (String, Option<String>) {
    let config = guard.effective_config("t").unwrap().expect("config");
    let selection: serde_json::Value = serde_json::from_str(&config.selection_json).unwrap();
    (
        selection["model"].as_str().expect("model").to_owned(),
        config.interaction_mode,
    )
}

fn run(seed: u64, external_changes: bool) {
    const MODELS: [&str; 3] = ["a", "b", "c"];
    const MODES: [&str; 2] = ["default", "plan"];
    let mut rng = Rng(seed);
    let start = State {
        model: "a",
        mode: "default",
    };
    let mut host = start;
    let mut seq = 10;
    let mut guard = ModelSwitchGuard::default();
    guard
        .reconcile_snapshot("t", &card(host), Some(seq), 0)
        .unwrap();

    let total = usize::try_from(rng.below(5) + 1).unwrap();
    let mut requests: Vec<Request> = Vec::new();
    let mut handled = 0;
    let mut answered = 0;
    let mut cards: VecDeque<(State, u64)> = VecDeque::new();
    let mut last_card = (host, seq);
    let mut trace = Vec::new();
    while requests.len() < total || answered < total || !cards.is_empty() {
        match rng.below(6) {
            0 | 1 if requests.len() < total => {
                let request = Request {
                    model: rng.pick(&MODELS),
                    mode: rng.pick(&MODES),
                    refused: rng.below(3) == 0,
                    refusal_known: false,
                };
                if request.model.is_none() && request.mode.is_none() {
                    continue;
                }
                let id = format!("r{}", requests.len());
                trace.push(format!("begin {id} {request:?}"));
                guard
                    .begin_switch("t", &id, &request.json(), None, None, 1)
                    .unwrap();
                requests.push(request);
            }
            2 if handled < requests.len() => {
                let request = requests[handled];
                handled += 1;
                trace.push(format!("host handles r{}", handled - 1));
                if !request.refused {
                    // The host writes the mode before the model.
                    let mode_only = Request {
                        model: None,
                        ..request
                    };
                    for next in [mode_only.apply(host), request.apply(host)] {
                        if next != host {
                            host = next;
                            seq += 1;
                            cards.push_back((host, seq));
                        }
                    }
                }
            }
            3 if answered < handled => {
                let id = format!("r{answered}");
                trace.push(format!("answer {id}"));
                if requests[answered].refused {
                    requests[answered].refusal_known = true;
                    guard.fail_switch("t", &id, None).unwrap();
                } else {
                    guard.confirm_switch("t", &id, None, 1).unwrap();
                }
                answered += 1;
            }
            4 if rng.below(4) == 0 => {
                if external_changes && rng.below(4) == 0 {
                    host = State {
                        model: rng.pick(&MODELS).unwrap_or(host.model),
                        mode: rng.pick(&MODES).unwrap_or(host.mode),
                    };
                    trace.push(format!("external {host:?}"));
                }
                seq += 1;
                cards.push_back((host, seq));
            }
            5 => {
                if let Some(next) = cards.pop_front() {
                    if rng.below(4) == 0 {
                        trace.push(format!("skip {next:?}"));
                        continue;
                    }
                    last_card = next;
                }
                trace.push(format!("card {last_card:?}"));
                guard
                    .reconcile_snapshot("t", &card(last_card.0), Some(last_card.1), 1)
                    .unwrap();
            }
            _ => continue,
        }

        // Without other clients, the composer shows what the newest request chose until that request
        // is refused. A part carried over from an earlier request may change only from what the
        // answers say to the real outcome, which a card can prove before the answer arrives.
        let Some(newest) = requests.last().filter(|newest| !newest.refusal_known) else {
            continue;
        };
        if external_changes {
            continue;
        }
        let outcome = |counts: &dyn Fn(&Request) -> bool| {
            requests
                .iter()
                .enumerate()
                .filter(|(index, request)| *index + 1 == requests.len() || counts(request))
                .fold(start, |state, (_, request)| request.apply(state))
        };
        let answered_state = outcome(&|request| !request.refusal_known);
        let real_state = outcome(&|request| !request.refused);
        let (model, mode) = shown(&guard);
        let model_fits =
            model == answered_state.model || (newest.model.is_none() && model == real_state.model);
        let mode_fits = mode.as_deref() == Some(answered_state.mode)
            || (newest.mode.is_none() && mode.as_deref() == Some(real_state.mode));
        assert!(
            model_fits && mode_fits,
            "seed {seed}: shows {model} {mode:?}, answers {answered_state:?}, real {real_state:?}: {trace:#?}"
        );
    }

    // One more card and the timeout: the composer shows what the host holds.
    guard
        .reconcile_snapshot("t", &card(host), Some(seq + 1), 1)
        .unwrap();
    guard.expire_switch("t", i64::MAX).unwrap();
    assert_eq!(
        shown(&guard),
        (host.model.to_owned(), Some(host.mode.to_owned())),
        "seed {seed} at the end: {trace:#?}"
    );
    assert!(guard.pending_switch("t").unwrap().is_none());
}

#[test]
fn guard_never_flickers_and_ends_on_the_host_state() {
    for seed in 0..10_000 {
        run(seed, false);
    }
}

#[test]
fn guard_ends_on_the_host_state_when_other_clients_change_it() {
    for seed in 0..10_000 {
        run(seed, true);
    }
}
