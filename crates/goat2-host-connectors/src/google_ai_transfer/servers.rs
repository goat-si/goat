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
    if let Some(url) = url.and_then(|u| url::Url::parse(u.trim()).ok()) {
        match_address(&url, &mut found);
    }
    found
}

/// Google's own address, or a relay to it whose address names the app: in its host, in either order, or
/// in its path or query, whole addresses included.
fn match_address(url: &url::Url, found: &mut BTreeSet<&'static str>) {
    let Some(host) = url.host_str() else {
        return;
    };
    match_google_host(host, found);
    match_in_address(host, found);
    let labels: Vec<&str> = host.rsplit('.').collect();
    match_in_address(&labels.join("."), found);

    let mut words = Vec::new();
    for segment in url.path_segments().into_iter().flatten() {
        // Read as a form only to undo the percent signs.
        for (name, value) in url::form_urlencoded::parse(segment.as_bytes()) {
            words.extend([name.into_owned(), value.into_owned()]);
        }
    }
    // Names first, so the values stay next to each other: vendor=google&app=calendar.
    words.extend(url.query_pairs().map(|(name, _)| name.into_owned()));
    words.extend(url.query_pairs().map(|(_, value)| value.into_owned()));
    // A repository of several servers names the one to run here: #subdirectory=src/gmail.
    words.extend(url.fragment().map(str::to_owned));
    let words: Vec<&str> = words.iter().flat_map(|text| words_in(text)).collect();
    for word in &words {
        match_google_host(word, found);
    }
    // The first label belongs to the path too: google.relay.example/calendar.
    let first = labels.last().copied().unwrap_or_default();
    match_in_address(&format!("{first}/{}", words.join("/")), found);
}

fn match_google_host(host: &str, found: &mut BTreeSet<&'static str>) {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let Some(service) = host.strip_suffix(".googleapis.com") else {
        return;
    };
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

/// The words of an argument or address, without the logins in it: a person's address says who they
/// are, not what the server reaches.
fn words_in(text: &str) -> impl Iterator<Item = &str> {
    text.split(['/', '?', '&', '=', ':', ',', ';', ' '])
        .map(|word| word.trim_matches(['\'', '"', '<', '>']))
        .filter(|word| !word.is_empty() && !is_email(word))
}

/// Strict, so that a package with a version (gmail-mcp@1.2.3) or a repository is no address.
fn is_email(word: &str) -> bool {
    word.split_once('@').is_some_and(|(name, domain)| {
        let labels: Vec<&str> = domain.split('.').collect();
        let plain = |label: &&str| {
            !label.is_empty() && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        };
        let letters = |label: &str| label.chars().all(|c| c.is_ascii_alphabetic());
        !name.is_empty()
            && labels.len() >= 2
            && labels.iter().all(plain)
            && domain.starts_with(|c: char| c.is_ascii_alphabetic())
            && labels
                .last()
                .is_some_and(|last| last.len() >= 2 && letters(last) && *last != "git")
    })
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
    let address = |text: &str| url::Url::parse(text).ok().filter(url::Url::has_host);
    let mut position = 0;
    for arg in args {
        // Any argument can hold the address the program connects to, also as URL=<address>.
        let (name, value) = arg.split_once('=').unwrap_or(("", arg));
        let (text, url) = match (address(arg), address(value)) {
            (Some(url), _) => ("", Some(url)),
            (None, Some(url)) => (name, Some(url)),
            (None, None) => (arg.as_str(), None),
        };
        if let Some(url) = url {
            match_address(&url, &mut found);
        }
        for word in words_in(text) {
            match_google_host(word, &mut found);
        }
        if arg.starts_with('-') {
            continue;
        }
        position += 1;
        if position == 1 || !is_path(arg) {
            match_name(&words_in(text).collect::<Vec<_>>().join("/"), &mut found);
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
    match_parts(label, &["mcp", "server"], found);
}

/// [match_name] for a part of an address, where more words say nothing about the app.
fn match_in_address(label: &str, found: &mut BTreeSet<&'static str>) {
    match_parts(
        label,
        &["mcp", "server", "servers", "api", "v", "sse"],
        found,
    );
}

/// Without the filler words, so google/mcp/calendar reads as google/calendar.
fn match_parts(label: &str, filler: &[&str], found: &mut BTreeSet<&'static str>) {
    let mut parts = parts(label);
    parts.retain(|part| !filler.contains(&part.as_str()));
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
