//! Ports the configuration cases of `push_fcm_test.go`: `NewFCMProvider` validation with Go's texts, the key id
//! rule, the bounded credentials file, and a `Debug` that never shows the credentials.

use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair};
use serde_json::json;
use zeroize::Zeroizing;

use super::*;

fn new_err(c: FcmConfig) -> String {
    match FcmProvider::new(c) {
        Ok(_) => "accepted".into(),
        Err(e) => e.to_string(),
    }
}

#[test]
fn p3d_new_fcm_provider_validation() {
    let good = good_credentials();
    let override_ = FcmProvider::new(FcmConfig {
        credentials_json: good.clone(),
        project_id: "other-proj".into(),
        ..FcmConfig::default()
    })
    .unwrap();
    assert!(
        override_
            .send_url()
            .ends_with("/v1/projects/other-proj/messages:send")
    );
    let pkcs1 = credentials(RSA_2048_PKCS1, "", |_| {});
    assert!(
        FcmProvider::new(FcmConfig {
            credentials_json: pkcs1,
            ..FcmConfig::default()
        })
        .is_ok()
    );
    let bad_project = credentials(RSA_2048_PKCS8, "", |m| {
        m.insert("project_id".into(), json!("Bad_Project"));
    });
    assert!(
        FcmProvider::new(FcmConfig {
            credentials_json: bad_project.clone(),
            project_id: "fixed-proj".into(),
            ..FcmConfig::default()
        })
        .is_ok(),
        "the override replaces an invalid project_id"
    );

    let rng = SystemRandom::new();
    let ec =
        EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let ec_pem = String::from_utf8(pem("PRIVATE KEY", ec.as_ref())).unwrap();
    let with = |f: CredsEdit| FcmConfig {
        credentials_json: credentials(RSA_2048_PKCS8, "", f),
        ..FcmConfig::default()
    };
    let only = |json: &[u8]| FcmConfig {
        credentials_json: Zeroizing::new(json.to_vec()),
        ..FcmConfig::default()
    };
    let cases: Vec<(&str, FcmConfig, &str)> = vec![
        (
            "not json",
            only(b"{not json"),
            "fcm: credentials are not a valid service account JSON object",
        ),
        (
            "array",
            only(b"[]"),
            "fcm: credentials are not a valid service account JSON object",
        ),
        (
            "mistyped field",
            with(Box::new(|m| {
                m.insert("client_email".into(), json!(7));
            })),
            "fcm: credentials are not a valid service account JSON object",
        ),
        (
            "empty",
            FcmConfig::default(),
            "fcm: credentials JSON is empty or larger than 64 KiB",
        ),
        (
            "oversize content",
            only(&vec![b' '; FCM_MAX_CREDENTIALS_FILE + 1]),
            "fcm: credentials JSON is empty or larger than 64 KiB",
        ),
        (
            "null",
            only(b"null"),
            "fcm: credentials type must be service_account",
        ),
        (
            "wrong type",
            with(Box::new(|m| {
                m.insert("type".into(), json!("authorized_user"));
            })),
            "fcm: credentials type must be service_account",
        ),
        (
            "no email",
            with(Box::new(|m| {
                m.remove("client_email");
            })),
            "fcm: credentials client_email is missing or invalid",
        ),
        (
            "bad email",
            with(Box::new(|m| {
                m.insert("client_email".into(), json!("a b@c"));
            })),
            "fcm: credentials client_email is missing or invalid",
        ),
        (
            "two at signs",
            with(Box::new(|m| {
                m.insert("client_email".into(), json!("a@b@c"));
            })),
            "fcm: credentials client_email is missing or invalid",
        ),
        (
            "no key",
            with(Box::new(|m| {
                m.insert("private_key".into(), json!(""));
            })),
            "fcm: credentials private_key is not PEM",
        ),
        (
            "ec key",
            with(Box::new(move |m| {
                m.insert("private_key".into(), json!(ec_pem));
            })),
            "fcm: credentials private_key must be an RSA key",
        ),
        (
            "1024-bit key",
            with(Box::new(|m| {
                m.insert("private_key".into(), json!(RSA_1024_PKCS8));
            })),
            "fcm: credentials private_key must be at least 2048 bits",
        ),
        (
            "corrupt pkcs8",
            with(Box::new(|m| {
                m.insert(
                    "private_key".into(),
                    json!(String::from_utf8(pem("PRIVATE KEY", &[1, 2, 3])).unwrap()),
                );
            })),
            "fcm: credentials private_key is not valid PKCS#8",
        ),
        (
            "corrupt pkcs1",
            with(Box::new(|m| {
                m.insert(
                    "private_key".into(),
                    json!(String::from_utf8(pem("RSA PRIVATE KEY", &[1, 2, 3])).unwrap()),
                );
            })),
            "fcm: credentials private_key is not valid PKCS#1",
        ),
        (
            "certificate pem",
            with(Box::new(|m| {
                m.insert(
                    "private_key".into(),
                    json!(String::from_utf8(pem("CERTIFICATE", &[1, 2, 3])).unwrap()),
                );
            })),
            "fcm: credentials private_key must be a PEM PRIVATE KEY",
        ),
        (
            "bad project",
            FcmConfig {
                credentials_json: bad_project,
                ..FcmConfig::default()
            },
            "fcm: project id must be 1-63 characters of a-z, 0-9 and '-'",
        ),
        (
            "bad override",
            FcmConfig {
                credentials_json: good.clone(),
                project_id: "../other".into(),
                ..FcmConfig::default()
            },
            "fcm: project id must be 1-63 characters of a-z, 0-9 and '-'",
        ),
        (
            "no project",
            with(Box::new(|m| {
                m.remove("project_id");
            })),
            "fcm: project id must be 1-63 characters of a-z, 0-9 and '-'",
        ),
        (
            "http token url",
            FcmConfig {
                credentials_json: good.clone(),
                token_url: "http://oauth2.googleapis.com/token".into(),
                ..FcmConfig::default()
            },
            "fcm: token URL must be an https URL without credentials, query or fragment",
        ),
        (
            "send url query",
            FcmConfig {
                credentials_json: good.clone(),
                send_url: "https://fcm.googleapis.com?x=1".into(),
                ..FcmConfig::default()
            },
            "fcm: send URL must be an https URL without credentials, query or fragment",
        ),
    ];
    let key_line = RSA_2048_PKCS8.lines().nth(1).unwrap();
    let pkcs1_line = RSA_2048_PKCS1.lines().nth(1).unwrap();
    for (name, c, want) in cases {
        let got = new_err(c);
        assert_eq!(got, want, "{name}");
        assert_no_secret(&got, &[key_line, pkcs1_line, "PRIVATE KEY-----"]);
    }
}

#[test]
fn p3d_fcm_key_id_is_used_only_when_it_looks_like_one() {
    for (id, want) in [
        (json!(KEY_ID), KEY_ID.to_string()),
        (json!("has-dash"), String::new()),
        (json!("a".repeat(129)), String::new()),
        (json!("a".repeat(128)), "a".repeat(128)),
        (serde_json::Value::Null, String::new()),
    ] {
        let p = FcmProvider::new(FcmConfig {
            credentials_json: credentials(RSA_2048_PKCS8, "", |m| {
                m.insert("private_key_id".into(), id.clone());
            }),
            ..FcmConfig::default()
        })
        .unwrap();
        assert_eq!(p.key_id, want);
    }
}

#[test]
fn p3d_load_fcm_credentials_file_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let creds = good_credentials();
    let good = dir.path().join("sa.json");
    std::fs::write(&good, &*creds).unwrap();
    assert_eq!(
        &**load_fcm_credentials_file(&good).unwrap(),
        creds.as_slice()
    );
    let big = dir.path().join("big.json");
    std::fs::write(&big, vec![b' '; FCM_MAX_CREDENTIALS_FILE + 1]).unwrap();
    assert_eq!(
        load_fcm_credentials_file(&big).err().unwrap().to_string(),
        format!("{} is larger than 65536 bytes", big.display())
    );
}

#[test]
fn p3d_fcm_config_debug_never_shows_the_credentials() {
    let shown = format!(
        "{:?}",
        FcmConfig {
            credentials_json: good_credentials(),
            ..FcmConfig::default()
        }
    );
    assert_no_secret(&shown, &[RSA_2048_PKCS8.lines().nth(1).unwrap(), EMAIL]);
}
