//! Which Google Workspace connectors an MCP server stands for.

use std::collections::BTreeSet;

use goat2_contracts::McpServerConfig;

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

/// [workspace_connectors_of] for a server started as a program: its name, the program, and the
/// arguments that name a package or script. A folder it is pointed at says nothing about it.
fn workspace_connectors_of_program(
    name: &str,
    preset: Option<&str>,
    command: &str,
    args: &[String],
) -> BTreeSet<&'static str> {
    let mut found = workspace_connectors_of(name, preset, None);
    let program = command.rsplit(['/', '\\']).next().unwrap_or(command);
    match_name(program, &mut found);
    let is_path = |arg: &str| arg.starts_with(['/', '.', '~']) || arg.contains(":\\");
    for (at, arg) in args.iter().filter(|arg| !arg.starts_with('-')).enumerate() {
        if at == 0 || !is_path(arg) {
            match_name(arg, &mut found);
        }
    }
    found
}

/// [workspace_connectors_of] for a configured server, whatever its transport.
pub fn workspace_connectors_of_config(
    name: &str,
    preset: Option<&str>,
    config: &McpServerConfig,
) -> BTreeSet<&'static str> {
    match config {
        McpServerConfig::Http { url, .. } => workspace_connectors_of(name, preset, Some(url)),
        McpServerConfig::Stdio { command, args, .. } => {
            workspace_connectors_of_program(name, preset, command, args)
        }
    }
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
