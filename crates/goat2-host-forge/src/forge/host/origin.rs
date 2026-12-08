//! GitHub response parsing and Git remote origin parsing (GitHub, Azure DevOps).

use super::*;

pub(super) struct GhProcessOutput {
    pub(super) success: bool,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: Vec<u8>,
    pub(super) stderr: Vec<u8>,
}

/// Parse only a complete, included HTTP response; never infer status from free-form stderr.
pub(super) fn parse_github_included_response(raw: &[u8]) -> Result<(u16, Value), GitActionError> {
    let text = std::str::from_utf8(raw).map_err(|_| {
        GitActionError::ForgeFailed("Repository state could not be verified.".into())
    })?;
    let (headers, body) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .or_else(|| text.split_once("\n\r\n"))
        .ok_or_else(|| {
            GitActionError::ForgeFailed("Repository state could not be verified.".into())
        })?;
    let mut status = headers
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace();
    let version = status.next().unwrap_or_default();
    let code_text = status.next().unwrap_or_default();
    let code = if code_text.len() == 3 {
        code_text.parse::<u16>().ok()
    } else {
        None
    };
    let reason = status.collect::<Vec<_>>().join(" ");
    let mut json_content = false;
    let mut content_types = 0;
    for line in headers.lines().skip(1) {
        let (key, value) = line.split_once(':').ok_or_else(|| {
            GitActionError::ForgeFailed("Repository state could not be verified.".into())
        })?;
        if key.eq_ignore_ascii_case("content-type") {
            content_types += 1;
            let media = value
                .trim()
                .split(';')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            json_content = media == "application/json"
                || (media.starts_with("application/") && media.ends_with("+json"));
        }
    }
    if !matches!(version, "HTTP/1.1" | "HTTP/2.0" | "HTTP/3.0")
        || !json_content
        || content_types != 1
    {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    let code = code.ok_or_else(|| {
        GitActionError::ForgeFailed("Repository state could not be verified.".into())
    })?;
    if (code == 404 && reason != "Not Found") || (code == 200 && reason != "OK") {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    let value: Value = serde_json::from_str(body).map_err(|_| {
        GitActionError::ForgeFailed("Repository state could not be verified.".into())
    })?;
    if !value.is_object() {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    Ok((code, value))
}

pub(super) fn parse_github_lookup_response(
    output: GhProcessOutput,
) -> Result<PublishRepositoryLookup, GitActionError> {
    let (status, value) = parse_github_included_response(&output.stdout)?;
    let status_field_valid = value
        .get("status")
        .is_none_or(|field| field == "404" || field.as_u64() == Some(404));
    let errors_absent = value.get("errors").is_none_or(Value::is_null);
    if status == 404
        && output.exit_code == Some(1)
        && value.get("message").and_then(Value::as_str) == Some("Not Found")
        && status_field_valid
        && errors_absent
    {
        let stderr = std::str::from_utf8(&output.stderr).map_err(|_| {
            GitActionError::ForgeFailed("Repository state could not be verified.".into())
        })?;
        if stderr.trim() == "gh: Not Found (HTTP 404)" {
            return Ok(PublishRepositoryLookup::ConfirmedAbsent);
        }
    }
    if status != 200 || !output.success {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    if value
        .get("full_name")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(GitActionError::ForgeFailed(
            "Repository state could not be verified.".into(),
        ));
    }
    Ok(PublishRepositoryLookup::Existing {
        full_name: value
            .get("full_name")
            .and_then(Value::as_str)
            .map(str::to_owned),
        owner: value
            .get("owner")
            .and_then(Value::as_str)
            .map(str::to_owned),
        visibility: value
            .get("visibility")
            .and_then(Value::as_str)
            .map(str::to_owned),
        archived: value.get("archived").and_then(Value::as_bool),
    })
}

pub(super) fn safe_github_identity(value: Option<String>, allow_slash: bool) -> String {
    let value = value
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 256
                && v.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || b"-_.".contains(&b) || (allow_slash && b == b'/')
                })
        })
        .unwrap_or_else(|| "unknown".into());
    crate::worktree::redact::redact_log_text(&value)
}

pub(super) fn existing_publish_error(
    repository: &str,
    full_name: Option<String>,
    owner: Option<String>,
    visibility: Option<String>,
    archived: Option<bool>,
) -> ForgeHostError {
    let full_name = safe_github_identity(full_name, true);
    let owner = safe_github_identity(owner, false);
    let visibility = match visibility.as_deref() {
        Some("public") => "public",
        Some("private") => "private",
        Some("internal") => "internal",
        _ => "unknown",
    };
    let archived = match archived {
        Some(true) => "yes",
        Some(false) => "no",
        None => "unknown",
    };
    ForgeHostError::Precondition(format!(
        "Repository https://github.com/{repository} already exists (reported name: {full_name}, owner: {owner}, visibility: {visibility}, archived: {archived}). GOAT will not attach or push to it. Delete or rename it on GitHub before publishing again."
    ))
}

// Adapted from v1 packages/shared/src/git.ts:157-198 @ 916b5ccc1b2.
pub(in crate::forge) fn parse_origin(remote: &str) -> Option<(String, String)> {
    let remote = remote.trim();
    if let Some(server) = azure_server_origin(remote) {
        return Some(server);
    }
    let (host, path) = if remote.contains("://") {
        let url = url::Url::parse(remote).ok()?;
        if !matches!(url.scheme(), "https" | "http" | "ssh" | "git") {
            return None;
        }
        let name = url.host_str()?;
        // A web remote's explicit port is part of the forge host (GitHub Enterprise on :8443); an SSH
        // remote's port is only the SSH port (ssh://git@gitlab.example.com:2222/...), so it is dropped.
        let authority = match url.port() {
            Some(port) if matches!(url.scheme(), "https" | "http") => format!("{name}:{port}"),
            _ => name.to_owned(),
        };
        (
            authority.to_ascii_lowercase(),
            url.path().trim_matches('/').to_owned(),
        )
    } else {
        let (authority, path) = remote.split_once(':')?;
        let host = authority.rsplit('@').next()?.to_ascii_lowercase();
        if host.is_empty() || host.contains(['/', '\\', ' ']) {
            return None;
        }
        (host, path.trim_matches('/').to_owned())
    };
    let lower_path = path.to_ascii_lowercase();
    if let Some(azure) = azure_origin(&host, &lower_path) {
        return Some(azure);
    }
    let repository = lower_path
        .strip_suffix(".git")
        .unwrap_or(&lower_path)
        .to_owned();
    if repository.split('/').count() != 2
        || repository
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    Some((host, repository))
}
/// Azure DevOps Services hosts (the cloud service under both of its names).
pub(super) fn is_azure_devops_host(host: &str) -> bool {
    host == "dev.azure.com" || host.ends_with(".visualstudio.com")
}

/// Azure DevOps remotes keep v1's repository key: the web path up to and including _git/<name>,
/// lowercase, a trailing .git kept (v1 source-control-azure-devops shared/definition.ts:35-60,
/// docs/design/forge-azure-devops.md section 1). SSH spellings map to the web host.
pub(super) fn azure_origin(host: &str, path: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return None;
    }
    match (host, parts.as_slice()) {
        ("ssh.dev.azure.com", ["v3", org, project, repo]) => Some((
            "dev.azure.com".to_owned(),
            format!("{org}/{project}/_git/{repo}"),
        )),
        ("vs-ssh.visualstudio.com", ["v3", org, project, repo])
            if org.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') =>
        {
            Some((
                format!("{org}.visualstudio.com"),
                format!("{project}/_git/{repo}"),
            ))
        }
        _ if is_azure_devops_host(host) && parts.len() >= 2 && parts[parts.len() - 2] == "_git" => {
            Some((host.to_owned(), path.to_owned()))
        }
        _ => None,
    }
}

/// Azure DevOps Server runs on any host; its HTTP(S) remotes are known by the _git route
/// (v1 definition.ts:12, Orca repository-ref.ts parseGitHttpPath). The key keeps the port, since
/// servers on different ports are different servers (v1 parseChangeRequestUrl).
pub(super) fn azure_server_origin(remote: &str) -> Option<(String, String)> {
    let url = url::Url::parse(remote).ok()?;
    // HTTPS only: a stored credential is looked up under https://<host> (code review R2 P2).
    if url.scheme() != "https" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let name = url.host_str()?.to_ascii_lowercase();
    if is_azure_devops_host(&name) {
        return None;
    }
    let path = url.path().trim_matches('/').to_ascii_lowercase();
    let parts: Vec<&str> = path.split('/').collect();
    // <collection path...>/<project>/_git/<repo>: at least a collection and a project before _git.
    if parts.len() < 4
        || parts.len() > 6
        || parts[parts.len() - 2] != "_git"
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return None;
    }
    let host = match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name,
    };
    Some((host, path))
}
