//! The live backend's version feeds (#4769): which npm registry this machine's npm config names,
//! one shared HTTP client, and forgetting failed feed reads when a person checks again.

use std::sync::LazyLock;

use super::*;

/// One client for every feed read (connection reuse); each request sets its own timeout.
static FEED_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(crate::update::release_source::redirect_policy())
        .user_agent("goat2-host-fleet-updater")
        .build()
        .map_err(|e| e.to_string())
});

/// Why a feed read gave no body (logged with the feed's host only, never its URL).
#[derive(Debug)]
pub(super) enum FeedError {
    Client(String),
    Request(String),
    TooLarge,
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Client(e) => write!(f, "no HTTP client: {e}"),
            Self::Request(e) => write!(f, "{e}"),
            Self::TooLarge => write!(
                f,
                "the answer is larger than {MAX_VERSION_RESPONSE_BYTES} bytes"
            ),
        }
    }
}

/// GETs `url` (http or https) within `timeout`: its status and body, at most
/// [MAX_VERSION_RESPONSE_BYTES].
pub(super) async fn fetch_feed(
    url: &url::Url,
    timeout: Duration,
) -> Result<(u16, Vec<u8>), FeedError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(FeedError::Request(format!("{} is not http", url.scheme())));
    }
    let client = FEED_CLIENT
        .as_ref()
        .map_err(|e| FeedError::Client(e.clone()))?;
    let request = |e: reqwest::Error| {
        FeedError::Request(if e.is_timeout() {
            format!("no answer within {}s", timeout.as_secs())
        } else {
            // Without the URL: a mirror's URL can hold credentials.
            e.without_url().to_string()
        })
    };
    let mut resp = client
        .get(url.clone())
        .timeout(timeout)
        .send()
        .await
        .map_err(request)?;
    let status = resp.status().as_u16();
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_VERSION_RESPONSE_BYTES as u64)
    {
        return Err(FeedError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(request)? {
        if body.len().saturating_add(chunk.len()) > MAX_VERSION_RESPONSE_BYTES {
            return Err(FeedError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok((status, body))
}

/// The registry npm on this machine uses for `package`: its scope's `@scope:registry` from the
/// user npmrc, else `NPM_CONFIG_REGISTRY` (`npm_config_registry`), else the npmrc's `registry`.
/// Lines with `${...}` (npm expands them from the environment), and values that are not http(s)
/// URLs, are skipped. None: npm's default.
pub(super) fn npm_registry(
    package: &str,
    env: impl Fn(&str) -> Option<String>,
    npmrc: Option<&str>,
) -> Option<String> {
    let valid = |value: &str| {
        let value = value.trim().trim_matches(['"', '\'']).trim();
        (!value.contains("${")
            && url::Url::parse(value).is_ok_and(|u| matches!(u.scheme(), "http" | "https")))
        .then(|| value.trim_end_matches('/').to_owned())
    };
    let from_rc = |key: &str| {
        npmrc?.lines().rev().find_map(|line| {
            let line = line.trim();
            if line.starts_with(['#', ';']) {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            (k.trim() == key).then(|| valid(v)).flatten()
        })
    };
    let scope = package
        .starts_with('@')
        .then(|| package.split_once('/').map(|(scope, _)| scope))
        .flatten();
    scope
        .and_then(|scope| from_rc(&format!("{scope}:registry")))
        .or_else(|| {
            ["NPM_CONFIG_REGISTRY", "npm_config_registry"]
                .into_iter()
                .find_map(|key| env(key).as_deref().and_then(valid))
        })
        .or_else(|| from_rc("registry"))
}

impl LiveFleetBackend {
    /// The npm registry base for `package`: an explicitly configured one, else what this
    /// machine's npm config names, else npm's default.
    pub(super) fn npm_registry_base(&self, package: &str) -> String {
        if self.npm_registry_base_url != DEFAULT_NPM_REGISTRY_BASE_URL {
            return self.npm_registry_base_url.trim_end_matches('/').to_owned();
        }
        let env = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        let home = self
            .runtime_home
            .clone()
            .or_else(goat2_engine_api::install_lock::user_home);
        let rc_path = ["NPM_CONFIG_USERCONFIG", "npm_config_userconfig"]
            .into_iter()
            .find_map(&env)
            .map(PathBuf::from)
            .or_else(|| home.map(|h| h.join(".npmrc")));
        let npmrc = rc_path.and_then(|path| {
            std::fs::metadata(&path)
                .is_ok_and(|m| m.len() <= 256 * 1024)
                .then(|| std::fs::read_to_string(&path).ok())
                .flatten()
        });
        npm_registry(package, env, npmrc.as_deref())
            .unwrap_or_else(|| DEFAULT_NPM_REGISTRY_BASE_URL.to_owned())
    }

    /// Forgets feeds that could not be read, so a person's "Check again" reads them anew.
    pub(super) fn forget_failed_feeds(&self) {
        self.version_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, (_, value)| value.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npm_registry_follows_npms_config() {
        let none = |_: &str| None;
        assert_eq!(npm_registry("@openai/codex", none, None), None);
        let rc = "; comment\n# comment\nregistry = \"https://mirror.example/npm/\"\n\
                  @openai:registry=https://scoped.example\n\
                  //mirror.example/npm/:_authToken=${NPM_TOKEN}\n\
                  @bad:registry=${MIRROR}\n";
        assert_eq!(
            npm_registry("@openai/codex", none, Some(rc)).as_deref(),
            Some("https://scoped.example")
        );
        assert_eq!(
            npm_registry("opencode-ai", none, Some(rc)).as_deref(),
            Some("https://mirror.example/npm")
        );
        assert_eq!(
            npm_registry("@bad/pkg", none, Some(rc)).as_deref(),
            Some("https://mirror.example/npm")
        );
        let env =
            |key: &str| (key == "npm_config_registry").then(|| "http://env.example".to_owned());
        assert_eq!(
            npm_registry("opencode-ai", env, Some(rc)).as_deref(),
            Some("http://env.example")
        );
        assert_eq!(
            npm_registry("@openai/codex", env, Some(rc)).as_deref(),
            Some("https://scoped.example")
        );
        assert_eq!(npm_registry("x", none, Some("registry=file:///tmp")), None);
    }

    /// A feed that failed is cached briefly; a forced check forgets it and reads the feed again.
    #[tokio::test]
    async fn a_forced_check_reads_a_failed_feed_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let served = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let n = served.fetch_add(1, Ordering::SeqCst);
                let mut buf = vec![0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let (status, body) = if n == 0 {
                    ("429 Too Many Requests", "")
                } else {
                    ("200 OK", r#"{"version":"0.174.0"}"#)
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let live = LiveFleetBackend::new("m", "0.0.0", None, Arc::new(Vec::new))
            .with_npm_registry_base_url(format!("http://{addr}"));
        assert!(
            live.fetch_latest_runtime_version("codex", None)
                .await
                .is_err()
        );
        assert!(
            live.fetch_latest_runtime_version("codex", None)
                .await
                .is_err()
        );
        assert_eq!(hits.load(Ordering::SeqCst), 1, "the miss is cached");
        live.forget_failed_feeds();
        assert_eq!(
            live.fetch_latest_runtime_version("codex", None)
                .await
                .as_deref(),
            Ok("0.174.0")
        );
    }
}
