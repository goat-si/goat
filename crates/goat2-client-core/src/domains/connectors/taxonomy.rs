//! Topic and capability codes for the apps GOAT's own catalog has. A topic from the host wins over the one here, which
//! serves hosts that send none.

use super::types::ConnectAppCategory::{
    self, Communication, Design, Developer, Device, Productivity,
};

/// Topic and capabilities of a catalog ID or channel platform. `None` for an app this version does not know.
pub(super) fn known(id: &str) -> Option<(ConnectAppCategory, &'static [&'static str])> {
    Some(match id {
        "github" => (Developer, &["repositories", "pull_requests"]),
        "notion" => (Productivity, &["pages", "databases"]),
        "linear" => (Developer, &["issues"]),
        "figma" => (Design, &["design_files"]),
        "sentry" => (Developer, &["error_reports"]),
        "supabase" => (Developer, &["databases", "logs"]),
        "cloudflare" => (Developer, &["infrastructure", "logs"]),
        "gmail" => (Communication, &["email"]),
        "google-calendar" => (Productivity, &["calendar"]),
        "google-drive" => (Productivity, &["files"]),
        "google-docs" => (Productivity, &["documents"]),
        "google-sheets" => (Productivity, &["spreadsheets"]),
        "google-slides" => (Productivity, &["presentations"]),
        "apple-apps" => (
            Device,
            &["notes", "reminders", "calendar", "email", "contacts"],
        ),
        "slack" | "discord" | "telegram" => (Communication, &["messages"]),
        _ => return None,
    })
}
