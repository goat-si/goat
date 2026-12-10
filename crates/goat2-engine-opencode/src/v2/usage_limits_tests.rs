//! Port of the OpenCode 2 parts of `apps/engine-helper/test/opencode-usage.test.ts` for the reader
//! itself (the probe's fallback rules are in `probe_tests.rs`), plus the body rules of
//! `usageLimits.ts` one by one.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};

use super::{iso_time, read};
use crate::{runtime::http::Http, seam::UsageReport};

const CHECKED_AT: &str = "2026-11-30T12:00:00.000Z";
const RESET_SESSION: &str = "2026-11-30T17:00:00.000Z";
const RESET_WEEKLY: &str = "2026-12-07T00:00:00.000Z";
const RESET_MONTHLY: &str = "2026-12-31T00:00:00.000Z";

fn ms(iso: &str) -> i64 {
    iso.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

type Answer = Arc<dyn Fn() -> Response + Send + Sync>;

/// A server whose usage route answers `answer` and records each raw query.
async fn serve(answer: Answer) -> (Http, Arc<Mutex<Vec<String>>>, tokio::task::JoinHandle<()>) {
    let queries = Arc::new(Mutex::new(Vec::new()));
    let seen = queries.clone();
    let app = Router::new().route(
        "/api/experimental/usage/limits",
        get(move |uri: Uri| {
            let answer = answer.clone();
            let seen = seen.clone();
            async move {
                seen.lock()
                    .unwrap()
                    .push(uri.query().unwrap_or_default().to_owned());
                answer()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (Http::new(&url, Some("pw")).unwrap(), queries, task)
}

fn json_answer(body: Value) -> Answer {
    Arc::new(move || axum::Json(body.clone()).into_response())
}

async fn outcome(body: Value) -> Option<UsageReport> {
    let (http, _, task) = serve(json_answer(body)).await;
    let result = read(
        &http,
        Some("/workspace"),
        "opencode",
        CHECKED_AT,
        Duration::from_secs(5),
    )
    .await;
    task.abort();
    result
}

fn unavailable(report: &Option<UsageReport>) -> bool {
    matches!(report, Some(UsageReport::Snapshot(snapshot))
        if snapshot.windows.is_empty()
            && snapshot.status == Some(goat2_contracts::ProviderUsageStatus::Unavailable))
}

fn workspace(data: Value) -> Value {
    json!({"location": {"directory": "/workspace"}, "data": data})
}

#[tokio::test]
async fn maps_go_windows_and_per_model_and_aggregate_console_budgets() {
    let resets = ms(RESET_MONTHLY);
    let body = json!({
        "location": {"directory": "/workspace/app"},
        "data": {
            "workspace": {"id": "ws-1", "name": "Team", "usageURL": "https://opencode.ai/workspace/ws-1"},
            "go": {
                "rolling": {"percent": 33.5, "limited": false, "resetsAt": ms(RESET_SESSION)},
                "weekly": {"percent": 40, "limited": true, "resetsAt": ms(RESET_WEEKLY)},
                "monthly": {"percent": 15, "limited": false, "resetsAt": resets},
            },
            "budgets": [
                {
                    "id": "b-models", "limit": 100, "spent": 50, "scope": "combined", "per": "model",
                    "coverage": "models", "shared": true, "resetsAt": resets,
                    "models": [
                        {"providerID": "anthropic", "modelID": "claude-sonnet", "name": "Claude Sonnet", "spent": 75},
                        {"providerID": "openai", "modelID": "gpt-5", "name": "GPT-5", "spent": 25},
                    ],
                },
                {
                    "id": "b-all", "limit": 200, "spent": 50, "scope": "each", "per": "set",
                    "coverage": "all", "shared": false, "resetsAt": resets, "models": [],
                },
            ],
        },
    });
    let (http, queries, task) = serve(json_answer(body)).await;
    let result = read(
        &http,
        Some("/workspace/app"),
        "opencode",
        CHECKED_AT,
        Duration::from_secs(5),
    )
    .await;
    task.abort();
    assert_eq!(
        queries.lock().unwrap()[0],
        "location%5Bdirectory%5D=%2Fworkspace%2Fapp"
    );
    let Some(UsageReport::Snapshot(snapshot)) = result else {
        panic!("a snapshot");
    };
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap(),
        json!({
            "providerInstanceId": "opencode",
            "checkedAt": CHECKED_AT,
            "windows": [
                {"id": "go_rolling", "kind": "session", "label": "Go · Session", "usedPercent": 33.5, "resetsAt": RESET_SESSION, "windowDurationMins": 300},
                {"id": "go_weekly", "kind": "weekly", "label": "Go · Weekly", "usedPercent": 100.0, "resetsAt": RESET_WEEKLY, "windowDurationMins": 10_080},
                {"id": "go_monthly", "kind": "monthly", "label": "Go · Monthly", "usedPercent": 15.0, "resetsAt": RESET_MONTHLY},
                {"id": "budget_b-all", "kind": "other", "label": "Console · Individual · All spend", "usedPercent": 25.0, "resetsAt": RESET_MONTHLY},
                {"id": "budget_b-models_anthropic_claude-sonnet", "kind": "other", "label": "Console · Shared · Claude Sonnet", "modelIds": ["anthropic/claude-sonnet"], "usedPercent": 75.0, "resetsAt": RESET_MONTHLY},
                {"id": "budget_b-models_openai_gpt-5", "kind": "other", "label": "Console · Shared · GPT-5", "modelIds": ["openai/gpt-5"], "usedPercent": 25.0, "resetsAt": RESET_MONTHLY},
            ],
        })
    );
}

#[tokio::test]
async fn aggregate_budgets_name_their_models_or_the_most_used_one() {
    let resets = ms(RESET_MONTHLY);
    let model = |spent: Option<i64>| {
        let mut entry = json!({"providerID": "openai", "modelID": "gpt-5", "name": "GPT-5"});
        if let Some(spent) = spent {
            entry["spent"] = json!(spent);
        }
        entry
    };
    let budget = |id: &str, per: &str, models: Value, limit: i64| json!({"id": id, "limit": limit, "spent": 50, "scope": "each", "per": per, "coverage": "models", "shared": false, "resetsAt": resets, "models": models});
    let result = outcome(workspace(json!({
        "workspace": {"id": "ws"},
        "budgets": [
            budget("set", "set", json!([model(None)]), 100),
            budget("partial", "model", json!([model(Some(1)), model(None)]), 100),
            budget("empty", "set", json!([]), 0),
        ],
    })))
    .await;
    let Some(UsageReport::Snapshot(snapshot)) = result else {
        panic!("a snapshot");
    };
    let windows = serde_json::to_value(&snapshot.windows).unwrap();
    assert_eq!(windows[0]["id"], "budget_empty");
    assert_eq!(windows[0]["label"], "Console · Individual · Models");
    assert_eq!(windows[0]["usedPercent"], 100.0, "a zero limit is full");
    assert_eq!(windows[0]["modelIds"], json!([]));
    assert_eq!(
        windows[1]["label"],
        "Console · Individual · GPT-5, GPT-5 · Most used model"
    );
    assert_eq!(windows[1]["modelIds"], json!([]));
    assert_eq!(windows[2]["label"], "Console · Individual · GPT-5");
    assert_eq!(windows[2]["modelIds"], json!(["openai/gpt-5"]));
}

#[tokio::test]
async fn null_data_and_a_workspace_without_go_or_budgets_clear() {
    assert_eq!(
        outcome(workspace(Value::Null)).await,
        Some(UsageReport::Clear)
    );
    assert_eq!(
        outcome(workspace(json!({"workspace": {"id": "ws"}, "budgets": []}))).await,
        Some(UsageReport::Clear)
    );
}

#[tokio::test]
async fn only_404_405_and_html_fall_back() {
    let answers: [Answer; 3] = [
        Arc::new(|| (StatusCode::NOT_FOUND, "not found").into_response()),
        Arc::new(|| (StatusCode::METHOD_NOT_ALLOWED, "method not allowed").into_response()),
        Arc::new(|| {
            (
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                "<html>spa</html>",
            )
                .into_response()
        }),
    ];
    for answer in answers {
        let (http, _, task) = serve(answer).await;
        assert_eq!(
            read(&http, None, "opencode", CHECKED_AT, Duration::from_secs(5)).await,
            None
        );
        task.abort();
    }
}

#[tokio::test]
async fn failures_and_malformed_bodies_are_unavailable() {
    let answers: Vec<Answer> = vec![
        Arc::new(|| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(json!({"message": "boom"})),
            )
                .into_response()
        }),
        Arc::new(|| (StatusCode::OK, "not json").into_response()),
        Arc::new(|| (StatusCode::OK, vec![b' '; 1024 * 1024 + 1]).into_response()),
        Arc::new(|| axum::response::Redirect::temporary("/elsewhere").into_response()),
    ];
    for answer in answers {
        let (http, _, task) = serve(answer).await;
        assert!(unavailable(
            &read(&http, None, "opencode", CHECKED_AT, Duration::from_secs(5)).await
        ));
        task.abort();
    }
    let resets = ms(RESET_MONTHLY);
    for body in [
        json!([]),
        json!({"data": null}),
        json!({"location": {"directory": 1}, "data": null}),
        workspace(json!({"workspace": {}, "budgets": []})),
        workspace(json!({"workspace": {"id": "ws"}})),
        workspace(json!({"workspace": {"id": "ws"}, "budgets": [], "go": null})),
        workspace(
            json!({"workspace": {"id": "ws"}, "budgets": [], "go": {"rolling": {"percent": 1, "limited": false, "resetsAt": resets}}}),
        ),
        workspace(json!({"workspace": {"id": "ws"}, "budgets": [{"id": "b"}]})),
        workspace(
            json!({"workspace": {"id": "ws"}, "budgets": [{"id": "b", "limit": 1, "spent": 1, "scope": "each", "per": "set", "coverage": "all", "shared": false, "resetsAt": 9e15, "models": []}]}),
        ),
        workspace(
            json!({"workspace": {"id": "ws"}, "budgets": [{"id": "b", "limit": 1, "spent": 1, "scope": "each", "per": "set", "coverage": "all", "shared": false, "resetsAt": resets, "models": [{"providerID": "p", "modelID": "m", "name": "n", "spent": "1"}]}]}),
        ),
    ] {
        assert!(unavailable(&outcome(body.clone()).await), "{body}");
    }
}

#[tokio::test]
async fn the_read_is_bounded() {
    // A zero budget never asks (nothing listens on this port).
    let http = Http::new("http://127.0.0.1:9", None).unwrap();
    assert!(unavailable(
        &read(&http, None, "opencode", CHECKED_AT, Duration::ZERO).await
    ));

    let app = Router::new().route(
        "/api/experimental/usage/limits",
        get(|| async {
            // discipline-allow: test-fixed-sleep a mock route slower than the 5 s usage bound is the case under test
            tokio::time::sleep(Duration::from_secs(30)).await;
            "late"
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let http = Http::new(&url, None).unwrap();
    let started = std::time::Instant::now();
    assert!(unavailable(
        &read(
            &http,
            None,
            "opencode",
            CHECKED_AT,
            Duration::from_millis(300)
        )
        .await
    ));
    assert!(started.elapsed() < Duration::from_secs(5));
    task.abort();
}

#[test]
fn iso_time_matches_to_iso_string_across_the_whole_range() {
    assert_eq!(iso_time(0.0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_time(ms(RESET_SESSION) as f64), RESET_SESSION);
    assert_eq!(iso_time(1.9), "1970-01-01T00:00:00.001Z");
    assert_eq!(iso_time(-1.0), "1969-12-31T23:59:59.999Z");
    assert_eq!(iso_time(8.64e15), "+275760-09-13T00:00:00.000Z");
    assert_eq!(iso_time(-8.64e15), "-271821-04-20T00:00:00.000Z");
    assert_eq!(
        iso_time(-62_198_755_200_000.0),
        "-000001-01-01T00:00:00.000Z"
    );
    assert_eq!(
        iso_time(253_402_300_800_000.0),
        "+010000-01-01T00:00:00.000Z"
    );
}
