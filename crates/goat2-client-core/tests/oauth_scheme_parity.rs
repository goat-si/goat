//! Pins `goat2_client_core::cloud_auth::ALLOWED_OAUTH_SCHEMES` to the canonical
//! `goat2_contracts::CONNECTOR_MOBILE_SCHEMES` list.
//!
//! `goat2-client-core` keeps `goat2-contracts` in `[dev-dependencies]` only so the pure UniFFI
//! mobile crate stays free of wire/codegen dependencies; this integration test sees both crates
//! and fails immediately if the two lists ever drift.

use goat2_client_core::cloud_auth::{ALLOWED_OAUTH_SCHEMES, is_allowed_oauth_redirect_uri};
use goat2_contracts::CONNECTOR_MOBILE_SCHEMES;

#[test]
fn allowed_oauth_schemes_match_contracts_connector_mobile_schemes() {
    assert_eq!(
        ALLOWED_OAUTH_SCHEMES,
        CONNECTOR_MOBILE_SCHEMES.as_slice(),
        "goat2-client-core ALLOWED_OAUTH_SCHEMES drifted from goat2-contracts CONNECTOR_MOBILE_SCHEMES"
    );

    assert!(
        CONNECTOR_MOBILE_SCHEMES.contains(&"goat2-native"),
        "expected goat2-native in CONNECTOR_MOBILE_SCHEMES"
    );
    assert!(
        CONNECTOR_MOBILE_SCHEMES.contains(&"goat2-native-dev"),
        "expected goat2-native-dev in CONNECTOR_MOBILE_SCHEMES"
    );
    assert!(
        !CONNECTOR_MOBILE_SCHEMES.contains(&"goat"),
        "legacy goat scheme must not enter CONNECTOR_MOBILE_SCHEMES"
    );

    for scheme in CONNECTOR_MOBILE_SCHEMES {
        let uri = format!("{scheme}://oauth/callback");
        assert!(
            is_allowed_oauth_redirect_uri(&uri),
            "expected {uri:?} to be accepted by is_allowed_oauth_redirect_uri"
        );
    }
    assert!(
        !is_allowed_oauth_redirect_uri("goat://oauth/callback"),
        "legacy goat scheme must remain rejected in cloud_auth"
    );
}
