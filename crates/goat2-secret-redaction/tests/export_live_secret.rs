//! A file of its own: registered secrets count for the whole process, and a unit test in the crate counts them.

use goat2_secret_redaction::{Pseudonyms, register_live_secret};

#[test]
fn a_registered_secret_that_looks_like_a_commit_is_not_kept() {
    let live = "89abcdef0123456789abcdef0123456789abcdef";
    let text = format!("commit {live}");
    assert_eq!(Pseudonyms::new().redact_diagnostic(&text), text);
    let held = register_live_secret(live).unwrap();
    let clean = Pseudonyms::new().redact_diagnostic(&text);
    assert!(!clean.contains(live), "{clean}");
    drop(held);
}
