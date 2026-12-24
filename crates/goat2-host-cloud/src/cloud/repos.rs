//! The repository a person's folder belongs to, read from its remote. The remote's address can hold a credential, so only the
//! host, owner and name leave this module.

use goat2_contracts::CloudAgentRepoTarget;
use goat2_host_projects::repository_identity::repository_key_from_remote;

/// A GitHub repository, and the branch the work starts from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Repository {
    owner: String,
    name: String,
    pub branch: Option<String>,
}

impl Repository {
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    /// `github.com/owner/name`.
    pub fn key(&self) -> String {
        format!("github.com/{}/{}", self.owner, self.name)
    }
}

/// What a target turned out to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Github(Repository),
    /// It has a remote on another host.
    OtherRemote,
    /// It has no remote.
    NoRemote,
}

fn part(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len())
        && !text.chars().all(|c| c == '.')
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn read(target: &CloudAgentRepoTarget) -> Target {
    let Some(remote) = target.remote_url.as_deref() else {
        return Target::NoRemote;
    };
    let key = repository_key_from_remote(remote);
    let mut parts = key.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("github.com"), Some(owner), Some(name), None)
            if part(owner, 39) && part(name, 100) =>
        {
            Target::Github(Repository {
                owner: owner.to_owned(),
                name: name.to_owned(),
                branch: target.branch.clone(),
            })
        }
        _ => Target::OtherRemote,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_github_remote_is_read_without_its_credential() {
        let of = |remote: &str| {
            read(&CloudAgentRepoTarget {
                remote_url: Some(remote.to_owned()),
                branch: Some("main".into()),
            })
        };
        for remote in [
            "https://github.com/acme/app.git",
            "https://user:ghp_secret@github.com/acme/app",
            "git@github.com:acme/app.git",
            "ssh://git@github.com/acme/app.git",
        ] {
            let Target::Github(repo) = of(remote) else {
                panic!("not read: {remote}")
            };
            assert_eq!(repo.key(), "github.com/acme/app");
            assert_eq!(repo.branch.as_deref(), Some("main"));
        }
        for other in [
            "https://gitlab.com/acme/app",
            "https://github.com.evil.test/acme/app",
            "https://github.com/acme",
            "https://github.com/acme/app/tree/main",
            "/srv/git/app",
            "https://github.com/acme/..",
        ] {
            assert_eq!(of(other), Target::OtherRemote, "{other}");
        }
        let none = CloudAgentRepoTarget {
            remote_url: None,
            branch: None,
        };
        assert_eq!(read(&none), Target::NoRemote);
    }
}
