//! Replays the rule vectors with no TypeScript copy in goat2-client (tests/fixtures/native-rules.json): the ones these rules
//! were ported from served the retired React Native app. The web app keeps its own default branch confirmation and history
//! page sizes, which "counterpartElsewhere" in scripts/client-parity-pairs.json names.

use goat2_client_core::composer_subagent::read_typed_bot_address;
use goat2_client_core::domains::bot_session::projections::run_status_presentation;
use goat2_client_core::domains::conversation_find::wire::{
    HISTORY_CONTEXT_MESSAGES, HISTORY_HITS_PER_THREAD, HISTORY_PAGE_SIZE,
};
use goat2_client_core::domains::prs::{
    PrChecksFilter, PrDraftFilter, PrReviewFilter, parse_pull_request_query,
    requires_default_branch_confirmation,
};
use goat2_contracts::forge::GitStackedAction;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn history_constant(input: &Value) -> Value {
    match text(input, "constant") {
        "historyPageSize" => json!(HISTORY_PAGE_SIZE),
        "historyHitsPerThread" => json!(HISTORY_HITS_PER_THREAD),
        "historyContextMessages" => json!(HISTORY_CONTEXT_MESSAGES),
        other => panic!("unknown constant {other}"),
    }
}

fn default_branch_confirmation(input: &Value) -> Value {
    let action: GitStackedAction = serde_json::from_value(input["action"].clone()).expect("action");
    let is_default = input["isDefaultBranch"].as_bool().expect("isDefaultBranch");
    json!(requires_default_branch_confirmation(action, is_default))
}

fn run_status(input: &Value) -> Value {
    let (_, label, tone) = run_status_presentation(
        text(input, "status"),
        input["dispatchFailed"].as_bool().expect("dispatchFailed"),
    );
    json!({ "label": label, "tone": tone })
}

fn pull_request_query(input: &Value) -> Value {
    let parsed = parse_pull_request_query(text(input, "query"));
    let filters = parsed.filters;
    json!({
        "text": parsed.text,
        "draft": filters.draft.map(|draft| match draft {
            PrDraftFilter::Only => "only",
            PrDraftFilter::Hide => "hide",
        }),
        "review": filters.review.map(|review| match review {
            PrReviewFilter::Approved => "approved",
            PrReviewFilter::ChangesRequested => "changes-requested",
            PrReviewFilter::ReviewRequired => "review-required",
            PrReviewFilter::NoReviews => "none",
        }),
        "checks": filters.checks.map(|checks| match checks {
            PrChecksFilter::Passing => "passing",
            PrChecksFilter::Failing => "failing",
        }),
        "labels": filters.labels,
        "excludedLabels": filters.excluded_labels,
        "author": filters.author,
    })
}

fn typed_bot_address(input: &Value) -> Value {
    let read = |key: &str| input[key].clone();
    json!(read_typed_bot_address(
        text(input, "text"),
        &serde_json::from_value::<Vec<_>>(read("bots")).expect("bots"),
        input["currentBotId"].as_str(),
        &serde_json::from_value::<Vec<_>>(read("otherNames")).expect("otherNames"),
    ))
}

#[test]
fn native_rules_give_the_recorded_answers() {
    golden::replay(
        include_str!("fixtures/native-rules.json"),
        &[
            ("defaultBranchConfirmation", default_branch_confirmation),
            ("historyConstants", history_constant),
            ("pullRequestQuery", pull_request_query),
            ("runStatus", run_status),
            ("typedBotAddress", typed_bot_address),
        ],
    );
}
