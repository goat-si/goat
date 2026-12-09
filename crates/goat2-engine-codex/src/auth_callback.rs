//! Finishing Codex's ChatGPT browser sign-in with a pasted address (v1 `provider.auth.complete`,
//! `CodexChatGptAuth.ts` `codexCallbackUrl` at 916b5ccc1b). Codex's login server waits on this machine's
//! loopback for the browser to come back to the sign-in's `redirect_uri`. A browser that cannot reach it
//! (another device, a blocked port) shows an address that failed to load; the person pastes it and GOAT
//! sends it, once, to that login server on 127.0.0.1, as the browser would have.
//!
//! Only an address that belongs to the running sign-in is sent: http on a loopback host, the
//! `redirect_uri`'s port and path, exactly one `state` that is the sign-in's (ChatGPT may append a
//! suffix to it, which Codex's login server strips and checks itself: `codex-rs/login/src/server.rs`),
//! exactly one non-empty `code`, and no `error`. The request goes to 127.0.0.1 and that port whatever host the address names,
//! so a pasted address never makes this machine contact anything else. It carries the sign-in code:
//! never logged or kept.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long the login server has to answer each request.
const DELIVER_DEADLINE: Duration = Duration::from_secs(15);
/// The most of an answer read (status line and headers).
const ANSWER_LIMIT: usize = 16 * 1024;

/// Where Codex's login server waits and the `state` it expects, from the sign-in URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoopbackCallback {
    port: u16,
    path: String,
    state: String,
}

fn loopback_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// The one value of query key `key`, or None when it is missing or repeated.
fn single(url: &url::Url, key: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(k, _)| k == key).map(|(_, v)| v);
    let first = values.next()?.into_owned();
    values.next().is_none().then_some(first)
}

/// The loopback callback a Codex sign-in URL names (its `redirect_uri` and `state`), when it names one.
pub(crate) fn loopback_callback(auth_url: &str) -> Option<LoopbackCallback> {
    let auth = url::Url::parse(auth_url).ok()?;
    let state = single(&auth, "state").filter(|s| !s.is_empty())?;
    let redirect = url::Url::parse(&single(&auth, "redirect_uri")?).ok()?;
    (redirect.scheme() == "http" && loopback_host(&redirect)).then(|| LoopbackCallback {
        port: redirect.port_or_known_default().unwrap_or(80),
        path: redirect.path().to_owned(),
        state,
    })
}

/// The request target (path and query) for a pasted address that belongs to `callback`.
pub(crate) fn checked_target(pasted: &str, callback: &LoopbackCallback) -> Option<String> {
    let url = url::Url::parse(pasted.trim()).ok()?;
    let belongs = url.scheme() == "http"
        && loopback_host(&url)
        && url.port_or_known_default() == Some(callback.port)
        && url.path() == callback.path
        && url.username().is_empty()
        && url.password().is_none()
        && single(&url, "state").is_some_and(|s| s.starts_with(callback.state.as_str()))
        && single(&url, "code").is_some_and(|c| !c.is_empty())
        && !url.query_pairs().any(|(k, _)| k == "error");
    belongs.then(|| format!("{}?{}", url.path(), url.query().unwrap_or_default()))
}

/// One GET to the login server: its status and `Location`.
async fn get(port: u16, target: &str) -> Result<(u16, Option<String>), ()> {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .map_err(|_| ())?;
    let request =
        format!("GET {target} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.map_err(|_| ())?;
    let mut answer = Vec::new();
    let mut chunk = [0u8; 2048];
    while !answer.windows(4).any(|w| w == b"\r\n\r\n") && answer.len() < ANSWER_LIMIT {
        let n = stream.read(&mut chunk).await.map_err(|_| ())?;
        if n == 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&answer);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(())?;
    let location = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("location"))
        .map(|(_, v)| v.trim().to_owned());
    Ok((status, location))
}

/// Send the checked `target` to the login server on `callback`'s port. Codex answers a good callback
/// with a redirect to its own success page, which ends its login: that one redirect is followed when it
/// stays on the same login server.
pub(crate) async fn deliver(callback: &LoopbackCallback, target: &str) -> Result<(), ()> {
    let once = |target: String| async move {
        tokio::time::timeout(DELIVER_DEADLINE, get(callback.port, &target))
            .await
            .map_err(|_| ())?
    };
    match once(target.to_owned()).await? {
        (200..=299, _) => Ok(()),
        (300..=399, Some(location)) => {
            let base =
                url::Url::parse(&format!("http://localhost:{}/", callback.port)).map_err(|_| ())?;
            let next = base.join(&location).map_err(|_| ())?;
            if next.scheme() != "http"
                || !loopback_host(&next)
                || next.port_or_known_default() != Some(callback.port)
            {
                return Ok(());
            }
            let path = match next.query() {
                Some(q) => format!("{}?{q}", next.path()),
                None => next.path().to_owned(),
            };
            match once(path).await? {
                (200..=399, _) => Ok(()),
                _ => Err(()),
            }
        }
        _ => Err(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AUTH: &str = "https://auth.openai.com/oauth/authorize?client_id=app&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&state=s1";

    #[test]
    fn the_sign_in_url_names_the_loopback_callback() {
        let cb = loopback_callback(AUTH).unwrap();
        assert_eq!(
            (cb.port, cb.path.as_str(), cb.state.as_str()),
            (1455, "/auth/callback", "s1")
        );
        // No redirect, a remote redirect, https, no state or two states: nothing to paste.
        for url in [
            "https://auth.openai.com/oauth/authorize?state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Fexample.org%2Fcb&state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=https%3A%2F%2Flocalhost%3A1455%2Fcb&state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb&state=a&state=b",
        ] {
            assert_eq!(loopback_callback(url), None, "{url}");
        }
    }

    #[test]
    fn only_an_address_of_the_running_sign_in_is_sent() {
        let cb = loopback_callback(AUTH).unwrap();
        let good = "http://localhost:1455/auth/callback?code=c1&state=s1";
        assert_eq!(
            checked_target(good, &cb).as_deref(),
            Some("/auth/callback?code=c1&state=s1")
        );
        assert!(
            checked_target(
                " http://127.0.0.1:1455/auth/callback?state=s1&code=c1\n",
                &cb
            )
            .is_some()
        );
        // ChatGPT's onboarding suffix on the state: Codex checks the rest.
        assert!(
            checked_target(
                "http://localhost:1455/auth/callback?code=c1&state=s1_ls",
                &cb
            )
            .is_some()
        );
        for bad in [
            "http://localhost:1455/auth/callback?code=c1&state=other",
            "http://localhost:1455/auth/callback?code=c1",
            "http://localhost:1455/auth/callback?code=c1&state=s1&state=s1",
            "http://localhost:1455/auth/callback?code=&state=s1",
            "http://localhost:1455/auth/callback?code=a&code=b&state=s1",
            "http://localhost:1455/auth/callback?code=c1&state=s1&error=access_denied",
            "http://localhost:1456/auth/callback?code=c1&state=s1",
            "http://localhost:1455/other?code=c1&state=s1",
            "http://attacker.example:1455/auth/callback?code=c1&state=s1",
            "https://localhost:1455/auth/callback?code=c1&state=s1",
            "http://user@localhost:1455/auth/callback?code=c1&state=s1",
            "not a url",
        ] {
            assert_eq!(checked_target(bad, &cb), None, "{bad}");
        }
    }
}
