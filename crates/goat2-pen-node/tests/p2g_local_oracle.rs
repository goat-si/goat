//! Recorded local-account answers from the Go daemon at `pen/` revision `2b747c0bf5`.
//! The account local state and claims unit tests compare Rust with the v2-engine fixture.
//! The v1-engine recording differs only in the four diagnostic wordings below: Rust reproduces
//! the v2 wording, while the Go release build used the v1 wording for these malformed inputs.

const FIXTURE: &str = include_str!("p2g_local_oracle.json");
const V1_FIXTURE: &str = include_str!("go_recorded/p2g_local_v1.json");

/// The fixture's diagnostics (v2 engine) whose v1-engine wording differs, each with that wording: a known gap between the
/// Rust port and the release build's Go, on malformed `account_state.json` only.
const V1_WORDING: [(&str, &str); 4] = [
    (
        "json: cannot unmarshal string into Go struct field LocalAccountState.account_identities.0.verified of type bool",
        "json: cannot unmarshal string into Go struct field AccountIdentity.account_identities.verified of type bool",
    ),
    (
        "json: cannot unmarshal number into LocalAccountState.pushDeviceIds.1 of type string",
        "json: cannot unmarshal number into Go struct field LocalAccountState.pushDeviceIds of type string",
    ),
    (
        "json: cannot unmarshal number into LocalAccountState.account_identities.1 of type login.AccountIdentity",
        "json: cannot unmarshal number into Go struct field LocalAccountState.account_identities of type login.AccountIdentity",
    ),
    (
        "json: cannot unmarshal number 1.5 into Go struct field LocalAccountState.account_identities.0.linkedAt of type int64",
        "json: cannot unmarshal number 1.5 into Go struct field AccountIdentity.account_identities.linkedAt of type int64",
    ),
];

#[test]
fn recorded_json_engines_differ_only_in_documented_wording() {
    let mut expected = FIXTURE.to_owned();
    for (v2_text, v1_text) in V1_WORDING {
        assert_eq!(expected.matches(v2_text).count(), 1, "{v2_text}");
        assert_eq!(V1_FIXTURE.matches(v1_text).count(), 1, "{v1_text}");
        expected = expected.replace(v2_text, v1_text);
    }
    assert_eq!(
        V1_FIXTURE, expected,
        "Go v1 and v2 recordings differ beyond the documented wording"
    );
}
