//! Shared in-process login service for P2-G integration tests.
// discipline-allow: suppression-reason included by multiple test binaries with different helper usage
#![allow(dead_code)]

/// Start the in-process login test service, with optional automatic approval.
pub fn login_service(approve: Option<&str>) -> goat2_pen_testkit::LoginService {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let options = approve
        .map(goat2_pen_testkit::LoginOptions::approving)
        .unwrap_or_default();
    goat2_pen_testkit::LoginService::start(options)
}
