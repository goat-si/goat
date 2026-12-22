use serde_json::json;

use super::*;

#[test]
fn clear_rejections_follow_the_declared_tag_only() {
    for tag in CLEAR_REJECTIONS {
        assert!(
            ApiError::Declared {
                status: 400,
                body: json!({"_tag": tag})
            }
            .rejected(),
            "{tag}"
        );
        assert!(
            ApiError::Declared {
                status: 409,
                body: json!({"name": tag})
            }
            .rejected(),
            "{tag}"
        );
    }
    for other in [
        ApiError::Declared {
            status: 404,
            body: json!({"_tag": "SessionNotFoundError"}),
        },
        ApiError::Unexpected { status: 400 },
        ApiError::Transport,
        ApiError::Cancelled,
        ApiError::Malformed,
    ] {
        assert!(!other.rejected(), "{other:?}");
    }
}

#[test]
fn missing_entry_endpoint_is_an_answer_without_an_opencode_error() {
    for missing in [
        ApiError::UnsupportedContentType,
        ApiError::Malformed,
        ApiError::Unexpected { status: 404 },
        ApiError::Unexpected { status: 405 },
        ApiError::Unexpected { status: 501 },
        ApiError::Declared {
            status: 404,
            body: json!({"message": "Not Found"}),
        },
    ] {
        assert!(missing.missing_entry_endpoint(), "{missing:?}");
    }
    for present in [
        ApiError::Transport,
        ApiError::Cancelled,
        ApiError::Unexpected { status: 500 },
        ApiError::Declared {
            status: 404,
            body: json!({"_tag": "SessionNotFoundError"}),
        },
        ApiError::Declared {
            status: 401,
            body: json!({"_tag": "UnauthorizedError"}),
        },
    ] {
        assert!(!present.missing_entry_endpoint(), "{present:?}");
    }
}

#[test]
fn a_missing_form_must_name_the_same_form() {
    let missing = ApiError::Declared {
        status: 404,
        body: json!({"_tag": "FormNotFoundError", "id": "q"}),
    };
    assert!(missing.form_not_found("q"));
    assert!(!missing.form_not_found("other"));
    assert!(!ApiError::Unexpected { status: 404 }.form_not_found("q"));
}

#[test]
fn debug_never_prints_a_body() {
    let error = ApiError::Declared {
        status: 400,
        body: json!({"_tag": "InvalidRequestError", "message": "secret prompt"}),
    };
    let printed = format!("{error:?}");
    assert!(!printed.contains("secret prompt"), "{printed}");
    assert!(printed.contains("InvalidRequestError"), "{printed}");
}

#[test]
fn path_segments_are_percent_encoded() {
    assert_eq!(
        segment("msg_goat2_steer_a:b c/d"),
        "msg_goat2_steer_a%3Ab%20c%2Fd"
    );
    assert_eq!(
        Api::session_path("s 1", "/inbox"),
        "/api/session/s%201/inbox"
    );
}
