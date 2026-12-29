//! Cursor Origin REST paths.

pub(super) use super::super::shared::uri::encode_component as encode;

/// `OriginCli.ts:82`: repository REST path.
pub(super) fn repository(repository: &str) -> String {
    format!(
        "/v1/origin/repos/{}",
        repository
            .split('/')
            .map(encode)
            .collect::<Vec<_>>()
            .join("/")
    )
}

/// `OriginPullRequestProvider.ts:121`: pull request REST path.
pub(super) fn pull(repository: &str, number: u32, suffix: &str) -> String {
    format!("{}/pulls/{number}{suffix}", self::repository(repository))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encodes_each_segment() {
        assert_eq!(repository("hello/a b"), "/v1/origin/repos/hello/a%20b");
        assert_eq!(encode("heads/a!~한"), "heads%2Fa!~%ED%95%9C");
    }
}
