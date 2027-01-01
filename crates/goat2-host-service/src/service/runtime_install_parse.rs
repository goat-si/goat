//! Parse runtime probe output and link-child status.

use super::*;

/// Reads [probe_script]'s output.
#[must_use]
pub fn parse_probe(stdout: &str) -> ProbeFacts {
    let mut facts = ProbeFacts {
        record: parse_record(stdout),
        platform: parse_remote_platform(stdout),
        ..ProbeFacts::default()
    };
    if stdout.lines().any(|l| l == "REC_MISSING") {
        facts.record = None;
    }
    for line in stdout.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["CAND", runtime, source, command, real, version] => {
                let source = match *source {
                    "provider" => Source::Provider,
                    "path" => Source::Path,
                    "next" => Source::Next,
                    "desktop" => Source::Desktop,
                    "npm" => Source::Npm,
                    "child" => Source::LinkChild,
                    _ => continue,
                };
                if program_of(runtime).is_none() || !command.starts_with('/') {
                    continue;
                }
                facts.candidates.push(Candidate {
                    runtime: (*runtime).to_owned(),
                    source,
                    command: (*command).to_owned(),
                    real: (*real).to_owned(),
                    version_text: strip_ansi(version).trim().to_owned(),
                    npm: None,
                    desktop_cli: None,
                    bun: None,
                    vite_plus: None,
                    brew: None,
                    no_version: NoVersion::Unsaid,
                    link_child: None,
                    writable: None,
                    windows: false,
                });
            }
            ["NPM", command, prefix, npm_ok, reported, rest @ ..] if rest.len() <= 2 => {
                let path_npm = rest
                    .first()
                    .map(|p| p.trim())
                    .filter(|p| p.starts_with('/'))
                    .map(str::to_owned);
                let writable = rest.get(1).is_some_and(|w| w.trim() == "1");
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.npm.get_or_insert(NpmFacts {
                        prefix: (*prefix).to_owned(),
                        npm_present: *npm_ok == "1",
                        reported_prefix: (*reported).trim().to_owned(),
                        node: None,
                        npm_cli: None,
                        path_npm: path_npm.clone(),
                        writable,
                    });
                }
            }
            ["BUN", command, root, root_real, bun, link, package_name] => {
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.bun.get_or_insert(BunFacts {
                        root: (*root).to_owned(),
                        root_real: (*root_real).trim().to_owned(),
                        bun: (*bun).trim().to_owned(),
                        link: (*link).to_owned(),
                        package_name: (*package_name).trim().to_owned(),
                    });
                }
            }
            ["VP", command, vp, package_name] => {
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.vite_plus.get_or_insert(VitePlusFacts {
                        vp: (*vp).trim().to_owned(),
                        package_name: (*package_name).trim().to_owned(),
                    });
                }
            }
            ["BREW", command, brew] => {
                let brew = brew.trim();
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    if !brew.is_empty() {
                        cand.brew.get_or_insert_with(|| brew.to_owned());
                    }
                }
            }
            ["MISS", command, why] => {
                let why = match *why {
                    "empty" => NoVersion::Empty,
                    "late" => NoVersion::Late,
                    "busy" => NoVersion::Busy,
                    "held" => NoVersion::Held,
                    _ => continue,
                };
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.no_version = why;
                }
            }
            ["WRITABLE", command, flag] => {
                let writable = *flag == "1";
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.writable = Some(writable);
                }
            }
            ["SHIM", command, cli] => {
                let cli = unquote_sh(cli).unwrap_or_default();
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.desktop_cli.get_or_insert(cli.clone());
                }
            }
            ["CHILD", command, status] => {
                let status = parse_link_child_status(status);
                for cand in facts
                    .candidates
                    .iter_mut()
                    .filter(|c| c.command == *command)
                {
                    cand.link_child.get_or_insert(status);
                }
            }
            ["APP", runtime, path, version] if *runtime == OPENCODEX => {
                facts.apps.push(DesktopApp {
                    path: (*path).to_owned(),
                    version: (!version.trim().is_empty()).then(|| version.trim().to_owned()),
                });
            }
            ["ALSO", runtime, command, real]
                if program_of(runtime).is_some() && command.starts_with('/') =>
            {
                facts.also.push((
                    (*runtime).to_owned(),
                    (*command).to_owned(),
                    (*real).to_owned(),
                ));
            }
            _ => {}
        }
    }
    facts
}

/// Reads `ocx-child status --json` (OpenCodex native/ocx-child/src/cli.rs `cmd_status`); an answer
/// that is no JSON object leaves every field unknown.
#[must_use]
pub fn parse_link_child_status(stdout: &str) -> LinkChildStatus {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return LinkChildStatus::default();
    };
    LinkChildStatus {
        attached: match value.get("runtimeRole").and_then(serde_json::Value::as_str) {
            Some("client") => Some(true),
            Some("standalone") => Some(false),
            _ => None,
        },
        running: value
            .pointer("/proxy/running")
            .and_then(serde_json::Value::as_bool),
        port: value
            .pointer("/listen/port")
            .and_then(serde_json::Value::as_u64)
            .and_then(|port| u16::try_from(port).ok()),
    }
}

/// Whether `cand` is OpenCodex Remote Link's lightweight agent: found where the Home plants it, or
/// a file named `ocx-child` (`ocx-child.exe` on Windows).
#[must_use]
pub fn is_link_child(cand: &Candidate) -> bool {
    let base = cand
        .command
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    cand.source == Source::LinkChild || base == "ocx-child" || base == "ocx-child.exe"
}

/// The kind of an OpenCodex candidate that is the Remote Link agent, None for any other.
pub(crate) fn link_child_kind(cand: &Candidate) -> Option<InstallKind> {
    is_link_child(cand)
        .then(|| InstallKind::OpenCodexLinkChild(cand.link_child.unwrap_or_default()))
}

/// Removes ANSI CSI (`\x1b[...m`) and OSC (`\x1b]...(\x07|\x1b\\)`) escape sequences so colored
/// `--version` output parses cleanly.
#[must_use]
pub fn strip_ansi(input: &str) -> String {
    if !input.contains('\x1b') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

/// Reads one POSIX single-quoted word (`'a'"'"'b'` too); None for anything else.
pub(super) fn unquote_sh(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        if let Some(body) = rest.strip_prefix('\'') {
            let end = body.find('\'')?;
            out.push_str(&body[..end]);
            rest = &body[end + 1..];
        } else if let Some(body) = rest.strip_prefix("\"'\"") {
            out.push('\'');
            rest = body;
        } else if let Some(body) = rest.strip_prefix("\\'") {
            out.push('\'');
            rest = body;
        } else {
            return None;
        }
    }
    Some(out)
}
