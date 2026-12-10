//! Azure repository identity, ported from forge-helper's azure-devops-ref.ts.

use serde_json::Value;
use url::Url;

use super::super::v1_wire::Admitted;
use crate::forge::ForgeError;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct RepoRef {
    pub host: String,
    pub project: String,
    pub repository: String,
    pub api_base_url: String,
    pub web_base_url: String,
    pub organization_url: String,
    pub organization: Option<String>,
}

fn decode_segment(value: &str) -> String {
    let mut bytes = Vec::with_capacity(value.len());
    let src = value.as_bytes();
    let mut i = 0;
    while i < src.len() {
        if src[i] == b'%' {
            if i + 2 >= src.len() {
                return value.to_owned();
            }
            let Some(h) = (src[i + 1] as char).to_digit(16) else {
                return value.to_owned();
            };
            let Some(l) = (src[i + 2] as char).to_digit(16) else {
                return value.to_owned();
            };
            bytes.push((h * 16 + l) as u8);
            i += 3;
        } else {
            bytes.push(src[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| value.to_owned())
}

pub(super) fn encode_segment(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn join(origin: &str, parts: &[String]) -> String {
    let suffix = parts
        .iter()
        .map(|part| encode_segment(part))
        .collect::<Vec<_>>()
        .join("/");
    if suffix.is_empty() {
        origin.trim_end_matches('/').to_owned()
    } else {
        format!("{}/{suffix}", origin.trim_end_matches('/'))
    }
}

fn org_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name.as_bytes()[name.len() - 1].is_ascii_alphanumeric()
}

pub(super) fn for_key(origin: &str, host: &str, repository: &str) -> Option<RepoRef> {
    let base = Url::parse(origin).ok()?;
    if base.origin().ascii_serialization() != origin
        || !base.username().is_empty()
        || base.password().is_some()
    {
        return None;
    }
    let authority = match base.port() {
        Some(port) => format!("{}:{port}", base.host_str()?),
        None => base.host_str()?.to_owned(),
    };
    if !authority.eq_ignore_ascii_case(host)
        || repository.is_empty()
        || repository.starts_with('/')
        || repository
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '?' | '#' | '\\'))
        || repository
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return None;
    }
    let url = Url::parse(&format!("{origin}/{repository}")).ok()?;
    if url.origin() != base.origin() || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let name = url.host_str()?.to_ascii_lowercase();
    let cloud = name == "dev.azure.com";
    let visual = name.ends_with(".visualstudio.com");
    if !matches!(url.scheme(), "http" | "https") || ((cloud || visual) && url.scheme() != "https") {
        return None;
    }
    let path = url.path().trim_end_matches('/');
    let path = if path.to_ascii_lowercase().ends_with(".git") {
        &path[..path.len() - 4]
    } else {
        path
    };
    let mut parts: Vec<String> = path
        .split('/')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(decode_segment)
        .collect();
    let project_index = if cloud {
        1
    } else if visual
        && parts
            .first()
            .is_some_and(|p| p.eq_ignore_ascii_case("defaultcollection"))
    {
        1
    } else {
        0
    };
    if (cloud || visual)
        && parts
            .get(project_index)
            .is_some_and(|p| p.eq_ignore_ascii_case("_git"))
    {
        let repo = parts.get(project_index + 1)?.clone();
        parts.insert(project_index, repo);
    }
    let git = parts.iter().position(|p| p.eq_ignore_ascii_case("_git"))?;
    if git < 1 || git + 2 != parts.len() {
        return None;
    }
    let prefix = &parts[..git - 1];
    let project = parts[git - 1].clone();
    let repository = parts[git + 1].clone();
    if project.is_empty() || repository.is_empty() {
        return None;
    }
    let organization = if cloud {
        if prefix.len() != 1 || !org_name(&prefix[0]) {
            return None;
        }
        Some(prefix[0].clone())
    } else if visual {
        let org = name.strip_suffix(".visualstudio.com")?;
        if prefix.len() != project_index || !org_name(org) {
            return None;
        }
        Some(org.to_owned())
    } else {
        None
    };
    let root = if cloud {
        "https://dev.azure.com"
    } else {
        origin
    };
    let mut project_parts = prefix.to_vec();
    project_parts.push(project.clone());
    let api_base_url = join(root, &project_parts);
    project_parts.extend(["_git".to_owned(), repository.clone()]);
    let web_base_url = join(root, &project_parts);
    let organization_url = if visual {
        origin.to_owned()
    } else {
        join(root, prefix)
    };
    Some(RepoRef {
        host: if cloud || visual { name } else { authority },
        project,
        repository,
        api_base_url,
        web_base_url,
        organization_url,
        organization,
    })
}

pub(super) fn admitted(params: &Value, credential: &Admitted) -> Result<RepoRef, ForgeError> {
    let secret = credential.value().expose();
    if credential.provider() != "azure-devops"
        || secret.is_empty()
        || !secret.bytes().all(|b| (0x21..=0x7e).contains(&b))
    {
        return Err(ForgeError::Unavailable);
    }
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Unavailable)?;
    let repository = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Unavailable)?;
    for_key(credential.origin(), host, repository).ok_or(ForgeError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_wire::replay_support::admitted_from;
    use serde_json::json;

    #[test]
    fn server_and_cloud_repository_paths() {
        let server = for_key(
            "http://localhost:8080",
            "localhost:8080",
            "collection/My%20Project/_git/Repo.git",
        )
        .unwrap();
        assert_eq!(
            server.api_base_url,
            "http://localhost:8080/collection/My%20Project"
        );
        assert_eq!(server.organization_url, "http://localhost:8080/collection");
        assert_eq!(server.repository, "Repo");
        let cloud = for_key("https://dev.azure.com", "dev.azure.com", "acme/_git/repo").unwrap();
        assert_eq!(
            cloud.web_base_url,
            "https://dev.azure.com/acme/repo/_git/repo"
        );
        let visual = for_key(
            "https://acme.visualstudio.com",
            "acme.visualstudio.com",
            "DefaultCollection/_git/repo",
        )
        .unwrap();
        assert_eq!(visual.organization_url, "https://acme.visualstudio.com");
        assert_eq!(
            visual.web_base_url,
            "https://acme.visualstudio.com/DefaultCollection/repo/_git/repo"
        );
    }

    #[test]
    fn rejects_untrusted_targets_and_credentials() {
        assert!(for_key("https://dev.azure.com", "evil.example", "org/p/_git/r").is_none());
        assert!(for_key("https://dev.azure.com", "dev.azure.com", "org/../_git/r").is_none());
        assert!(for_key("http://dev.azure.com", "dev.azure.com", "org/p/_git/r").is_none());
        let credential = admitted_from(&json!({"credential":{"provider":"azure-devops","origin":"https://dev.azure.com","account":"a","value":"bad token"}})).unwrap();
        assert!(matches!(
            admitted(
                &json!({"host":"dev.azure.com","repository":"org/p/_git/r"}),
                &credential
            ),
            Err(ForgeError::Unavailable)
        ));
    }
}

/// Compare the web page in the provider response to the admitted repository and PR.
#[allow(dead_code)]
pub(super) fn check_link(repo: &RepoRef, link: &str, number: i64) -> bool {
    fn canonical(value: &str) -> Option<String> {
        let url = Url::parse(value).ok()?;
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let host = match url.port() {
            Some(port) => format!("{}:{port}", url.host_str()?),
            None => url.host_str()?.to_owned(),
        }
        .to_ascii_lowercase();
        let mut parts: Vec<String> = url
            .path()
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| decode_segment(s).to_lowercase())
            .collect();
        if url.scheme() == "https" && host.ends_with(".visualstudio.com") {
            if parts.first().is_some_and(|s| s == "defaultcollection") {
                parts.remove(0);
            }
            parts.insert(0, host.trim_end_matches(".visualstudio.com").to_owned());
            parts.insert(0, "dev.azure.com".to_owned());
        } else {
            parts.insert(0, host);
        }
        Some(parts.join("/"))
    }
    canonical(&format!("{}/pullrequest/{number}", repo.web_base_url))
        .zip(canonical(link.trim_end_matches('/')))
        .is_some_and(|(a, b)| a == b)
}

#[cfg(test)]
mod link_tests {
    use super::*;
    #[test]
    fn cloud_aliases_match_only_the_same_pull_request() {
        let repo = for_key(
            "https://dev.azure.com",
            "dev.azure.com",
            "acme/project/_git/repo",
        )
        .unwrap();
        assert!(check_link(
            &repo,
            "https://acme.visualstudio.com/DefaultCollection/PROJECT/_git/repo/pullrequest/42",
            42
        ));
        assert!(!check_link(
            &repo,
            "https://acme.visualstudio.com/DefaultCollection/project/_git/repo/pullrequest/43",
            42
        ));
        assert!(!check_link(
            &repo,
            "https://evil.example/acme/project/_git/repo/pullrequest/42",
            42
        ));
    }
}
