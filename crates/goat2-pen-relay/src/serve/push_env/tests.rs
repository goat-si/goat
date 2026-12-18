use std::collections::HashMap;
use std::sync::Mutex;

use super::*;
use crate::extensions::push::jwt::test_keys::RSA_2048_PKCS8;

fn env(pairs: &[(&str, String)]) -> Getenv {
    let m: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), v.clone()))
        .collect();
    Arc::new(move |k: &str| m.get(k).cloned().unwrap_or_default())
}

/// An APNs .p8 (PKCS#8 P-256) and an FCM service account file, generated for the test.
fn keys(dir: &std::path::Path) -> (String, String) {
    let ec = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let p8 = dir.join("AuthKey.p8");
    std::fs::write(&p8, ec.serialize_pem()).unwrap();
    let sa = serde_json::json!({
        "type": "service_account",
        "project_id": "goat-test",
        "private_key_id": "kid1",
        "private_key": RSA_2048_PKCS8,
        "client_email": "relay@goat-test.iam.gserviceaccount.com",
        "token_uri": "https://oauth2.googleapis.com/token",
    });
    let fcm = dir.join("sa.json");
    std::fs::write(&fcm, sa.to_string()).unwrap();
    (
        p8.to_str().unwrap().to_owned(),
        fcm.to_str().unwrap().to_owned(),
    )
}

fn logs() -> (LogSink, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    (
        Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_owned())),
        lines,
    )
}

/// A refused environment: its name, the variables and the start of the error.
type Case<'a> = (&'a str, Vec<(&'a str, String)>, &'a str);

/// relaypush_test.go TestPushFromEnv.
#[tokio::test]
async fn p3d_push_from_env_as_go() {
    let dir = tempfile::tempdir().unwrap();
    let (p8, fcm) = keys(dir.path());
    assert!(
        push_from_env(&env(&[]), None).unwrap().is_none(),
        "unset: push is off"
    );
    let apns_all = |path: String| {
        vec![
            (ENV_APNS_KEY_PATH, path),
            (ENV_APNS_KEY_ID, "ABC123DEFG".to_owned()),
            (ENV_APNS_TEAM_ID, "TEAM123456".to_owned()),
            (ENV_APNS_TOPIC, "si.goat.goat2.mobile".to_owned()),
        ]
    };
    let nope = dir.path().join("nope.p8").to_str().unwrap().to_owned();
    let cases: Vec<Case<'_>> = vec![
        (
            "partial apns",
            vec![
                (ENV_APNS_KEY_PATH, p8.clone()),
                (ENV_APNS_KEY_ID, "ABC123DEFG".into()),
            ],
            "APNs push needs PEN_APNS_KEY_PATH, PEN_APNS_KEY_ID, PEN_APNS_TEAM_ID, PEN_APNS_TOPIC (missing PEN_APNS_TEAM_ID, PEN_APNS_TOPIC)",
        ),
        (
            "missing p8",
            apns_all(nope.clone()),
            "PEN_APNS_KEY_PATH: open ",
        ),
        ("p8 not a key", apns_all(fcm.clone()), "APNs push: "),
        (
            "project no creds",
            vec![(ENV_FCM_PROJECT_ID, "goat-test".into())],
            "FCM push: PEN_FCM_PROJECT_ID needs PEN_FCM_CREDENTIALS_PATH",
        ),
        (
            "bad creds",
            vec![(ENV_FCM_CREDENTIALS_PATH, p8.clone())],
            "FCM push: ",
        ),
        (
            "no store",
            vec![(ENV_FCM_CREDENTIALS_PATH, fcm.clone())],
            "push delivery needs PEN_PUSH_STORE_PATH (device ownership and replay state must survive a restart)",
        ),
    ];
    for (name, vars, want) in cases {
        let e = match push_from_env(&env(&vars), None) {
            Ok(Some(p)) => {
                p.close().await.unwrap();
                panic!("{name}: accepted");
            }
            Ok(None) => panic!("{name}: push off"),
            Err(e) => e.to_string(),
        };
        assert!(e.starts_with(want), "{name}: {e}");
        assert!(
            !e.contains("BEGIN") && !e.contains("TEAM123456"),
            "{name}: error echoes a value: {e}"
        );
    }

    let (log, lines) = logs();
    let mut full = apns_all(p8.clone());
    full.push((ENV_FCM_CREDENTIALS_PATH, fcm.clone()));
    full.push((
        ENV_PUSH_STORE_PATH,
        dir.path().join("p.json").to_str().unwrap().to_owned(),
    ));
    let ps = push_from_env(&env(&full), Some(&log))
        .unwrap()
        .expect("full config");
    assert!(ps.enabled(PUSH_PLATFORM_IOS) && ps.enabled(PUSH_PLATFORM_ANDROID));
    ps.close().await.unwrap();
    let shown = lines.lock().unwrap().join("\n");
    assert!(
        shown.contains("goat2-pen relay: push on (apns=true fcm=true persistent=true)"),
        "{shown}"
    );
    assert!(
        !shown.contains("TEAM123456") && !shown.contains("BEGIN"),
        "{shown}"
    );

    // Store only: registrations persist, delivery off.
    let store = dir.path().join("push.json");
    let ps = push_from_env(
        &env(&[(ENV_PUSH_STORE_PATH, store.to_str().unwrap().to_owned())]),
        None,
    )
    .unwrap()
    .expect("store only");
    assert!(!ps.enabled(PUSH_PLATFORM_IOS));
    ps.close().await.unwrap();
    assert!(store.exists(), "store not written");
}
