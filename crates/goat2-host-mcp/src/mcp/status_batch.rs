//! thread.status with `threadIds`: one call that reads several threads. Every thread is a complete
//! thread.status call of its own (its authorization, its private-content mark), so a
//! batch can show nothing its caller could not read one by one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt as _;
use tokio::time::Instant;

use super::*;

/// Threads read at once on a machine the caller named. The first that gets no answer ends the reads there.
const AT_ONCE: usize = 8;
/// Threads read at once among those named without a machine: most are here, and one on another machine is
/// found by its launch, so a silent machine cannot be told apart. Two rounds cover a whole batch.
const AT_ONCE_UNNAMED: usize = 25;
/// How long one thread may take.
const EACH: Duration = Duration::from_secs(15);
/// How long the whole call may take. Rows that were read by then are kept.
const WHOLE: Duration = Duration::from_secs(45);
/// A row names what a thread does; the whole excerpt is in the answer for that thread alone.
const EXCERPT_CHARS: usize = 80;

/// The reads `args` asks for when it names `threadIds`; otherwise `args` for one thread, unchanged.
pub(super) enum Reads {
    One(Value),
    Many(Vec<api::ThreadStatusArgs>),
}

pub(super) fn reads(path: &str, args: Value) -> Reads {
    if path != "thread.status" || args.get("threadIds").is_none() {
        return Reads::One(args);
    }
    match serde_json::from_value::<api::ThreadStatusCallArgs>(args.clone()) {
        Ok(call) => match call.into_call() {
            api::ThreadStatusCall::One(one) => Reads::One(json!(one)),
            api::ThreadStatusCall::Many(many) => Reads::Many(many),
        },
        // Refused when the arguments were decoded; the single form refuses it again.
        Err(_) => Reads::One(args),
    }
}

/// The threads to read on one machine, each with its place in the answer.
struct Machine {
    host: Option<String>,
    threads: Vec<(usize, api::ThreadStatusArgs)>,
}

/// Runs `read` for every thread and answers in the order they were named. Each machine is read on its own,
/// so one that does not answer costs only its own rows, and its circuit breaker hears once per batch.
pub(super) async fn run<F, Fut>(
    breaker: &circuit_breaker::McpCircuitBreaker,
    reads: Vec<api::ThreadStatusArgs>,
    read: F,
) -> SurfaceResult
where
    F: Fn(Value) -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let end = Instant::now() + WHOLE;
    let mut machines: Vec<Machine> = Vec::new();
    for (at, one) in reads.into_iter().enumerate() {
        match machines.iter_mut().find(|m| m.host == one.host) {
            Some(machine) => machine.threads.push((at, one)),
            None => machines.push(Machine {
                host: one.host.clone(),
                threads: vec![(at, one)],
            }),
        }
    }
    let read = &read;
    let machines = machines
        .into_iter()
        .map(|machine| one_machine(breaker, machine, end, read));
    let mut rows: Vec<(usize, Value)> = futures_util::future::join_all(machines)
        .await
        .into_iter()
        .flatten()
        .collect();
    rows.sort_by_key(|(at, _)| *at);
    let rows: Vec<Value> = rows.into_iter().map(|(_, row)| row).collect();
    let failed = rows.iter().filter(|r| r.get("error").is_some()).count();
    SurfaceResult::ok(json!({
        "returned": rows.len() - failed,
        "failed": failed,
        "threads": rows,
    }))
}

async fn one_machine<F, Fut>(
    breaker: &circuit_breaker::McpCircuitBreaker,
    Machine { host, threads }: Machine,
    end: Instant,
    read: &F,
) -> Vec<(usize, Value)>
where
    F: Fn(Value) -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let answers = std::sync::Mutex::new(Vec::with_capacity(threads.len()));
    let silent = AtomicBool::new(false);
    let (answers, silent) = (&answers, &silent);
    let named = host.is_some();
    let at_once = if named { AT_ONCE } else { AT_ONCE_UNNAMED };
    let target = json!({ "host": host });
    let outcome = run_guarded_call(breaker, "thread.status", &target, || async {
        futures_util::stream::iter(&threads)
            .for_each_concurrent(at_once, |(at, one)| async move {
                let now = Instant::now();
                let result = if now >= end || (named && silent.load(Ordering::Relaxed)) {
                    timed_out()
                } else {
                    tokio::time::timeout_at(end.min(now + EACH), read(json!(one)))
                        .await
                        .unwrap_or_else(|_| {
                            silent.store(true, Ordering::Relaxed);
                            timed_out()
                        })
                };
                let mut answers = answers.lock().unwrap_or_else(|p| p.into_inner());
                answers.push((*at, result));
            })
            .await;
        machine_outcome(answers, silent.load(Ordering::Relaxed))
    })
    .await;
    let mut answers = std::mem::take(&mut *answers.lock().unwrap_or_else(|p| p.into_inner()));
    threads
        .iter()
        .map(|(at, one)| {
            let found = answers.iter().position(|(answered, _)| answered == at);
            // Nothing was read when the machine's breaker is open: its refusal is every thread's answer.
            let result = found.map_or_else(|| outcome.clone(), |i| answers.swap_remove(i).1);
            (*at, row(one, result))
        })
        .collect()
}

/// What a batch tells the machine's circuit breaker: it works when any thread was answered.
fn machine_outcome(
    answers: &std::sync::Mutex<Vec<(usize, SurfaceResult)>>,
    silent: bool,
) -> SurfaceResult {
    let answers = answers.lock().unwrap_or_else(|p| p.into_inner());
    if (answers.iter()).any(|(_, r)| matches!(r, SurfaceResult::Ok { .. })) {
        return SurfaceResult::ok(Value::Null);
    }
    if silent {
        let message = "The machine did not answer in time";
        return SurfaceResult::err(ErrorCode::Unavailable, "peer_unreachable", message, true);
    }
    answers.first().map_or_else(timed_out, |(_, r)| r.clone())
}

fn timed_out() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Timeout,
        "timeout",
        "No answer in time; read this thread alone or later",
        true,
    )
}

/// A read thread as the single form shows it, shortened; a refused one as its id and the refusal.
fn row(asked: &api::ThreadStatusArgs, result: SurfaceResult) -> Value {
    let error = match result {
        SurfaceResult::Ok {
            value: Value::Object(mut row),
            ..
        } => {
            row.remove("link");
            if let Some(Value::String(excerpt)) = row.get_mut("lastExcerpt")
                && let Some((cut, _)) = excerpt.char_indices().nth(EXCERPT_CHARS)
            {
                excerpt.truncate(cut);
                excerpt.push('\u{2026}');
            }
            row.entry("threadId").or_insert(json!(asked.thread_id));
            return Value::Object(row);
        }
        SurfaceResult::Error { error } => json!({
            "code": error.code,
            "reason": error.reason,
            "message": error.message,
            "retryable": error.retryable,
        }),
        SurfaceResult::Ok { .. } | SurfaceResult::NeedsHuman { .. } => json!({
            "code": ErrorCode::Internal,
            "reason": "unexpected_answer",
            "message": "The status of this thread could not be read",
            "retryable": true,
        }),
    };
    let mut row = json!({ "threadId": asked.thread_id, "error": error });
    if let Some(host) = &asked.host {
        row["host"] = json!(host);
    }
    row
}

#[cfg(test)]
#[path = "status_batch_tests.rs"]
mod tests;
