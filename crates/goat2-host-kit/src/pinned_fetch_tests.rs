use super::pinned_fetch::*;
use std::cell::Cell;
use std::net::IpAddr;

#[tokio::test]
async fn revalidates_rebound_host_after_relative_redirect() {
    let lookups = Cell::new(0);
    let requests = Cell::new(0);
    let result = follow(
        "https://example.org/file",
        &[],
        |_| Ok(()),
        |name| {
            assert_eq!(name, "example.org");
            let ip = if lookups.replace(lookups.get() + 1) == 0 {
                "8.8.8.8"
            } else {
                "127.0.0.1"
            };
            std::future::ready(Ok(vec![ip.parse::<IpAddr>().unwrap()]))
        },
        |url, addr| {
            assert_eq!(url.host_str(), Some("example.org"));
            assert_eq!(addr, ["8.8.8.8:443".parse().unwrap()]);
            requests.set(requests.get() + 1);
            std::future::ready(Ok(Hop::<()>::Redirect("/next".into())))
        },
    )
    .await;
    assert!(matches!(result, Err(FetchError::ForbiddenAddress)));
    assert_eq!((lookups.get(), requests.get()), (2, 1));
}

#[test]
fn validates_every_address_and_only_excepted_private_ips() {
    for ip in [
        "127.0.0.1",
        "169.254.1.1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "::1",
        "0.0.0.0",
    ] {
        let ip = ip.parse().unwrap();
        assert!(checked(vec!["8.8.8.8".parse().unwrap(), ip], 443, &[ip]).is_err());
    }
    for ip in ["10.1.1.1", "fc00::1", "192.168.1.3"] {
        let ip = ip.parse().unwrap();
        assert!(checked(vec![ip], 80, &[]).is_err());
        assert!(checked(vec![ip], 80, &[ip]).is_ok());
    }
    assert!(checked(vec![], 80, &[]).is_err());
}

#[tokio::test]
async fn literal_redirect_is_validated_without_a_dns_lookup() {
    let sent = Cell::new(0);
    let result = follow(
        "http://8.8.8.8/a",
        &[],
        |_| Ok(()),
        |_| std::future::ready(Err(FetchError::Resolution)),
        |_, _| {
            sent.set(sent.get() + 1);
            std::future::ready(Ok(Hop::<()>::Redirect("http://[fe80::1]/".into())))
        },
    )
    .await;
    assert!(matches!(result, Err(FetchError::ForbiddenAddress)));
    assert_eq!(sent.get(), 1);
}

/// A redirect is held to the same list as the first address, before anything is looked up for it.
#[tokio::test]
async fn every_hop_has_to_be_on_the_list() {
    const HOSTS: [&str; 2] = ["github.com", "release-assets.githubusercontent.com"];
    let hosts_asked = async |start: &str, location: &str| {
        let asked = std::cell::RefCell::new(Vec::new());
        let done = follow(
            start,
            &[],
            |url| https_allowed(url, &HOSTS),
            |name| {
                asked.borrow_mut().push(name);
                std::future::ready(Ok(vec!["8.8.8.8".parse::<IpAddr>().unwrap()]))
            },
            |url, _| {
                let first = url.host_str() == Some("github.com");
                let to = location.to_owned();
                std::future::ready(Ok(if first {
                    Hop::Redirect(to)
                } else {
                    Hop::Done(())
                }))
            },
        )
        .await;
        (done.is_ok(), asked.into_inner())
    };
    let start = "https://github.com/goat-si/app/releases/download/v1/app.zip";
    let (reached, asked) = hosts_asked(
        start,
        "https://release-assets.githubusercontent.com/1?sig=x",
    )
    .await;
    assert!(reached && asked == HOSTS);
    for elsewhere in [
        "http://release-assets.githubusercontent.com/1",
        "https://release-assets.githubusercontent.com:8443/1",
        "https://release-assets.githubusercontent.com.evil.example/1",
        "https://evil.release-assets.githubusercontent.com/1",
        "https://release-assets.githubusercontent.com./1",
        "https://user@release-assets.githubusercontent.com/1",
        "https://8.8.8.8/1",
        "https://[2001:4860:4860::8888]/1",
        "//raw.githubusercontent.com/1",
    ] {
        let (reached, asked) = hosts_asked(start, elsewhere).await;
        assert!(!reached && asked == ["github.com"], "{elsewhere}");
        let (reached, asked) = hosts_asked(elsewhere, "").await;
        assert!(!reached && asked.is_empty(), "{elsewhere}");
    }
}

#[test]
fn a_public_fetch_takes_no_credential() {
    for name in [
        "authorization",
        "Cookie",
        "proxy-authorization",
        "HOST",
        "user-agent",
        "a b",
    ] {
        let refused = public_headers(&[(name, "x")]);
        assert!(matches!(refused, Err(FetchError::InvalidHeader)), "{name}");
    }
}
