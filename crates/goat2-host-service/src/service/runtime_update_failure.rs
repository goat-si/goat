//! Runtime update failures no automatic retry can fix: the person has to act first (sign in, fix a
//! folder's owner, reinstall with optional dependencies). The Update dialog shows what to do next
//! to the raw output, and automatic updates leave the target to the person after one attempt.

/// What the person must do before `error`'s update can work, when the error shows one of those
/// failures; None for anything a later attempt may fix (network, a busy file, a timeout).
#[must_use]
pub fn needs_person(error: &str) -> Option<String> {
    let lower = error.to_ascii_lowercase();
    // Cursor Agent's `agent update` strictly requires a signed-in session on that machine.
    // Cursor publishes no auth-free self-update flag, and piping an unsigned remote shell script
    // (`curl https://cursor.com/install | bash`) during unattended fleet/background updates is
    // intentionally rejected. Returning `Some(...)` latches the row as `needs_person`
    // (`Held::GaveUp`) after one attempt without blocking other runtime or server updates or
    // spamming retries.
    let is_cursor_context = lower.contains("agent update")
        || lower.contains("cursor-agent")
        || lower.contains("cursor");
    if lower.contains("[unauthenticated]")
        || lower.contains("not authenticated")
        || lower.contains("not logged in")
        || lower.contains("authentication required")
        || lower.contains("please sign in")
        || (is_cursor_context
            && (lower.contains("unauthenticated")
                || lower.contains("please log in")
                || lower.contains("login required")
                || lower.contains("sign in required")))
    {
        return Some(
            "Not signed in on that machine: sign in there first (Cursor Agent: agent login), then update it again".to_owned(),
        );
    }
    // npm's own codes when this user may not write the install folder (lidge, 2026-12-16).
    // On Windows, Node/libuv reports EPERM for locked/in-use files (running .exe, antivirus,
    // Desktop proxy) even inside a writable user folder; do not mislabel those as EACCES.
    if error.contains("EACCES") || (error.contains("EPERM") && !is_windows_file_lock_eperm(error)) {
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

/// True when an `EPERM` failure looks like a Windows in-use / sharing-violation file lock rather
/// than a Unix folder-ownership refusal (e.g. `EPERM: operation not permitted, unlink/rename`
/// referencing a Windows drive path or `.exe`, or `EBUSY`).
fn is_windows_file_lock_eperm(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    let has_windows_path = error
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_alphabetic() && w[1] == b':' && (w[2] == b'\\' || w[2] == b'/'))
        || lower.contains(".exe")
        || lower.contains("opencodex desktop");
    has_windows_path
        && (lower.contains("unlink")
            || lower.contains("rename")
            || lower.contains("rmdir")
            || lower.contains("ebusy")
            || lower.contains("operation not permitted"))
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

    #[test]
    fn cursor_auth_variants_need_person_and_windows_file_lock_eperm_is_not_eacces() {
        for auth in [
            "agent update exited with code 1: Error: Update failed: [UNAUTHENTICATED]",
            "agent update exited with code 1: Not authenticated. Please run agent login.",
            "agent update exited with code 1: User is not logged in",
        ] {
            assert!(
                needs_person(auth).is_some_and(|m| m.contains("agent login")),
                "{auth}"
            );
        }
        // Windows EPERM when a running .exe / Desktop binary is locked is NOT a folder ownership error.
        let win_lock = "ocx update --desktop --json on this machine exited with code 1: Error: EPERM: operation not permitted, unlink 'C:\\Users\\super\\AppData\\Local\\OpenCodex\\ocx.exe'";
        assert_eq!(needs_person(win_lock), None);
    }

    #[test]
    fn cursor_scoped_login_phrases_require_cursor_context() {
        for cursor_auth in [
            "agent update on this machine exited with code 1: Please log in first",
            "cursor-agent update exited with code 1: Login required to check updates",
            "cursor update exited with code 1: Sign in required",
        ] {
            assert!(
                needs_person(cursor_auth).is_some_and(|m| m.contains("agent login")),
                "{cursor_auth}"
            );
        }
        // Generic login phrases from unrelated runtimes (e.g. private npm registry / proxy)
        // must never be mislabeled as Cursor Agent login or latch permanent GaveUp.
        for non_cursor in [
            "npm install -g @openai/codex exited with code 1: Please log in to your private registry",
            "grok update exited with code 1: Login required",
            "agy update exited with code 1: Sign in required",
        ] {
            assert_eq!(needs_person(non_cursor), None, "{non_cursor}");
        }
    }
}
