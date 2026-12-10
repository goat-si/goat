//! Parsers for the Cursor CLI's human-readable version, status and model inventory.

use goat2_contracts::{ServerProviderAuthStatus, ServerProviderModel};

/// Extract a version token from output such as `cursor-agent 1.2.3`.
pub fn parse_version(output: &str) -> Option<String> {
    output.split_whitespace().find_map(|token| {
        let token = token.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '.');
        let version = token.strip_prefix('v').unwrap_or(token);
        let mut parts = version.split('.');
        let major = parts.next()?;
        let minor = parts.next()?;
        if !major.is_empty()
            && !minor.is_empty()
            && major.bytes().all(|b| b.is_ascii_digit())
            && minor.bytes().all(|b| b.is_ascii_digit())
        {
            Some(version.to_owned())
        } else {
            None
        }
    })
}

/// Return the recognized status and optional account email. Unknown text is never treated as
/// proof of authentication.
pub fn parse_status(output: &str) -> (ServerProviderAuthStatus, Option<String>) {
    for line in output.lines().map(str::trim) {
        let lower = line.to_ascii_lowercase();
        if lower.contains("not logged in")
            || lower.contains("not signed in")
            || lower.contains("logged out")
        {
            return (ServerProviderAuthStatus::Unauthenticated, None);
        }
        for prefix in ["logged in as ", "signed in as "] {
            if lower.starts_with(prefix) {
                let account = line[prefix.len()..].trim();
                let email = (!account.is_empty()).then(|| account.to_owned());
                return (ServerProviderAuthStatus::Authenticated, email);
            }
        }
    }
    (ServerProviderAuthStatus::Unknown, None)
}

/// Parse `<id> - <label>` rows, ignoring headings and preserving default markers.
pub fn parse_models(output: &str) -> Vec<ServerProviderModel> {
    output
        .lines()
        .filter_map(|line| {
            let (slug, label) = line.trim().split_once(" - ")?;
            let slug = slug.trim();
            let mut label = label.trim().to_owned();
            if slug.is_empty() || slug.chars().any(char::is_whitespace) || label.is_empty() {
                return None;
            }
            let mut default = false;
            loop {
                let lower = label.to_ascii_lowercase();
                if lower.ends_with("(default)") {
                    default = true;
                    label.truncate(label.len() - "(default)".len());
                } else if lower.ends_with("(current)") {
                    label.truncate(label.len() - "(current)".len());
                } else {
                    break;
                }
                label = label.trim_end().to_owned();
            }
            if label.is_empty() {
                return None;
            }
            Some(ServerProviderModel {
                slug: slug.to_owned(),
                name: label,
                short_name: None,
                sub_provider: None,
                aliases: None,
                badge: None,
                is_custom: false,
                is_default: default.then_some(true),
                is_legacy: None,
                supports_text_generation: None,
                capabilities: None,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_variants_without_guessing_authentication() {
        assert_eq!(parse_version("cursor-agent v1.2.3\n"), Some("1.2.3".into()));
        assert_eq!(parse_version("cursor-agent unknown"), None);
        assert_eq!(
            parse_status("Logged in as a@example.test"),
            (
                ServerProviderAuthStatus::Authenticated,
                Some("a@example.test".into())
            )
        );
        assert_eq!(
            parse_status("Not logged in"),
            (ServerProviderAuthStatus::Unauthenticated, None)
        );
        assert_eq!(
            parse_status("connection failed"),
            (ServerProviderAuthStatus::Unknown, None)
        );
        let models = parse_models(
            "Available models:\nclaude-4 - Claude 4 (current) (default)\ngpt-5 - GPT 5\n",
        );
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Claude 4");
        assert_eq!(models[0].is_default, Some(true));
        assert_eq!(models[1].slug, "gpt-5");
    }
}
