//! Replays the approval code rules (`tests/fixtures/approval-qr.json`). `ApprovalQrVectorTests.swift` and `ApprovalQrVectorsTest.kt`
//! replay the same file, against the library or against the stand-in of a build without it.

use goat2_client_core::links::{
    ApprovalQrScan, ApprovalQrTarget, check_temp_web_origin, classify_approval_qr,
    is_blocked_approval_link,
};
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;
use golden::text;

fn scan(input: &Value) -> Value {
    let now_ms = input["nowMs"].as_u64().expect("nowMs");
    match classify_approval_qr(text(input, "raw"), now_ms) {
        ApprovalQrScan::MeshJoin(code) => {
            json!({ "scan": "meshJoin", "id": code.request_id, "expSec": code.exp_sec })
        }
        ApprovalQrScan::TempWeb(code) => {
            json!({ "scan": "tempWeb", "id": code.qr_session_id, "expSec": code.exp_sec })
        }
        ApprovalQrScan::Expired {
            target, exp_sec, ..
        } => {
            let target = match target {
                ApprovalQrTarget::MeshJoin => "meshJoin",
                ApprovalQrTarget::TempWeb => "tempWeb",
            };
            json!({ "scan": "expired", "target": target, "expSec": exp_sec })
        }
        ApprovalQrScan::Invalid { reason } => json!({ "scan": "invalid", "reason": reason }),
        ApprovalQrScan::NotApprovalQr => json!({ "scan": "none" }),
    }
}

fn blocked_link(input: &Value) -> Value {
    json!(is_blocked_approval_link(text(input, "raw")))
}

fn web_origin(input: &Value) -> Value {
    let allow_loopback = input["allowLoopback"].as_bool().expect("allowLoopback");
    json!(check_temp_web_origin(text(input, "origin"), allow_loopback).is_ok())
}

#[test]
fn rust_reads_approval_codes_as_the_apps_did() {
    golden::replay(
        include_str!("fixtures/approval-qr.json"),
        &[
            ("scan", scan),
            ("blockedLink", blocked_link),
            ("webOrigin", web_origin),
        ],
    );
}
