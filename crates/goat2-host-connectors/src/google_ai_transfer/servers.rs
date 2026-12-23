//! Which Google Workspace connectors an MCP server stands for.

use std::collections::BTreeSet;

/// The connectors whose data this policy covers.
pub const WORKSPACE_CONNECTORS: [&str; 6] = [
    "gmail",
    "google-calendar",
    "google-drive",
    "google-docs",
    "google-sheets",
    "google-slides",
];

/// Matches by catalog preset, name and upstream URL, since a person can name a server freely. A
/// server for the whole suite counts as all six. An empty set means no match.
pub fn workspace_connectors_of(
    name: &str,
    preset: Option<&str>,
    url: Option<&str>,
) -> BTreeSet<&'static str> {
    let mut found = BTreeSet::new();
    for label in [Some(name), preset].into_iter().flatten() {
        match_name(label, &mut found);
    }
    if let Some(host) = url
        .and_then(|u| url::Url::parse(u.trim()).ok())
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
    {
        let host = host.trim_end_matches('.');
        if let Some(service) = host.strip_suffix(".googleapis.com") {
            match service.trim_end_matches("mcp") {
                "gmail" => found.extend(["gmail"]),
                "calendar" => found.extend(["google-calendar"]),
                "drive" => found.extend(["google-drive"]),
                "docs" => found.extend(["google-docs"]),
                "sheets" => found.extend(["google-sheets"]),
                "slides" => found.extend(["google-slides"]),
                // Shared host of the REST APIs, Drive and Calendar included.
                "www" => found.extend(WORKSPACE_CONNECTORS),
                service if service.contains("workspace") => found.extend(WORKSPACE_CONNECTORS),
                _ => {}
            }
        }
    }
    found
}

fn match_name(label: &str, found: &mut BTreeSet<&'static str>) {
    let flat: String = label
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    for (needles, connector) in [
        (&["gmail", "googlemail"][..], "gmail"),
        (&["googlecalendar", "gcalendar", "gcal"], "google-calendar"),
        (&["googledrive", "gdrive"], "google-drive"),
        (&["googledocs", "gdocs"], "google-docs"),
        (&["googlesheets", "gsheets"], "google-sheets"),
        (&["googleslides", "gslides"], "google-slides"),
    ] {
        if needles.iter().any(|n| flat.contains(n)) {
            found.insert(connector);
        }
    }
    if ["googleworkspace", "gsuite", "gworkspace"]
        .iter()
        .any(|n| flat.contains(n))
    {
        found.extend(WORKSPACE_CONNECTORS);
    }
}
