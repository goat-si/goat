//! HTTPS Pen links with a custom port are refused, as `goat2_client_core::links` refuses them.

use super::{link_codes, parse_pairing_link_json};
use goat2_client_core::links::parse_deep_link;
use serde_json::Value;

const PEN: &str = "pen=dev_token_1";

fn code(url: &str) -> String {
    parse_pairing_link_json(url.into(), None)
        .expect_err(url)
        .code()
        .to_owned()
}

#[test]
fn https_pen_links_with_a_custom_port_are_refused_like_the_core_link_parser() {
    for origin in [
        "https://goat.si:8443/pair",
        "https://GOAT.si:8443/pair/",
        "https://pair.goat.si:444/",
        "https://goat2.app:47021/mobile/pair",
    ] {
        let url = format!("{origin}?{PEN}");
        assert_eq!(code(&url), link_codes::UNTRUSTED_HOST, "{url}");
        assert!(parse_deep_link(&url).is_err(), "core accepts {url}");
    }

    // The same link inside an app-scheme redirect.
    let nested = "goat2://pair?url=https%3A%2F%2Fgoat.si%3A8443%2Fpair%3Fpen%3Ddev_token_1";
    assert_eq!(code(nested), link_codes::UNTRUSTED_HOST);
}

#[test]
fn the_default_port_written_out_reaches_the_pen_payload_check() {
    let url = format!("https://goat.si:443/pair?{PEN}");
    assert_eq!(code(&url), link_codes::QR_INVALID);
    assert!(parse_deep_link(&url).is_ok());
}

#[test]
fn direct_host_urls_keep_their_port() {
    let json = parse_pairing_link_json("https://studio.ts.net:8443/pair#token=t1".into(), None)
        .expect("a direct host may listen on any port");
    let parsed: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["kind"], "direct_host_url");
    assert_eq!(parsed["hostOrigin"], "https://studio.ts.net:8443");
}
