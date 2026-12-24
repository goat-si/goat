//! thread.status with `threadIds`: one call that reads several threads. Every thread is a complete
//! thread.status call of its own (its authorization, its circuit breaker, its private-content mark), so a
//! batch can show nothing its caller could not read one by one.

use std::time::Duration;

use futures_util::StreamExt as _;
use tokio::time::Instant;

use super::*;

/// Threads read at once.
const AT_ONCE: usize = 8;
/// How long one thread may take. A machine that does not answer costs its own rows only.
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

/// Runs `read` for every thread and answers in the order they were named.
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
    let read = &read;
    let calls = reads.into_iter().map(|one| async move {
        let args = json!(one);
        let now = Instant::now();
        let result = if now >= end {
            timed_out()
        } else {
            let until = end.min(now + EACH);
            run_guarded_call(breaker, "thread.status", &args, || async {
                tokio::time::timeout_at(until, read(args.clone()))
                    .await
                    .unwrap_or_else(|_| timed_out())
            })
            .await
        };
        row(&one, result)
    });
    let rows: Vec<Value> = futures_util::stream::iter(calls)
        .buffered(AT_ONCE)
        .collect()
        .await;
    let failed = rows.iter().filter(|r| r.get("error").is_some()).count();
    SurfaceResult::ok(json!({
        "returned": rows.len() - failed,
        "failed": failed,
        "threads": rows,
    }))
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
