//! `quota.spend` (RL-C1): the native backend's count of what each GitHub operation spent for one
//! admitted credential in the previous and the current clock hour. Closed and bounded as the retired
//! Node helper bounded it (`apps/forge-helper/src/validation.ts` `parseSpendReport` @
//! 82fda87602): operation labels and REST route templates only, never ids, paths, query strings or
//! a secret. A backend that does not count answers an error, which the host shows as spend
//! unavailable.

use serde::{Deserialize, Serialize};
use serde_json::Value;

const HOUR_MS: u64 = 3_600_000;
const MAX_WINDOWS: usize = 2;
/// 64 operations and the shared `other` bucket.
const MAX_OPERATIONS: usize = 65;
/// 16 routes and the shared `other` route.
const MAX_ROUTES: usize = 17;
const MAX_COUNT: u64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpendReport {
    pub windows: Vec<SpendWindow>,
}

/// One clock hour, from `start_ms` (ms since the epoch) for one hour.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpendWindow {
    pub start_ms: u64,
    pub operations: Vec<SpendOperation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpendOperation {
    pub operation: String,
    pub calls: u64,
    /// GraphQL answers that named GitHub's `rateLimit.cost`, and the points they named.
    pub graphql_calls: u64,
    pub graphql_points: u64,
    /// GraphQL answers without a cost, one point each (GitHub's minimum): labelled estimates.
    pub estimated_calls: u64,
    pub estimated_points: u64,
    /// REST answers that spend the REST bucket; 304 revalidations are free and counted apart.
    pub rest_calls: u64,
    pub not_modified: u64,
    pub refused: u64,
    pub held: u64,
    pub unanswered: u64,
    pub routes: Vec<SpendRoute>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpendRoute {
    pub route: String,
    pub calls: u64,
    pub not_modified: u64,
}

impl SpendOperation {
    /// Points this operation spent on the GraphQL bucket (exact plus estimated).
    pub fn points(&self) -> u64 {
        self.graphql_points.saturating_add(self.estimated_points)
    }
}

impl SpendWindow {
    pub fn graphql_points(&self) -> u64 {
        self.operations.iter().map(|op| op.graphql_points).sum()
    }
    pub fn estimated_points(&self) -> u64 {
        self.operations.iter().map(|op| op.estimated_points).sum()
    }
    pub fn rest_calls(&self) -> u64 {
        self.operations.iter().map(|op| op.rest_calls).sum()
    }
    pub fn not_modified(&self) -> u64 {
        self.operations.iter().map(|op| op.not_modified).sum()
    }
    pub fn refused(&self) -> u64 {
        self.operations.iter().map(|op| op.refused).sum()
    }
    pub fn held(&self) -> u64 {
        self.operations.iter().map(|op| op.held).sum()
    }
}

fn operation_label(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphabetic()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.')
}

fn route_template(value: &str) -> bool {
    if value == "other" {
        return true;
    }
    let Some((verb, path)) = value.split_once(' ') else {
        return false;
    };
    matches!(verb, "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "OTHER")
        && path.starts_with('/')
        && path.len() <= 201
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'{' | b'}' | b'/' | b'-'))
}

/// The backend's answer, or `None` when it is malformed or out of bounds.
pub fn parse_spend(value: Value) -> Option<SpendReport> {
    let report: SpendReport = serde_json::from_value(value).ok()?;
    if report.windows.len() > MAX_WINDOWS {
        return None;
    }
    let mut last = 0;
    for window in &report.windows {
        if window.start_ms == 0
            || window.start_ms % HOUR_MS != 0
            || window.start_ms <= last
            || window.start_ms > MAX_COUNT
            || window.operations.len() > MAX_OPERATIONS
        {
            return None;
        }
        last = window.start_ms;
        let mut names = std::collections::HashSet::new();
        for op in &window.operations {
            let counts = [
                op.calls,
                op.graphql_calls,
                op.graphql_points,
                op.estimated_calls,
                op.estimated_points,
                op.rest_calls,
                op.not_modified,
                op.refused,
                op.held,
                op.unanswered,
            ];
            if !operation_label(&op.operation)
                || !names.insert(op.operation.as_str())
                || counts.iter().any(|count| *count > MAX_COUNT)
                || op.routes.len() > MAX_ROUTES
            {
                return None;
            }
            let mut routes = std::collections::HashSet::new();
            for route in &op.routes {
                if !route_template(&route.route)
                    || !routes.insert(route.route.as_str())
                    || route.calls > MAX_COUNT
                    || route.not_modified > MAX_COUNT
                {
                    return None;
                }
            }
        }
    }
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn op(extra: Value) -> Value {
        let mut value = json!({"operation": "watchFingerprintBatch", "calls": 3, "graphqlCalls": 2, "graphqlPoints": 6, "estimatedCalls": 1, "estimatedPoints": 1, "restCalls": 0, "notModified": 0, "refused": 0, "held": 0, "unanswered": 0, "routes": []});
        for (key, item) in extra.as_object().unwrap() {
            value[key] = item.clone();
        }
        value
    }
    const START: u64 = 1_796_734_800_000;

    #[test]
    fn a_bounded_value_free_report_decodes() {
        let report = parse_spend(json!({"windows": [
            {"startMs": START - HOUR_MS, "operations": [op(json!({}))]},
            {"startMs": START, "operations": [op(json!({"operation": "readWorkflowRuns", "graphqlPoints": 0, "graphqlCalls": 0, "estimatedCalls": 0, "estimatedPoints": 0, "restCalls": 2, "notModified": 1, "routes": [{"route": "GET /repos/{owner}/{repo}/actions/runs", "calls": 2, "notModified": 1}]}))]}
        ]}))
        .unwrap();
        assert_eq!(report.windows.len(), 2);
        assert_eq!(report.windows[0].graphql_points(), 6);
        assert_eq!(report.windows[0].estimated_points(), 1);
        assert_eq!(report.windows[1].rest_calls(), 2);
        assert_eq!(report.windows[1].not_modified(), 1);
        assert!(parse_spend(json!({"windows": []})).is_some());
    }

    #[test]
    fn malformed_or_unbounded_reports_are_refused() {
        let window = |ops: Vec<Value>| json!({"startMs": START, "operations": ops});
        for bad in [
            json!({"windows": [window(vec![op(json!({}))]), window(vec![op(json!({}))])]}),
            json!({"windows": [{"startMs": START + 1, "operations": []}]}),
            json!({"windows": [window(vec![op(json!({"graphqlPoints": -1}))])]}),
            json!({"windows": [window(vec![op(json!({"operation": "https://evil/x"}))])]}),
            json!({"windows": [window(vec![op(json!({})), op(json!({}))])]}),
            json!({"windows": [window(vec![op(json!({"token": "CANARY"}))])]}),
            json!({"windows": [window(vec![op(json!({"routes": [{"route": "GET /repos/acme/web/pulls/7?per_page=30", "calls": 1, "notModified": 0}]}))])]}),
            json!({"windows": [window((0..66).map(|i| op(json!({"operation": format!("op{i}")}))).collect())]}),
            json!({"windows": [window(vec![op(json!({}))])], "extra": 1}),
            json!({"windows": {"a": 1}}),
        ] {
            assert!(parse_spend(bad.clone()).is_none(), "{bad}");
        }
    }
}
