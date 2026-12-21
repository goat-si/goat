//! Remote URLs to repository identity: v1's remote host and path parsing, provider recognition,
//! credential stripping, and the choice of the primary remote.

use std::sync::LazyLock;

use goat2_contracts::{
    ProjectText, RepositoryIdentity, RepositoryIdentityLocator, RepositoryLocatorSource,
    RepositoryLocatorSourceKnown, RepositoryOrigin, SourceControlProviderKind,
};
use regex::Regex;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

/// A remote's host as v1 `parseGitRemoteHost` reads it: `host` keeps an HTTP port, `hostname` never does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteHost {
    host: String,
    hostname: String,
}

fn has_bracketed_host(text: &str) -> bool {
    let start = text.find("@[").map_or(0, |at| at + 1);
    text[start..].starts_with('[') && text.get(start + 1..).is_some_and(|rest| rest.contains(']'))
}

/// v1 `scpRemoteHost` (definition.ts:460-471): `user@host:path`, split as git's connect.c does.
fn scp_remote_host(remote: &str) -> Option<&str> {
    let colon = remote.find(':')?;
    if remote.contains("://") || remote.find('/').is_some_and(|slash| slash < colon) {
        return None;
    }
    let user_host = &remote[..colon];
    if has_bracketed_host(remote) || has_bracketed_host(user_host) {
        return None;
    }
    if user_host.starts_with('-') || remote[colon + 1..].starts_with('-') {
        return None;
    }
    let host = match user_host.rfind('@') {
        Some(at) if at > 0 => &user_host[at + 1..],
        _ => "",
    };
    (!host.trim().is_empty()).then_some(host)
}

/// v1 `userlessScpRemoteHost` (sourceControl.ts:5-10): `host:path` with no user.
fn userless_scp_remote_host(remote: &str) -> Option<&str> {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([^@:/\\\s]{2,}):/?(?:[^/\s]| )+(?:/+(?:[^/\s]| )+)*/*$"));
    let trimmed = remote.trim();
    let caps = PATTERN.captures(trimmed)?;
    let host = caps.get(1)?;
    // v1's `(?!:)`: `host::path` is not this form.
    if trimmed[host.end() + 1..].starts_with(':') {
        return None;
    }
    Some(host.as_str())
}

/// v1 `parseGitRemoteHost` (definition.ts:474-497). None for a remote that names no host (a local path).
fn parse_git_remote_host(remote_url: &str) -> Option<RemoteHost> {
    let trimmed = remote_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host = match scp_remote_host(trimmed).or_else(|| userless_scp_remote_host(trimmed)) {
        Some(host) => host.to_lowercase(),
        None => {
            let url = url::Url::parse(trimmed).ok()?;
            let hostname = url.host_str()?.to_lowercase();
            match url.port() {
                Some(port) if url.scheme() != "ssh" => format!("{hostname}:{port}"),
                _ => hostname,
            }
        }
    };
    if host.is_empty() {
        return None;
    }
    let hostname = match url::Url::parse(&format!("https://{host}")) {
        Ok(url) => url.host_str().unwrap_or_default().to_lowercase(),
        Err(_) => {
            static PORT: LazyLock<Regex> = LazyLock::new(|| re(r":\d+$"));
            PORT.replace(&host, "").to_lowercase()
        }
    };
    Some(RemoteHost { host, hostname })
}

fn has_label(hostname: &str, label: &str) -> bool {
    hostname.split('.').any(|part| part == label)
}

/// The host kind the built-in definitions recognize, in v1's recognition order (registry.ts:30-38); "unknown" for a
/// host none claims (definition.ts:500-506).
fn recognize_host(remote: &RemoteHost) -> &'static str {
    let h = remote.hostname.as_str();
    if matches!(h, "git.cafe" | "staging.git.cafe") {
        "gitcafe"
    } else if h == "origin.cursor.com" {
        "cursor-origin"
    } else if h == "codeberg.org" || has_label(h, "forgejo") || has_label(h, "gitea") {
        "forgejo"
    } else if h == "github.com" || h.ends_with(".ghe.com") || has_label(h, "github") {
        "github"
    } else if h == "altssh.gitlab.com" || h == "gitlab.com" || has_label(h, "gitlab") {
        "gitlab"
    } else if is_azure_hostname(h) {
        "azure-devops"
    } else if h == "bitbucket.org" || h.ends_with(".bitbucket.org") || has_label(h, "bitbucket") {
        "bitbucket"
    } else {
        "unknown"
    }
}

/// v1 registry `recognizeRemote` (definition.ts:740-748): None when the remote names no host.
fn recognize_remote(remote_url: &str) -> Option<&'static str> {
    parse_git_remote_host(remote_url).map(|remote| recognize_host(&remote))
}

/// azure-devops definition.ts:22-28.
fn is_azure_hostname(hostname: &str) -> bool {
    hostname == "dev.azure.com"
        || hostname.ends_with(".dev.azure.com")
        || hostname.ends_with(".visualstudio.com")
}

/// JavaScript `decodeURIComponent`: None for a malformed escape or bytes that are not UTF-8.
fn decode_uri_component(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// JavaScript `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// v1 `canonicalRepositoryPath` (git.ts:135-146).
fn canonical_repository_path(path: &str) -> String {
    path.split('/')
        .map(|segment| match decode_uri_component(segment) {
            Some(decoded) => encode_uri_component(&decoded.to_lowercase()).to_lowercase(),
            None => segment.to_lowercase(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn strip_git_suffix(path: &str) -> &str {
    let at = path.len().saturating_sub(4);
    if path.len() >= 4 && path.is_char_boundary(at) && path[at..].eq_ignore_ascii_case(".git") {
        &path[..path.len() - 4]
    } else {
        path
    }
}

/// v1 `lowerCaseRemote` (git.ts:148-150).
fn lower_case_remote(value: &str, drop_suffix: bool) -> String {
    let trimmed = value.trim().trim_end_matches('/');
    let kept = if drop_suffix {
        strip_git_suffix(trimmed)
    } else {
        trimmed
    };
    kept.to_lowercase()
}

/// v1 `parseGitRemoteRepository` (git.ts:157-205): host and repository path, lower case and without a port.
fn parse_git_remote_repository(value: &str, keep_git_suffix: bool) -> Option<(String, String)> {
    static URL_SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:ssh|https?|git)://"));
    static SCP: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)^(?:[^-@/\\:\s][^/\\:\s]*@)?(\[[0-9a-f:.]+\]|[^@:/\\\s\[\]]+):/?((?:[^/\s]| )+(?:/+(?:[^/\s]| )+)+)$",
        )
    });
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z]:"));
    static SLASHES: LazyLock<Regex> = LazyLock::new(|| re(r"/+"));
    let drop = |path: &str| -> String {
        if keep_git_suffix {
            path.to_owned()
        } else {
            strip_git_suffix(path).to_owned()
        }
    };
    let normalized = lower_case_remote(value, false);
    if URL_SCHEME.is_match(&normalized) {
        let url = url::Url::parse(&value.trim().to_lowercase()).ok()?;
        let path = canonical_repository_path(url.path().trim_end_matches('/'));
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if let Some(hostname) = url.host_str().filter(|h| !h.is_empty())
            && segments.len() > 1
        {
            return Some((
                hostname.to_owned(),
                drop(&segments.join("/")).trim_end_matches('/').to_owned(),
            ));
        }
    }
    if DRIVE.is_match(&normalized) {
        return None;
    }
    let caps = SCP.captures(&normalized)?;
    let scp_host = caps.get(1)?.as_str();
    let scp_path = caps.get(2)?.as_str();
    let path = drop(&canonical_repository_path(
        &SLASHES.replace_all(scp_path, "/"),
    ))
    .trim_end_matches('/')
    .to_owned();
    if !scp_host.starts_with('[') {
        return Some((scp_host.to_owned(), path));
    }
    let url = url::Url::parse(&format!("ssh://{scp_host}")).ok()?;
    Some((url.host_str()?.to_owned(), path))
}

/// v1 `normalizeGitRemoteUrl` (git.ts:212-225): `host/path`, or the remote without password, query and fragment.
fn normalize_git_remote_url(value: &str) -> String {
    static URL: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([a-z][a-z0-9+.-]*)://(?:([^/?#]*)@)?([^?#]*)"));
    if let Some((host, path)) = parse_git_remote_repository(value, false) {
        return format!("{host}/{path}");
    }
    let remote = lower_case_remote(value, true);
    let Some(caps) = URL.captures(&remote) else {
        return remote;
    };
    let scheme = caps.get(1).map_or("", |m| m.as_str());
    let userinfo = caps.get(2).map_or("", |m| m.as_str());
    let rest = caps.get(3).map_or("", |m| m.as_str());
    let user = userinfo.split(':').next().unwrap_or_default();
    let login = if scheme == "ssh" && !user.is_empty() {
        format!("{user}@")
    } else {
        String::new()
    };
    lower_case_remote(&format!("{scheme}://{login}{rest}"), true)
}

/// v1 registry `repositoryKeyFromRemote` (definition.ts:749-758) with the gitlab, bitbucket and azure-devops
/// spellings (their definition.ts:27-36, 29-38, 35-47).
pub fn repository_key_from_remote(remote_url: &str) -> String {
    static GITLAB_ALT_SSH: LazyLock<Regex> = LazyLock::new(|| re(r"^altssh\.gitlab\.com/(.+)$"));
    static BITBUCKET_SSH: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(?:alt)?ssh\.bitbucket\.org/([^/]+/[^/]+)$"));
    static AZURE_SSH: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^(ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)/v3/([^/]+)/([^/]+)/([^/]+)$")
    });
    let key = normalize_git_remote_url(remote_url);
    let Some((host, path)) = parse_git_remote_repository(remote_url, true) else {
        return key;
    };
    let written = format!("{host}/{path}");
    let drop_git = |key: String| key.strip_suffix(".git").map(str::to_owned).unwrap_or(key);
    if let Some(caps) = GITLAB_ALT_SSH.captures(&written) {
        return drop_git(format!("gitlab.com/{}", &caps[1]));
    }
    if let Some(caps) = BITBUCKET_SSH.captures(&written) {
        return drop_git(format!("bitbucket.org/{}", &caps[1]));
    }
    if let Some(caps) = AZURE_SSH.captures(&written) {
        let (organization, project, repository) = (&caps[2], &caps[3], &caps[4]);
        return if &caps[1] == "ssh.dev.azure.com" {
            format!("dev.azure.com/{organization}/{project}/_git/{repository}")
        } else {
            format!("{organization}.visualstudio.com/{project}/_git/{repository}")
        };
    }
    if is_azure_hostname(&host) {
        return written;
    }
    key
}

/// v1 `repositoryPathFromRemoteUrl` (SourceControlProvider.ts:106-121): the repository path as written.
fn repository_path_from_remote_url(url: &str) -> Option<String> {
    static URL_SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:ssh|https?|git)://"));
    static QUERY: LazyLock<Regex> = LazyLock::new(|| re(r"[?#].*$"));
    const TAIL: &str = r"((?:[^/\s]+/)+[^/\s]+?)(?:\.git)?/?$";
    static SCP_USER: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)^[^@/:\s]+@[^:/\s]+:/?{TAIL}")));
    static SCP_USERLESS: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)^[^@:/\\\s]{{2,}}:/?{TAIL}")));
    static SCP_USERLESS_DOUBLE_COLON: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)^[^@:/\\\s]{2,}::"));
    static WITH_SCHEME: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)^(?:ssh|https?|git)://[^/]+/{TAIL}")));
    let remote = url.trim();
    let trimmed = if URL_SCHEME.is_match(remote) {
        QUERY.replace(remote, "").into_owned()
    } else {
        remote.to_owned()
    };
    if trimmed.is_empty() {
        return None;
    }
    let caps = SCP_USER
        .captures(&trimmed)
        .or_else(|| {
            // v1's `(?!:)` after the userless host.
            (!SCP_USERLESS_DOUBLE_COLON.is_match(&trimmed))
                .then(|| SCP_USERLESS.captures(&trimmed))
                .flatten()
        })
        .or_else(|| WITH_SCHEME.captures(&trimmed))?;
    let path = caps.get(1)?.as_str().trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// v1 `repositoryPathOf` (RepositoryIdentityResolver.ts:147-157).
fn repository_path_of(canonical_key: &str, remote_url: &str) -> String {
    let canonical_path = canonical_key
        .split('/')
        .skip(1)
        .collect::<Vec<_>>()
        .join("/");
    let Some(display_path) = repository_path_from_remote_url(remote_url) else {
        return canonical_path;
    };
    let wanted = canonical_repository_path(&canonical_path);
    [display_path.clone(), format!("{display_path}.git")]
        .into_iter()
        .find(|path| canonical_repository_path(path) == wanted)
        .unwrap_or(canonical_path)
}

/// v1 `isLocalRemoteUrl` (:46-54): local paths would give unrelated repositories one identity.
fn is_local_remote_url(url: &str) -> bool {
    static FILE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^file:"));
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z][a-z0-9+.-]*://"));
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z]:[\\/]"));
    if FILE.is_match(url) {
        return true;
    }
    if SCHEME.is_match(url) {
        return false;
    }
    if DRIVE.is_match(url) {
        return true;
    }
    match (url.find(':'), url.find(['\\', '/'])) {
        (None, _) => true,
        (Some(colon), Some(slash)) => slash < colon,
        (Some(_), None) => false,
    }
}

/// v1 `isInsteadOfShorthand` (:57-62): `github:owner/repo` reads as scp syntax with a dotless host.
fn is_insteadof_shorthand(url: &str) -> bool {
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z][a-z0-9+.-]*://"));
    !SCHEME.is_match(url) && parse_git_remote_host(url).is_some_and(|r| !r.hostname.contains('.'))
}

/// A remote URL with no credential (#3236, P0-01.4): userinfo, query and fragment go, in URL and scp syntax.
pub fn strip_remote_credentials(url: &str) -> String {
    static WITH_SCHEME: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([a-zA-Z][a-zA-Z0-9+.-]*)://(?:[^/?#]*@)?([^/?#]*)([^?#]*)"));
    let trimmed = url.trim();
    if let Some(caps) = WITH_SCHEME.captures(trimmed) {
        return format!("{}://{}{}", &caps[1], &caps[2], &caps[3]);
    }
    // scp form '[user[:password]@]host:path': a query or fragment goes, then everything up to the last '@'
    // before the first '/'.
    let kept = trimmed
        .find(['?', '#'])
        .map_or(trimmed, |at| &trimmed[..at]);
    let path_start = kept.find('/').unwrap_or(kept.len());
    match kept[..path_start].rfind('@') {
        Some(at) => kept[at + 1..].to_owned(),
        None => kept.to_owned(),
    }
}

/// v1 `parseConfiguredRemoteUrls` (:66-74): the first configured URL of each remote (git fetches from it).
fn parse_configured_remote_urls(config: &str) -> Vec<(String, String)> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| re(r"^remote\.(\S+)\.url (.+)$"));
    let mut urls: Vec<(String, String)> = Vec::new();
    for line in config.split('\n') {
        if let Some(caps) = LINE.captures(line)
            && !urls.iter().any(|(name, _)| name == &caps[1])
        {
            urls.push((caps[1].to_owned(), caps[2].to_owned()));
        }
    }
    urls
}

/// True when `url` uses SSH (`ssh://...`) or SCP (`[user@]host:path`) syntax rather than HTTP(S).
fn is_ssh_or_scp_remote(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.to_ascii_lowercase().starts_with("ssh://")
        || scp_remote_host(trimmed).is_some()
        || userless_scp_remote_host(trimmed).is_some()
}

/// Replaces only the host segment of a credential-stripped SSH/SCP URL with `resolved_host`
/// for canonical key computation (never mutating the exposed `locator.remote_url`).
fn replace_ssh_remote_host(stripped_url: &str, resolved_host: &str) -> Option<String> {
    let trimmed = stripped_url.trim();
    if trimmed.to_ascii_lowercase().starts_with("ssh://") {
        let mut parsed = url::Url::parse(trimmed).ok()?;
        parsed.set_host(Some(resolved_host)).ok()?;
        return Some(parsed.to_string());
    }
    let colon = trimmed.find(':')?;
    Some(format!("{resolved_host}{}", &trimmed[colon..]))
}

/// Resolves an SSH/SCP remote URL's host alias to its canonical hostname via `resolve_alias`,
/// returning a key-computation URL when the alias maps cleanly (requiring a recognized public
/// forge when the original alias already contained a dot).
fn canonical_url_for_ssh_alias(
    stripped_url: &str,
    resolve_alias: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    if !is_ssh_or_scp_remote(stripped_url) {
        return None;
    }
    let remote = parse_git_remote_host(stripped_url)?;
    if recognize_host(&remote) != "unknown" {
        return None;
    }
    let resolved = resolve_alias(&remote.hostname)?;
    let resolved_remote = RemoteHost {
        host: resolved.clone(),
        hostname: resolved.clone(),
    };
    if remote.hostname.contains('.') && recognize_host(&resolved_remote) == "unknown" {
        return None;
    }
    replace_ssh_remote_host(stripped_url, &resolved)
}

/// v1 `parseRemoteFetchUrls` (:76-103) with the #3236 rule: only a configured URL is ever kept. A remote whose
/// configured URL is an insteadOf shorthand (unless confirmed as an explicit SSH `Host` alias) or that has
/// no configured URL (legacy remotes, a config read that failed) is skipped. Every URL kept is stripped of credentials.
fn parse_remote_fetch_urls(
    stdout: &str,
    configured: &[(String, String)],
    resolve_alias: &dyn Fn(&str) -> Option<String>,
) -> Vec<(String, String, Option<String>)> {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(\S+)\t(.+) \((fetch|push)\)(?:\s+\[[^\]]+\])?$"));
    let mut remotes: Vec<(String, String, Option<String>)> = Vec::new();
    for line in stdout.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(caps) = LINE.captures(line) else {
            continue;
        };
        let (name, direction) = (&caps[1], &caps[3]);
        let configured_url = configured
            .iter()
            .find(|(configured_name, _)| configured_name == name)
            .map(|(_, url)| url.as_str());
        let Some(raw_remote_url) = configured_url else {
            continue;
        };
        if direction != "fetch"
            || name.is_empty()
            || raw_remote_url.is_empty()
            || is_local_remote_url(raw_remote_url)
        {
            continue;
        }
        let remote_url = strip_remote_credentials(raw_remote_url);
        let ssh_key_url = canonical_url_for_ssh_alias(&remote_url, resolve_alias);
        if is_insteadof_shorthand(raw_remote_url) && ssh_key_url.is_none() {
            continue;
        }
        match remotes.iter_mut().find(|(existing, _, _)| existing == name) {
            Some(entry) => {
                entry.1 = remote_url;
                entry.2 = ssh_key_url;
            }
            None => remotes.push((name.to_owned(), remote_url, ssh_key_url)),
        }
    }
    remotes
}

fn remote_entry<'a>(
    remotes: &'a [(String, String, Option<String>)],
    name: &str,
) -> Option<(&'a str, Option<&'a str>)> {
    remotes
        .iter()
        .find(|(remote, _, _)| remote == name)
        .map(|(_, url, key_url)| (url.as_str(), key_url.as_deref()))
}

/// v1 `pickMarkedRemote` (:108-133): the remote `gh repo set-default` marked.
fn pick_marked_remote(
    remotes: &[(String, String, Option<String>)],
    resolved: &str,
) -> Option<(String, String, Option<String>)> {
    static MARK: LazyLock<Regex> = LazyLock::new(|| re(r"^remote\.(.+)\.gh-resolved\s+(\S+)$"));
    let marks: Vec<(&str, &str, Option<&str>, String)> = resolved
        .split('\n')
        .filter_map(|line| {
            let caps = MARK.captures(line.trim())?;
            let name = caps.get(1)?.as_str();
            let (url, key_url) = remote_entry(remotes, name)?;
            Some((name, url, key_url, caps.get(2)?.as_str().to_owned()))
        })
        .collect();
    let [(name, url, key_url, value)] = marks.as_slice() else {
        return None;
    };
    if value.as_str() == "base" {
        return Some((
            (*name).to_owned(),
            (*url).to_owned(),
            key_url.map(str::to_owned),
        ));
    }
    let effective = key_url.unwrap_or(url);
    let host = parse_git_remote_host(effective)?.host;
    let marked_path = canonical_repository_path(value);
    remotes
        .iter()
        .find(|(_, candidate, cand_key)| {
            let cand_eff = cand_key.as_deref().unwrap_or(candidate);
            parse_git_remote_host(cand_eff).is_some_and(|r| r.host == host)
                && normalize_git_remote_url(cand_eff)
                    .split('/')
                    .skip(1)
                    .collect::<Vec<_>>()
                    .join("/")
                    == marked_path
        })
        .cloned()
}

/// v1 `pickPrimaryRemote` (:135-153): the marked remote, else upstream, else origin, else the first by name.
fn pick_primary_remote(
    remotes: &[(String, String, Option<String>)],
    resolved: &str,
) -> Option<(String, String, Option<String>)> {
    if let Some(marked) = pick_marked_remote(remotes, resolved) {
        return Some(marked);
    }
    for preferred in ["upstream", "origin"] {
        if let Some((url, key_url)) = remote_entry(remotes, preferred) {
            return Some((
                preferred.to_owned(),
                url.to_owned(),
                key_url.map(str::to_owned),
            ));
        }
    }
    remotes.iter().min_by(|a, b| a.0.cmp(&b.0)).cloned()
}

fn text(value: &str) -> Option<ProjectText> {
    ProjectText::parse(value).ok()
}

/// v1 `buildRepositoryOrigin` (:213-224).
fn build_repository_origin(
    origin_url: Option<(&str, Option<&str>)>,
    canonical_key: &str,
) -> Option<RepositoryOrigin> {
    let (origin_url, origin_key_url) = origin_url?;
    let effective = origin_key_url.unwrap_or(origin_url);
    let origin_key = repository_key_from_remote(effective);
    if origin_key == canonical_key {
        return None;
    }
    let display_name = repository_path_of(&origin_key, effective);
    Some(RepositoryOrigin {
        canonical_key: text(&origin_key)?,
        remote_url: text(origin_url),
        display_name: text(&display_name),
    })
}

/// v1 `buildRepositoryIdentity` (:226-258), canonicalizing SSH host aliases strictly for the key
/// while keeping the exposed `locator.remote_url` credential-stripped as configured.
fn build_repository_identity(
    remote_name: &str,
    remote_url: &str,
    key_url: Option<&str>,
    origin_url: Option<(&str, Option<&str>)>,
    root_path: Option<&str>,
) -> Option<RepositoryIdentity> {
    let effective_url = key_url.unwrap_or(remote_url);
    let canonical_key = repository_key_from_remote(effective_url);
    let provider = recognize_remote(effective_url);
    let repository_path = repository_path_of(&canonical_key, effective_url);
    let segments: Vec<&str> = repository_path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let origin = build_repository_origin(origin_url, &canonical_key);
    Some(RepositoryIdentity {
        canonical_key: text(&canonical_key)?,
        locator: RepositoryIdentityLocator {
            source: RepositoryLocatorSource::from(RepositoryLocatorSourceKnown::GitRemote),
            remote_name: text(remote_name)?,
            remote_url: text(remote_url)?,
        },
        web_url: None,
        root_path: root_path.and_then(text),
        display_name: text(&repository_path),
        provider: provider.and_then(|kind| SourceControlProviderKind::parse(kind).ok()),
        owner: segments.first().and_then(|s| text(s)),
        name: segments.last().and_then(|s| text(s)),
        origin,
    })
}

/// Parses NUL-delimited `git config --local --null --get-all goat2.managedCanonicalUrl` output
/// from a bare repository's own local config. Counts all entries (including empty ones) before
/// validating so duplicate/empty records fail closed, rejects local paths and `insteadOf`
/// shorthands, and strips credentials.
fn parse_managed_canonical_url_null(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let body = raw.strip_suffix('\0')?;
    let mut entries = body.split('\0');
    let first = entries.next()?;
    // Any second entry (even empty) is ambiguous and fails closed.
    if entries.next().is_some() {
        return None;
    }
    let trimmed = first.trim();
    if trimmed.is_empty() || is_local_remote_url(trimmed) || is_insteadof_shorthand(trimmed) {
        return None;
    }
    Some(strip_remote_credentials(trimmed))
}

/// The identity from `git remote -v` and `git config --get-regexp ^remote\..*\.(url|gh-resolved)$`
/// output, with optional bare-repository local `goat2.managedCanonicalUrl` and SSH alias lookup.
pub fn identity_from_git_output_with_ssh(
    remote_v: &str,
    config: &str,
    managed_canonical_null: Option<&str>,
    root_path: Option<&str>,
    resolve_alias: &dyn Fn(&str) -> Option<String>,
) -> Option<RepositoryIdentity> {
    let configured = parse_configured_remote_urls(config);
    let remotes = parse_remote_fetch_urls(remote_v, &configured, resolve_alias);
    if let Some((remote_name, remote_url, key_url)) = pick_primary_remote(&remotes, config) {
        let origin_entry = remote_entry(&remotes, "origin");
        return build_repository_identity(
            &remote_name,
            &remote_url,
            key_url.as_deref(),
            origin_entry,
            root_path,
        );
    }
    let managed_url = managed_canonical_null.and_then(parse_managed_canonical_url_null)?;
    build_repository_identity(
        "origin",
        &managed_url,
        None,
        Some((&managed_url, None)),
        root_path,
    )
}

/// The identity from `git remote -v` and `git config --get-regexp ^remote\..*\.(url|gh-resolved)$`
/// output, with an optional bare-repository local `goat2.managedCanonicalUrl` (`--null --get-all`).
pub fn identity_from_git_output_with_managed(
    remote_v: &str,
    config: &str,
    managed_canonical_null: Option<&str>,
    root_path: Option<&str>,
) -> Option<RepositoryIdentity> {
    identity_from_git_output_with_ssh(remote_v, config, managed_canonical_null, root_path, &|_| {
        None
    })
}

/// The identity from `git remote -v` and `git config --get-regexp ^remote\..*\.(url|gh-resolved)$`
/// output (v1 `resolveRepositoryIdentityFromCacheKey`, :375-411).
pub fn identity_from_git_output(
    remote_v: &str,
    config: &str,
    root_path: Option<&str>,
) -> Option<RepositoryIdentity> {
    identity_from_git_output_with_managed(remote_v, config, None, root_path)
}
