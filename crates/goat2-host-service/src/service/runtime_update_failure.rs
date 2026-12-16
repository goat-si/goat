//! Runtime update failures no automatic retry can fix: the person has to act first (sign in, fix a
//! folder's owner, reinstall with optional dependencies). The Update dialog shows what to do next
//! to the raw output, and automatic updates leave the target to the person after one attempt.

/// What the person must do before `error`'s update can work, when the error shows one of those
/// failures; None for anything a later attempt may fix (network, a busy file, a timeout).
#[must_use]
pub fn needs_person(error: &str) -> Option<String> {
    // Cursor Agent's `agent update` without a signed-in account (macmini-cf, 2026-12-16).
    if error.contains("[unauthenticated]") {
        return Some(
            "Not signed in on that machine: sign in there first (Cursor Agent: agent login), then update it again".to_owned(),
        );
    }
    // npm's own codes when this user may not write the install folder (lidge, 2026-12-16).
    if error.contains("EACCES") || error.contains("EPERM") {
        let folder =
            npm_error_path(error).map_or_else(|| "the install folder".to_owned(), |p| p.to_owned());
        return Some(format!(
            "This user cannot write {folder} (EACCES): update it as that folder's owner, or reinstall it in a folder this user owns, then update it again"
        ));
    }
    // Codex's npm wrapper when npm left out its platform package (codex-cli/bin/codex.js).
    if let Some(rest) = error.split("Missing optional dependency ").nth(1) {
        let package = rest
            .split(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("")
            .trim_end_matches('.');
        return Some(format!(
            "npm installed it without its platform package {package}: reinstall it with optional dependencies (npm install -g --include=optional), then check again"
        ));
    }
    None
}

/// `error` with what the person must do put first, when [needs_person] knows it.
#[must_use]
pub fn explain(error: String) -> String {
    match needs_person(&error) {
        Some(action) if !error.contains(&action) => format!("{action} ({error})"),
        _ => error,
    }
}

/// The folder npm names in `npm error path <p>` (`npm ERR! path <p>` before npm 10).
fn npm_error_path(error: &str) -> Option<&str> {
    error.lines().find_map(|line| {
        let line = line.trim();
        line.strip_prefix("npm error path ")
            .or_else(|| line.strip_prefix("npm ERR! path "))
            .map(str::trim)
            .filter(|p| !p.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_a_retry_cannot_fix_say_what_to_do_and_others_do_not() {
        let unauth = "agent update on this machine exited with code 1: Checking for updates...\nError: Update failed: [unauthenticated] Error";
        assert!(needs_person(unauth).unwrap().contains("agent login"));
        let eacces = "exited with code 243: npm error code EACCES\nnpm error syscall rename\nnpm error path /usr/lib/node_modules/@openai/codex\nnpm error errno -13";
        assert!(
            needs_person(eacces)
                .unwrap()
                .starts_with("This user cannot write /usr/lib/node_modules/@openai/codex (EACCES)")
        );
        let missing = "exited with code 1: Missing optional dependency @openai/codex-linux-x64. Reinstall Codex: npm install -g @openai/codex@latest";
        assert!(
            needs_person(missing)
                .unwrap()
                .contains("platform package @openai/codex-linux-x64:")
        );
        for retryable in [
            "npm ERR! network",
            "runtime update timed out after 600s",
            "exited with code 1: ETIMEDOUT",
        ] {
            assert_eq!(needs_person(retryable), None, "{retryable}");
            assert_eq!(explain(retryable.to_owned()), retryable);
        }
        let once = explain(unauth.to_owned());
        assert!(once.ends_with(&format!("({unauth})")), "{once}");
        assert_eq!(explain(once.clone()), once);
    }
}
