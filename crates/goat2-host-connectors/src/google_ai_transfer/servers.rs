//! Which Google Workspace connectors an MCP server stands for.

use std::collections::BTreeSet;

use goat2_contracts::{McpServerConfig, McpServerInput};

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
    if let Some(url) = url.and_then(|u| url::Url::parse(u.trim()).ok())
        && let Some(host) = url.host_str().map(str::to_ascii_lowercase)
    {
        let host = host.trim_end_matches('.');
        // A relay to Google can only be told by an address that names the app.
        match_name(host, &mut found);
        for segment in url.path_segments().into_iter().flatten() {
            match_name(segment, &mut found);
        }
        for (_, value) in url.query_pairs() {
            match_name(&value, &mut found);
        }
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
    // Any argument can hold the address the program connects to, also as `--url=<address>`.
    for arg in args {
        let value = arg.split_once('=').map_or(arg.as_str(), |(_, value)| value);
        for address in [arg.as_str(), value] {
            found.extend(workspace_connectors_of("", None, Some(address)));
        }
    }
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

/// [workspace_connectors_of_config] for a server about to be saved. Empty when it is switched off.
pub fn workspace_connectors_of_input(
    name: &str,
    preset: Option<&str>,
    input: &McpServerInput,
) -> BTreeSet<&'static str> {
    match input {
        McpServerInput::Http {
            enabled: true, url, ..
        } => workspace_connectors_of(name, preset, Some(url)),
        McpServerInput::Stdio {
            enabled: true,
            command,
            args,
            ..
        } => workspace_connectors_of_program(name, preset, command, args),
        _ => BTreeSet::new(),
    }
}

/// The parts of a name: split at separators and at a capital after a small letter, without version
/// digits and without the words people put around a server's name.
fn parts(label: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut before = ' ';
    for c in label.chars() {
        let starts =
            c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit());
        if !c.is_ascii_alphanumeric() || starts {
            parts.push(String::new());
        }
        if c.is_ascii_alphanumeric()
            && let Some(part) = parts.last_mut()
        {
            part.push(c.to_ascii_lowercase());
        }
        before = c;
    }
    let bare = |part: String| {
        let mut part = part.trim_end_matches(|c: char| c.is_ascii_digit());
        for word in ["mcp", "server"] {
            part = [part.strip_suffix(word), part.strip_prefix(word)]
                .into_iter()
                .flatten()
                .find(|rest| !rest.is_empty())
                .unwrap_or(part);
        }
        part.to_owned()
    };
    parts
        .into_iter()
        .map(bare)
        .filter(|part| !part.is_empty())
        .collect()
}

/// Matches whole parts of a name, so `golang-docs` and `Pending calls` are no Google servers. The
/// long names are also found inside one part (`workgmail`), where they mean nothing else.
fn match_name(label: &str, found: &mut BTreeSet<&'static str>) {
    let parts = parts(label);
    let names = |long: &[&str], short: &[&str]| {
        parts
            .iter()
            .any(|part| long.iter().any(|name| part.contains(name)))
            || (0..parts.len()).any(|from| {
                (from + 1..=parts.len().min(from + 3)).any(|to| {
                    let joined = parts[from..to].concat();
                    long.contains(&joined.as_str()) || short.contains(&joined.as_str())
                })
            })
    };
    for (long, short, connector) in [
        (&["gmail", "googlemail"][..], &[][..], "gmail"),
        (
            &["googlecalendar"],
            &["gcalendar", "gcal"],
            "google-calendar",
        ),
        (&["googledrive"], &["gdrive"], "google-drive"),
        (&["googledocs"], &["gdocs"], "google-docs"),
        (&["googlesheets"], &["gsheets"], "google-sheets"),
        (&["googleslides"], &["gslides"], "google-slides"),
    ] {
        if names(long, short) {
            found.insert(connector);
        }
    }
    if names(&["googleworkspace"], &["gsuite", "gworkspace"]) {
        found.extend(WORKSPACE_CONNECTORS);
    }
}
