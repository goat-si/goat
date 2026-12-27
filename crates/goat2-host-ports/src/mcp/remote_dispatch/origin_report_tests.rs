use super::*;

fn refusal(result: Result<(), SurfaceResult>) -> Option<(String, String)> {
    match result {
        Ok(()) => None,
        Err(SurfaceResult::Error { error }) => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            Some((error.reason, error.message))
        }
        Err(other) => panic!("{other:?}"),
    }
}

#[test]
fn origin_report_precheck_reports_actual_utf16_length() {
    let make = |summary: String| -> OriginReportArgs {
        serde_json::from_value(serde_json::json!({
            "status": "completed",
            "summary": summary,
        }))
        .unwrap()
    };

    // Empty and whitespace-only summaries report got 0.
    for empty in ["", "   \n\t  "] {
        let (reason, msg) = refusal(precheck_origin_report(&make(empty.into()))).unwrap();
        assert_eq!(reason, "invalid_params");
        assert_eq!(msg, "summary must be 1 to 4000 characters (got 0)");
    }

    // Exact 4000 UTF-16 code unit boundary passes (even with outer whitespace trimmed).
    let exact_ascii = format!("  {}  ", "a".repeat(MAX_ORIGIN_REPORT_SUMMARY_UTF16));
    assert!(precheck_origin_report(&make(exact_ascii)).is_ok());

    // Over-limit ASCII reports exact length.
    let over_ascii = "x".repeat(MAX_ORIGIN_REPORT_SUMMARY_UTF16 + 1);
    let (reason, msg) = refusal(precheck_origin_report(&make(over_ascii))).unwrap();
    assert_eq!(reason, "invalid_params");
    assert_eq!(msg, "summary must be 1 to 4000 characters (got 4001)");

    // Surrogate-pair emoji counts 2 UTF-16 code units each (2001 * 2 = 4002).
    let over_utf16 = "😀".repeat(2_001);
    let (reason, msg) = refusal(precheck_origin_report(&make(over_utf16))).unwrap();
    assert_eq!(reason, "invalid_params");
    assert_eq!(msg, "summary must be 1 to 4000 characters (got 4002)");
}
