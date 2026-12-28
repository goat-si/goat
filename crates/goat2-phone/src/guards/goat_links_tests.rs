//! GOAT's own app links in phone.openUrl (#7409): which links pass, and which never do.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::*;
use crate::guards::{UrlOpenPolicy, validate_open_url};

fn code(url: &str) -> Result<String, &'static str> {
    validate_open_url(url, &UrlOpenPolicy::default())
        .map(|valid| valid.normalized)
        .map_err(|err| err.code())
}

#[test]
fn goat_app_links_of_every_build_are_allowed() {
    for link in [
        "goat2://pair?pen=AbC_-123",
        "goat2-dev://pair?pen=AbC_-123",
        "goat2-native://threads/env/thread",
        "goat2-native-dev://settings/connections",
        "goat2-preview://pair?code=a%20b",
    ] {
        assert_eq!(code(link).as_deref(), Ok(link));
    }
    assert_eq!(
        code("GOAT2://pair?pen=AbC").as_deref(),
        Ok("goat2://pair?pen=AbC"),
        "only the scheme is lowered, never the invite"
    );
    let invite = format!("goat2-dev://pair?pen={}", "Ab1_".repeat(54));
    assert_eq!(invite.len(), 237);
    assert_eq!(code(&invite).as_deref(), Ok(invite.as_str()));
}

#[test]
fn every_other_scheme_stays_blocked() {
    for link in [
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "tel:+15551234",
        "sms:+15551234",
        "mailto:a@example.com",
        "itms-services://?action=download-manifest",
        "intent://pair#Intent;scheme=goat2;end",
        "evilapp://pair?pen=x",
        // Not registered by any GOAT app in this repository, or only close to one that is.
        "goat://pair?pen=x",
        "goat-dev://pair?pen=x",
        "goat3://pair?pen=x",
        "goat2x://pair?pen=x",
        "goat2-://pair?pen=x",
        "goat2-evil://pair?pen=x",
        "goat2.dev://pair?pen=x",
        "xgoat2://pair?pen=x",
        "t3code://pair?pen=x",
        "si.goat.goat2.mobile://pair?pen=x",
    ] {
        assert_eq!(code(link), Err("blocked_url_scheme"), "{link}");
    }
}

#[test]
fn a_goat_link_is_held_to_a_plain_shape() {
    for link in [
        "goat2:",
        "goat2:pair?pen=x",
        "goat2:/pair?pen=x",
        "goat2://",
        "goat2:///pair",
        "goat2://?pen=x",
        "goat2://user@pair?pen=x",
        "goat2://pair:80?pen=x",
        "goat2://pair\\x",
        "goat2://pair?pen=a b",
        "goat2://pair?pen=x\n",
        "goat2://pair?pen=\u{202E}x",
        "goat2://pair?pen=é",
        "goat2://pair?pen=\"x\"",
        "goat2://pair?pen=<x>",
        "goat2://pair?pen=${x}",
        "goat2://pair?pen=`x`",
        "goat2://pair?pen=%",
        "goat2://pair?pen=%4",
        "goat2://pair?pen=%zz",
    ] {
        assert_eq!(code(link), Err("invalid_url"), "{link:?}");
    }
}

/// The allowed links are exactly the ones the apps in this repository register.
#[test]
fn the_list_matches_what_the_ios_and_android_apps_register() {
    let apps = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut registered: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    let mut configs = 0;
    for entry in std::fs::read_dir(apps.join("mobile-ios/Configs")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let setting = |key: &str| {
            text.lines()
                .filter_map(|line| line.split_once('='))
                .find(|(name, _)| name.trim() == key)
                .map(|(_, value)| value.trim().to_owned())
        };
        let Some(bundle) = setting("PRODUCT_BUNDLE_IDENTIFIER") else {
            continue;
        };
        configs += 1;
        // Without a pairing scheme of its own a build registers its bundle ID there, which no link uses.
        for scheme in [setting("GOAT_URL_SCHEME"), setting("GOAT_PAIR_LINK_SCHEME")]
            .into_iter()
            .flatten()
        {
            registered.entry(scheme).or_default().insert(bundle.clone());
        }
    }
    assert_eq!(configs, 4);

    let gradle = std::fs::read_to_string(apps.join("mobile-android/app/build.gradle.kts")).unwrap();
    let mut package = String::new();
    let mut flavors = 0;
    for line in gradle.lines().map(str::trim) {
        let quoted = |start: &str| {
            line.strip_prefix(start)
                .and_then(|rest| rest.trim().strip_prefix('"')?.strip_suffix('"'))
        };
        if let Some(id) = quoted("applicationId =") {
            package = id.to_owned();
        }
        for key in ["appScheme", "rnAppScheme"] {
            if let Some(scheme) = quoted(&format!("manifestPlaceholders[\"{key}\"] =")) {
                flavors += 1;
                registered
                    .entry(scheme.to_owned())
                    .or_default()
                    .insert(package.clone());
            }
        }
    }
    assert_eq!(flavors, 8, "four flavors with two schemes each");

    let listed: BTreeMap<String, BTreeSet<String>> = GOAT_APP_LINKS
        .iter()
        .map(|(scheme, apps)| {
            let apps = apps.iter().map(|app| (*app).to_owned()).collect();
            ((*scheme).to_owned(), apps)
        })
        .collect();
    assert_eq!(listed, registered);
}
