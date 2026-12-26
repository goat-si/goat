//! The version stamp, in a file of its own because bin/goat2.rs includes it without linking the host.

/// This binary's version: `GOAT2_BUILD_VERSION` when stamped by a release build (matching the
/// release tag / `latest` pointer, e.g. `goat2-v0.1.0`), otherwise the crate version plus the
/// build commit when `GOAT2_BUILD_COMMIT` is set (scripts/build-dev-app.sh).
pub fn version() -> String {
    if let Some(ver) = option_env!("GOAT2_BUILD_VERSION")
        && !ver.is_empty()
    {
        return ver.to_owned();
    }
    let base = env!("CARGO_PKG_VERSION");
    match option_env!("GOAT2_BUILD_COMMIT") {
        Some(commit) if !commit.is_empty() => {
            format!("{base}+{}", &commit[..commit.len().min(12)])
        }
        _ => base.to_owned(),
    }
}
