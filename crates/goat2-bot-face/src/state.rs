// Parity-Pair: packages/goat2-client/runtime/goatBot/face.ts
// Precedence and hold adapted from threebot web/src/lib/avatarActivity.ts (MIT, Copyright (c) 2026 Threebot contributors).
//! Which face a bot shows, and for how long: the port of `goatBotFace`, `faceHoldStep`, `advanceGoatBotFace` and the
//! row signals in `packages/goat2-client/runtime/goatBot/face.ts`. Times are epoch milliseconds.
//!
//! The caller counts the bot's tasks itself, as `apps/web/src/face/faceShell.ts` does from the worker cards.

#[cfg(test)]
use serde::Deserialize;

/// How long a face stays before another one that is not urgent may replace it.
pub const FACE_HOLD_MS: i64 = 1_200;
/// How long a face shows that the bot finished.
pub const FINISHED_MS: i64 = 4_000;
/// How long a bot is quiet before its face sleeps.
pub const SLEEP_AFTER_MS: i64 = 2 * 60 * 60_000;
/// How long a person's unanswered message counts as being read.
pub const READING_LIMIT_MS: i64 = 90_000;

/// What the face says about the bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase"))]
pub enum FaceState {
    Idle,
    Reading,
    Working,
    Connecting,
    Waiting,
    Failed,
    Finished,
    Sleeping,
}

/// What the bot does in the open conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase"))]
pub enum FaceActivity {
    Reading,
    Working,
}

/// The fields of the bot's conversation thread that the face reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase", default))]
pub struct FaceShell {
    /// The thread's status as the host names it. Only `failed` and `completed` change the face.
    pub status: String,
    /// The status of the run going on now, absent when none is.
    pub activity_run_status: Option<String>,
    pub latest_run_start_held: bool,
    #[cfg_attr(test, serde(rename = "pendingRuntimeRequest"))]
    pub pending_request: Option<FaceRequest>,
    pub latest_run_completed_at: Option<i64>,
    pub latest_visible_message_at: Option<i64>,
    pub latest_user_message_at: Option<i64>,
    pub created_at: Option<i64>,
}

/// A request the bot made to the person.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase", default))]
pub struct FaceRequest {
    pub kind: String,
    /// Absent from older servers, which counts as blocking.
    pub blocking: Option<bool>,
}

impl FaceRequest {
    fn waits(&self) -> bool {
        self.blocking != Some(false) && self.kind != "dynamic_tool_call"
    }
}

/// The bot's tasks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase", default))]
pub struct FaceTasks {
    /// Tasks waiting on the person.
    pub waiting: u32,
    /// Tasks still going.
    pub active: u32,
    /// The newest task that ended, when none waits or goes on.
    pub ended: Option<FaceTaskEnd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
pub struct FaceTaskEnd {
    pub status: FaceTaskOutcome,
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase"))]
pub enum FaceTaskOutcome {
    Completed,
    Failed,
    Cancelled,
}

/// Everything the face state depends on besides the clock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(test, derive(Deserialize))]
#[cfg_attr(test, serde(rename_all = "camelCase", default))]
pub struct FaceInput {
    pub activity: Option<FaceActivity>,
    /// Things waiting on the person for this bot, 0 when unknown.
    pub waiting_count: u32,
    pub shell: Option<FaceShell>,
    /// Absent when the client does not hold the bot's tasks.
    pub tasks: Option<FaceTasks>,
    /// True while the host or the provider is not reached yet.
    pub connecting: bool,
}

/// The face the data asks for, and when it changes with no new data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WantedFace {
    pub state: FaceState,
    pub changes_at: Option<i64>,
}

/// A face over time: what it shows, how long it must stay, and the next time to ask again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaceTrack {
    pub shown: FaceState,
    pub locked_until: i64,
    /// Later than the `now` it was computed for, or absent when only new data changes the face.
    pub wake_at: Option<i64>,
}

fn newest<const N: usize>(times: [Option<i64>; N]) -> Option<i64> {
    times.into_iter().flatten().max()
}

/// The face the data asks for. Order: waiting, failed, reading or working, connecting, finished, sleeping, idle.
pub fn wanted_face(input: &FaceInput, now: i64) -> WantedFace {
    let steady = |state| WantedFace {
        state,
        changes_at: None,
    };
    let shell = input.shell.as_ref();
    let run = shell.and_then(|shell| shell.activity_run_status.as_deref());
    let ended = input.tasks.and_then(|tasks| tasks.ended);

    if input.waiting_count > 0
        || (run == Some("starting") && shell.is_some_and(|shell| shell.latest_run_start_held))
        || input.tasks.is_some_and(|tasks| tasks.waiting > 0)
        || shell
            .and_then(|shell| shell.pending_request.as_ref())
            .is_some_and(FaceRequest::waits)
    {
        return steady(FaceState::Waiting);
    }

    let status = shell.map_or("", |shell| shell.status.as_str());
    let completed_at = shell.and_then(|shell| shell.latest_run_completed_at);
    let user_at = shell.and_then(|shell| shell.latest_user_message_at);
    let message_at = newest([
        user_at,
        shell.and_then(|shell| shell.latest_visible_message_at),
    ]);
    // A failure shows until something newer arrives. Unknown times keep it.
    let answered = |message: Option<i64>, failure: Option<i64>| matches!((message, failure), (Some(message), Some(failure)) if message > failure);
    let run_failed = status == "failed" && !answered(message_at, completed_at);
    let task_failed = ended.is_some_and(|end| {
        end.status == FaceTaskOutcome::Failed && !answered(user_at, Some(end.at))
    });
    if run_failed || task_failed {
        return steady(FaceState::Failed);
    }

    match input.activity {
        Some(FaceActivity::Reading) => return steady(FaceState::Reading),
        Some(FaceActivity::Working) => return steady(FaceState::Working),
        None => {}
    }
    if run.is_some() || input.tasks.is_some_and(|tasks| tasks.active > 0) {
        return steady(FaceState::Working);
    }
    if input.connecting {
        return steady(FaceState::Connecting);
    }

    let finished_at = newest([
        completed_at.filter(|_| status == "completed"),
        ended
            .filter(|end| end.status == FaceTaskOutcome::Completed)
            .map(|end| end.at),
    ]);
    if let Some(finished_at) = finished_at {
        let over = finished_at.saturating_add(FINISHED_MS);
        if (finished_at..over).contains(&now) {
            return WantedFace {
                state: FaceState::Finished,
                changes_at: Some(over),
            };
        }
    }

    let last_at = newest([
        completed_at,
        message_at,
        ended.map(|end| end.at),
        shell.and_then(|shell| shell.created_at),
    ]);
    match last_at.map(|last_at| last_at.saturating_add(SLEEP_AFTER_MS)) {
        Some(sleep_at) if now >= sleep_at => steady(FaceState::Sleeping),
        sleep_at => WantedFace {
            state: FaceState::Idle,
            changes_at: sleep_at,
        },
    }
}

/// Moves the shown face toward the one the data asks for. The first face shows at once. After that a face stays
/// [FACE_HOLD_MS], except that waiting and failed replace it at once.
pub fn advance_face(previous: Option<FaceTrack>, input: &FaceInput, now: i64) -> FaceTrack {
    let wanted = wanted_face(input, now);
    let urgent = matches!(wanted.state, FaceState::Waiting | FaceState::Failed);
    let (shown, locked_until) = match previous {
        None => (wanted.state, now),
        Some(face) if face.shown == wanted.state || (!urgent && now < face.locked_until) => {
            (face.shown, face.locked_until)
        }
        Some(_) => (wanted.state, now.saturating_add(FACE_HOLD_MS)),
    };
    let hold_ends = (shown != wanted.state).then_some(locked_until);
    let wake_at = [wanted.changes_at, hold_ends]
        .into_iter()
        .flatten()
        .filter(|&at| at > now)
        .min();
    FaceTrack {
        shown,
        locked_until,
        wake_at,
    }
}

/// When a list row stops showing that the bot reads: the person's newest message plus the reading limit. Absent when
/// the bot wrote last or nobody wrote. Until then the row's input has [FaceActivity::Reading].
pub fn row_reading_until(latest_person_message_at: Option<i64>) -> Option<i64> {
    latest_person_message_at.map(|at| at.saturating_add(READING_LIMIT_MS))
}

#[cfg(test)]
mod tests {
    // The cases of packages/goat2-client/runtime/goatBot/face.test.ts.
    use super::*;

    const T0: i64 = 1_793_959_200_000;

    fn shell() -> FaceShell {
        FaceShell {
            status: "idle".into(),
            created_at: Some(T0 - 60_000),
            ..FaceShell::default()
        }
    }

    fn with_shell(change: impl FnOnce(&mut FaceShell)) -> FaceInput {
        let mut shell = shell();
        change(&mut shell);
        FaceInput {
            shell: Some(shell),
            ..FaceInput::default()
        }
    }

    fn with_tasks(tasks: FaceTasks) -> FaceInput {
        FaceInput {
            tasks: Some(tasks),
            ..with_shell(|_| {})
        }
    }

    fn state(input: &FaceInput) -> FaceState {
        wanted_face(input, T0).state
    }

    fn ended(status: FaceTaskOutcome, at: i64) -> FaceTasks {
        FaceTasks {
            ended: Some(FaceTaskEnd { status, at }),
            ..FaceTasks::default()
        }
    }

    #[test]
    fn the_order_of_states() {
        let mut everything = with_shell(|shell| {
            shell.activity_run_status = Some("running".into());
            shell.status = "running".into();
        });
        assert_eq!(state(&everything), FaceState::Working);
        everything.activity = Some(FaceActivity::Reading);
        assert_eq!(state(&everything), FaceState::Reading);
        everything.waiting_count = 2;
        assert_eq!(state(&everything), FaceState::Waiting);
        assert_eq!(state(&with_shell(|_| {})), FaceState::Idle);
        assert_eq!(state(&FaceInput::default()), FaceState::Idle);
    }

    #[test]
    fn requests_wait_unless_the_run_goes_on() {
        let asks = |kind: &str, blocking| {
            state(&with_shell(|shell| {
                shell.activity_run_status = Some("running".into());
                shell.pending_request = Some(FaceRequest {
                    kind: kind.into(),
                    blocking,
                });
            }))
        };
        assert_eq!(asks("user_input", Some(true)), FaceState::Waiting);
        assert_eq!(asks("user_input", None), FaceState::Waiting);
        assert_eq!(asks("user_input", Some(false)), FaceState::Working);
        assert_eq!(asks("dynamic_tool_call", Some(true)), FaceState::Working);
    }

    #[test]
    fn a_held_start_waits() {
        let held = |status: &str| {
            state(&with_shell(|shell| {
                shell.activity_run_status = Some(status.into());
                shell.latest_run_start_held = true;
            }))
        };
        assert_eq!(held("starting"), FaceState::Waiting);
        assert_eq!(held("running"), FaceState::Working);
    }

    #[test]
    fn a_failure_shows_until_a_newer_message() {
        let failed = |completed_at, user_at| {
            state(&with_shell(|shell| {
                shell.status = "failed".into();
                shell.latest_run_completed_at = completed_at;
                shell.latest_user_message_at = user_at;
            }))
        };
        assert_eq!(failed(Some(T0 - 1_000), None), FaceState::Failed);
        assert_eq!(failed(None, Some(T0)), FaceState::Failed);
        assert_eq!(
            failed(Some(T0 - 5_000), Some(T0 - 5_000)),
            FaceState::Failed
        );
        assert_eq!(failed(Some(T0 - 5_000), Some(T0 - 1_000)), FaceState::Idle);

        let mut task = with_tasks(ended(FaceTaskOutcome::Failed, T0 - 5_000));
        assert_eq!(state(&task), FaceState::Failed);
        // A message the bot wrote does not answer a failed task.
        if let Some(shell) = &mut task.shell {
            shell.latest_visible_message_at = Some(T0 - 1_000);
        }
        assert_eq!(state(&task), FaceState::Failed);
        if let Some(shell) = &mut task.shell {
            shell.latest_user_message_at = Some(T0 - 1_000);
        }
        assert_eq!(state(&task), FaceState::Idle);
    }

    #[test]
    fn finished_ends_after_its_window() {
        let completed = T0 - 1_000;
        let run = with_shell(|shell| {
            shell.status = "completed".into();
            shell.latest_run_completed_at = Some(completed);
        });
        let task = with_tasks(ended(FaceTaskOutcome::Completed, completed));
        for input in [&run, &task] {
            assert_eq!(
                wanted_face(input, T0),
                WantedFace {
                    state: FaceState::Finished,
                    changes_at: Some(completed + FINISHED_MS),
                }
            );
            assert_eq!(
                wanted_face(input, completed + FINISHED_MS).state,
                FaceState::Idle
            );
            assert_eq!(wanted_face(input, completed - 1).state, FaceState::Idle);
        }
        let unknown = with_shell(|shell| shell.status = "completed".into());
        assert_eq!(state(&unknown), FaceState::Idle);
        let cancelled = with_tasks(ended(FaceTaskOutcome::Cancelled, completed));
        assert_eq!(state(&cancelled), FaceState::Idle);
    }

    #[test]
    fn sleeps_after_two_quiet_hours() {
        let quiet_since = T0 - 1_000;
        let quiet = with_shell(|shell| shell.created_at = Some(quiet_since));
        assert_eq!(
            wanted_face(&quiet, T0),
            WantedFace {
                state: FaceState::Idle,
                changes_at: Some(quiet_since + SLEEP_AFTER_MS),
            }
        );
        assert_eq!(
            wanted_face(&quiet, quiet_since + SLEEP_AFTER_MS),
            WantedFace {
                state: FaceState::Sleeping,
                changes_at: None,
            }
        );
    }

    #[test]
    fn tasks_and_connecting() {
        let going = FaceTasks {
            active: 1,
            ..FaceTasks::default()
        };
        let waits = FaceTasks {
            waiting: 1,
            ..going
        };
        assert_eq!(state(&with_tasks(going)), FaceState::Working);
        assert_eq!(state(&with_tasks(waits)), FaceState::Waiting);
        let mut connecting = with_shell(|_| {});
        connecting.connecting = true;
        assert_eq!(state(&connecting), FaceState::Connecting);
        connecting.tasks = Some(going);
        assert_eq!(state(&connecting), FaceState::Working);
    }

    #[test]
    fn a_face_holds_and_urgent_ones_do_not_wait() {
        let idle = with_shell(|_| {});
        let working = FaceInput {
            activity: Some(FaceActivity::Working),
            ..idle.clone()
        };
        let first = advance_face(Some(advance_face(None, &idle, T0)), &working, T0 + 2_000);
        assert_eq!(first.shown, FaceState::Working);
        let held = advance_face(Some(first), &idle, T0 + 2_100);
        assert_eq!(held.shown, FaceState::Working);
        assert_eq!(held.wake_at, Some(T0 + 2_000 + FACE_HOLD_MS));
        let released = advance_face(Some(held), &idle, T0 + 2_000 + FACE_HOLD_MS);
        assert_eq!(released.shown, FaceState::Idle);

        let waiting = FaceInput {
            waiting_count: 1,
            ..idle
        };
        let urgent = advance_face(Some(first), &waiting, T0 + 2_001);
        assert_eq!(urgent.shown, FaceState::Waiting);
        assert_eq!(urgent.wake_at, None);
        assert_eq!(advance_face(None, &FaceInput::default(), T0).wake_at, None);
    }

    #[test]
    fn a_row_reads_until_the_limit() {
        assert_eq!(row_reading_until(Some(T0)), Some(T0 + READING_LIMIT_MS));
        assert_eq!(row_reading_until(None), None);
        // The person's message shows over a going task, and a wait shows over both.
        let mut row = with_tasks(FaceTasks {
            active: 1,
            ..FaceTasks::default()
        });
        row.activity = Some(FaceActivity::Reading);
        assert_eq!(state(&row), FaceState::Reading);
        row.waiting_count = 1;
        assert_eq!(state(&row), FaceState::Waiting);
    }

    #[test]
    fn extreme_times_are_safe() {
        for at in [i64::MIN, -1, 0, i64::MAX] {
            for now in [i64::MIN, 0, i64::MAX] {
                let input = with_shell(|shell| {
                    shell.status = "completed".into();
                    shell.latest_run_completed_at = Some(at);
                });
                let track = advance_face(None, &input, now);
                assert!(track.wake_at.is_none_or(|wake| wake > now));
                advance_face(Some(track), &with_shell(|_| {}), now);
            }
        }
    }
}
