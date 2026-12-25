use std::sync::Mutex;

use goat2_pen_proto::identity::encode_b64url;

use super::*;

fn key(n: u8) -> [u8; 32] {
    [n; 32]
}

fn b64(k: [u8; 32]) -> String {
    encode_b64url(&k)
}

fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p
}

fn err_text(r: Result<EntitlementKeys, Error>) -> String {
    r.unwrap_err().to_string()
}

#[test]
fn p3d_key_file_forms_and_flags_parse_as_go() {
    let dir = tempfile::tempdir().unwrap();
    let lines = write(
        dir.path(),
        "lines",
        &format!(
            "# trusted keys\r\n\n  a = {}  \r\nb={}\n",
            b64(key(1)),
            b64(key(2))
        ),
    );
    let got = parse_entitlement_keys(&[format!("c={}", b64(key(3)))], Some(&lines)).unwrap();
    assert_eq!(
        got,
        EntitlementKeys::from([
            ("a".into(), key(1)),
            ("b".into(), key(2)),
            ("c".into(), key(3))
        ])
    );

    let list = write(
        dir.path(),
        "list.json",
        &format!(
            r#"  {{"keys":[{{"kid":"k1","pub":"{}"}},{{"KID":"k2","x":"{}","kty":"OKP"}}]}}"#,
            b64(key(4)),
            b64(key(5))
        ),
    );
    let got = parse_entitlement_keys(&[], Some(&list)).unwrap();
    assert_eq!(
        got,
        EntitlementKeys::from([("k1".into(), key(4)), ("k2".into(), key(5))])
    );

    let map = write(
        dir.path(),
        "map.json",
        &format!(r#"{{"m1":"{}","m2":"{}"}}"#, b64(key(6)), b64(key(7))),
    );
    let got = parse_entitlement_keys(&[], Some(&map)).unwrap();
    assert_eq!(
        got,
        EntitlementKeys::from([("m1".into(), key(6)), ("m2".into(), key(7))])
    );

    // An empty key list falls back to the map form, where "keys" is not a string: invalid JSON.
    let empty_list = write(dir.path(), "empty.json", r#"{"keys":[]}"#);
    assert!(
        err_text(parse_entitlement_keys(&[], Some(&empty_list)))
            .starts_with("--entitlement-keys-file: invalid JSON: ")
    );
    // Flags alone need no file.
    let got = parse_entitlement_keys(&[format!("f={}", b64(key(8)))], None).unwrap();
    assert_eq!(got, EntitlementKeys::from([("f".into(), key(8))]));
    assert!(parse_entitlement_keys(&[], None).unwrap().is_empty());
}

#[test]
fn p3d_bad_keys_are_refused_with_go_messages() {
    let dir = tempfile::tempdir().unwrap();
    let same = format!("k={}", b64(key(1)));
    assert!(parse_entitlement_keys(&[same.clone(), same.clone()], None).is_ok());
    assert_eq!(
        err_text(parse_entitlement_keys(
            &[same, format!("k={}", b64(key(2)))],
            None
        )),
        r#"--entitlement-key: duplicate kid "k" with conflicting key"#
    );
    assert_eq!(
        err_text(parse_entitlement_keys(&["nokey".into()], None)),
        r#"--entitlement-key: want kid=base64url, got "nokey""#
    );
    assert_eq!(
        err_text(parse_entitlement_keys(
            &[format!(" ={}", b64(key(1)))],
            None
        )),
        r#"--entitlement-key: invalid kid """#
    );
    let long = "k".repeat(129);
    assert_eq!(
        err_text(parse_entitlement_keys(&[format!("{long}=x")], None)),
        format!(r#"--entitlement-key: invalid kid "{long}""#)
    );
    assert_eq!(
        err_text(parse_entitlement_keys(&["k=AAAA".into()], None)),
        r#"--entitlement-key: kid "k": invalid Ed25519 public key"#
    );
    let comments = write(dir.path(), "c", "# nothing\n\n");
    assert_eq!(
        err_text(parse_entitlement_keys(&[], Some(&comments))),
        "--entitlement-keys-file contains no keys"
    );
    let missing = dir.path().join("missing");
    let shown = err_text(parse_entitlement_keys(&[], Some(&missing)));
    let want = format!("--entitlement-keys-file: open {}: ", missing.display());
    assert!(shown.starts_with(&want), "{shown}");
    #[cfg(unix)]
    assert!(shown.ends_with(": no such file or directory"), "{shown}");
    let bad_json = write(dir.path(), "bad.json", "{nope");
    assert!(
        err_text(parse_entitlement_keys(&[], Some(&bad_json)))
            .starts_with("--entitlement-keys-file: invalid JSON: ")
    );
    let bad_in_file = write(dir.path(), "bad", &format!("ok={}\nbroken\n", b64(key(1))));
    assert_eq!(
        err_text(parse_entitlement_keys(&[], Some(&bad_in_file))),
        r#"--entitlement-keys-file: want kid=base64url, got "broken""#
    );
    let long_line = write(dir.path(), "long", &"x".repeat(MAX_LINE + 1));
    assert_eq!(
        err_text(parse_entitlement_keys(&[], Some(&long_line))),
        "--entitlement-keys-file: bufio.Scanner: token too long"
    );
}

fn jwks(kid: &str, k: [u8; 32]) -> String {
    format!(r#"{{"keys":[{{"kid":"{kid}","x":"{}"}}]}}"#, b64(k))
}

/// relaycmd_security_test.go TestEntitlementKeyStoreRateLimitsUnknownKidAndDetectsSameSizeSameSecondRotation.
#[test]
fn p3d_unknown_kid_floods_are_rate_limited_and_same_size_rotations_are_seen() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "jwks.json", &jwks("k1", key(1)));
    let (initial, digest) = read_entitlement_keys(&[], Some(&path)).unwrap();
    let ks = EntitlementKeyStore::new(&[], Some(path.clone()), initial, digest, None);
    for _ in 0..500 {
        assert_eq!(ks.lookup("unknown-attacker-kid"), None);
    }
    assert!(
        ks.stat_calls() <= 1,
        "unknown-kid flood caused {} reload checks",
        ks.stat_calls()
    );
    // Same length, same second: only the digest tells them apart.
    std::fs::write(&path, jwks("k2", key(2))).unwrap();
    ks.check_and_reload();
    assert_eq!(ks.lookup("k2"), Some(key(2)));
    assert_eq!(ks.lookup("k1"), None);
}

#[test]
fn p3d_a_bad_file_keeps_the_previous_keys_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "keys", &format!("k1={}\n", b64(key(1))));
    let (initial, digest) = read_entitlement_keys(&[], Some(&path)).unwrap();
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&lines);
    let log: LogSink = Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_owned()));
    let ks = EntitlementKeyStore::new(
        &[format!("flag={}", b64(key(9)))],
        Some(path.clone()),
        initial,
        digest,
        Some(log),
    );
    std::fs::write(&path, "garbage line\n").unwrap();
    ks.check_and_reload();
    assert_eq!(ks.lookup("k1"), Some(key(1)));
    assert_eq!(
        lines.lock().unwrap().as_slice(),
        [
            r#"goat2-pen relay: entitlement keys hot-reload failed (keeping previous keys): --entitlement-keys-file: want kid=base64url, got "garbage line""#
        ]
    );
    assert!(ks.reload().is_err());
    assert_eq!(ks.lookup("k1"), Some(key(1)));
    // A good file comes back with the static flags merged in, by reload (SIGHUP) as by the digest check.
    std::fs::write(&path, format!("k3={}\n", b64(key(3)))).unwrap();
    ks.reload().unwrap();
    assert_eq!(ks.kids(), ["flag", "k3"]);
    // An unchanged file is not parsed again.
    std::fs::write(&path, "garbage again\n").unwrap();
    std::fs::write(&path, format!("k3={}\n", b64(key(3)))).unwrap();
    let before = lines.lock().unwrap().len();
    ks.check_and_reload();
    assert_eq!(lines.lock().unwrap().len(), before);
}

#[test]
fn p3d_a_store_without_a_file_never_touches_the_file_system() {
    let ks = EntitlementKeyStore::new(
        &[],
        None,
        EntitlementKeys::from([("k".into(), key(1))]),
        None,
        None,
    );
    for _ in 0..10 {
        assert_eq!(ks.lookup("k"), Some(key(1)));
        assert_eq!(ks.lookup("x"), None);
    }
    ks.check_and_reload();
    assert!(ks.reload().is_ok());
    assert_eq!(ks.stat_calls(), 0);
}

#[tokio::test]
async fn p3d_watch_picks_up_a_rotated_file_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "keys", &format!("a={}\n", b64(key(1))));
    let (initial, digest) = read_entitlement_keys(&[], Some(&path)).unwrap();
    let ks = EntitlementKeyStore::new(&[], Some(path.clone()), initial, digest, None);
    let (tx, rx) = tokio::sync::watch::channel(false);
    let stop = async move {
        let mut rx = rx;
        let _ = rx.wait_for(|v| *v).await;
    };
    let stop = futures_util::FutureExt::shared(Box::pin(stop));
    ks.watch(Duration::from_millis(20), stop);
    std::fs::write(&path, format!("b={}\n", b64(key(2)))).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while ks.kids() != ["b"] {
        assert!(
            Instant::now() < deadline,
            "rotation not seen: {:?}",
            ks.kids()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tx.send(true).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let calls = ks.stat_calls();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        ks.stat_calls(),
        calls,
        "the watcher kept running after stop"
    );
}

/// A check that hangs (a stalled disk, a suspended process) is followed by one check, never by one for every
/// interval it missed: ten minutes used to be followed by 300 reads of the key file back to back.
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn a_stalled_key_check_is_not_followed_by_a_burst_of_reads() {
    use std::io::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let keys = format!(
        "a={}
",
        b64(key(1))
    );
    let path = write(dir.path(), "keys", &keys);
    let (initial, digest) = read_entitlement_keys(&[], Some(&path)).unwrap();
    let ks = EntitlementKeyStore::new(&[], Some(path.clone()), initial, digest, None);
    // Reading a FIFO blocks until someone writes to it.
    let fifo = dir.path().join("fifo");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::rename(&fifo, &path).unwrap();
    let regular = write(dir.path(), "regular", &keys);
    ks.watch(
        Duration::from_secs(2),
        futures_util::FutureExt::shared(std::future::pending::<()>()),
    );
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    let began = Instant::now();
    while ks.stat_calls() == 0 {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "no check started"
        );
        std::thread::sleep(Duration::from_millis(1));
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(600)).await;
    // The writer pairs with the blocked reader; every later check reads the regular file.
    let mut unblock = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    std::fs::rename(&regular, &path).unwrap();
    unblock.write_all(keys.as_bytes()).unwrap();
    drop(unblock);
    // Real time for the checks that are due now; simulated time stands still.
    let mut quiet = 0;
    let mut calls = ks.stat_calls();
    while quiet < 50 {
        std::thread::sleep(Duration::from_millis(1));
        tokio::task::yield_now().await;
        let now = ks.stat_calls();
        quiet = if now == calls { quiet + 1 } else { 0 };
        calls = now;
    }
    assert!(calls <= 2, "{calls} reads of the key file after one stall");
}

/// A rotation between the first parse and the store's start is not lost: the store keeps the digest of the bytes its
/// keys came from, so the next check sees the new file.
#[test]
fn p3d_a_rotation_before_the_store_starts_is_still_picked_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "keys", &format!("a={}\n", b64(key(1))));
    let (initial, digest) = read_entitlement_keys(&[], Some(&path)).unwrap();
    std::fs::write(&path, format!("b={}\n", b64(key(2)))).unwrap();
    let ks = EntitlementKeyStore::new(&[], Some(path.clone()), initial, digest, None);
    assert_eq!(ks.kids(), ["a"]);
    ks.check_and_reload();
    assert_eq!(ks.kids(), ["b"]);
}

/// Go decodes `kid`, `pub` and `x` as strings before choosing: a numeric `x` beside a good `pub` fails the list
/// form, and then the map form.
#[test]
fn p3d_a_malformed_x_fails_the_key_list_as_in_go() {
    let dir = tempfile::tempdir().unwrap();
    let doc = format!(
        r#"{{"keys":[{{"kid":"k","pub":"{}","x":7}}]}}"#,
        b64(key(1))
    );
    let path = write(dir.path(), "keys.json", &doc);
    assert!(
        err_text(parse_entitlement_keys(&[], Some(&path)))
            .starts_with("--entitlement-keys-file: invalid JSON: ")
    );
}
