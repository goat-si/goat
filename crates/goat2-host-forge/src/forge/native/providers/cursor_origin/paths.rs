//! Cursor Origin REST paths.

/// `OriginCli.ts:82`: encode a JavaScript `encodeURIComponent` segment.
pub(super) fn encode(value: &str) -> String {
    let mut output = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            output.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(output, "%{byte:02X}");
        }
    }
    output
}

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
