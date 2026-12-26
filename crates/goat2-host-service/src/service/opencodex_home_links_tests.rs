use super::*;

fn link(device: &str, pen: &str, id: &str, generation: u64) -> IssuedHomeLink {
    IssuedHomeLink {
        device_id: device.to_owned(),
        pen_node_id: pen.to_owned(),
        link_id: id.to_owned(),
        instance_id: device.to_owned(),
        generation,
        issued_at_ms: 1,
    }
}

const A: &str = "lnk_00000000000000aa";
const B: &str = "lnk_00000000000000bb";

#[test]
fn records_are_kept_per_machine_and_pen_node_and_removed_once() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = HomeLinkLedger::new(dir.path());
    assert_eq!(ledger.for_machine("vm-1", "node-a").unwrap(), Vec::new());
    ledger.record_issued(link("vm-1", "node-a", A, 1)).unwrap();
    ledger.record_issued(link("vm-2", "node-c", B, 3)).unwrap();
    assert_eq!(ledger.for_machine("vm-1", "node-a").unwrap().len(), 1);
    // The same device id on another Pen node is another machine.
    assert!(ledger.for_machine("vm-1", "node-b").unwrap().is_empty());
    // A newer answer for the same link replaces the entry.
    ledger.record_issued(link("vm-1", "node-a", A, 2)).unwrap();
    assert_eq!(
        ledger.for_machine("vm-1", "node-a").unwrap()[0].generation,
        2
    );
    assert_eq!(ledger.remove_all(&[A.to_owned()]), Ok(1));
    assert_eq!(ledger.remove_all(&[A.to_owned()]), Ok(0));
    assert!(ledger.for_machine("vm-1", "node-a").unwrap().is_empty());
    assert_eq!(ledger.for_machine("vm-2", "node-c").unwrap().len(), 1);
}

#[test]
fn malformed_entries_are_refused_and_an_unreadable_file_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = HomeLinkLedger::new(dir.path());
    for bad in [
        link("vm-1", "node-a", "lnk_XYZ", 1),
        link("vm-1", "node-a", A, 0),
        link("", "node-a", A, 1),
        link("vm-1", "", A, 1),
        IssuedHomeLink {
            instance_id: "ocx_data_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
            ..link("vm-1", "node-a", A, 1)
        },
        IssuedHomeLink {
            instance_id: "-bad".to_owned(),
            ..link("vm-1", "node-a", A, 1)
        },
    ] {
        assert_eq!(ledger.record_issued(bad), Err(LedgerError::Invalid));
    }
    let path = dir.path().join(LEDGER_FILE);
    std::fs::write(&path, b"{not json").unwrap();
    assert_eq!(
        ledger.for_machine("vm-1", "node-a"),
        Err(LedgerError::Unreadable)
    );
    assert_eq!(
        ledger.record_issued(link("vm-1", "node-a", A, 1)),
        Err(LedgerError::Unreadable)
    );
    assert_eq!(
        ledger.remove_all(&[A.to_owned()]),
        Err(LedgerError::Unreadable)
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{not json");
}

#[test]
fn instance_ids_follow_opencodex() {
    assert!(is_instance_id("microvm-7"));
    assert!(is_instance_id(&"a".repeat(64)));
    assert!(!is_instance_id(&"a".repeat(65)));
    assert!(!is_instance_id(".x"));
    assert!(!is_instance_id("a b"));
}

#[test]
fn the_ledger_stays_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = HomeLinkLedger::new(dir.path());
    for i in 0..MAX_LINKS {
        ledger
            .record_issued(link("vm-1", "node-a", &format!("lnk_{i:016x}"), 1))
            .unwrap();
    }
    assert_eq!(
        ledger.record_issued(link("vm-1", "node-a", "lnk_ffffffffffffffff", 1)),
        Err(LedgerError::Full)
    );
    // Removing several is one write.
    let gone: Vec<String> = (0..3).map(|i| format!("lnk_{i:016x}")).collect();
    assert_eq!(ledger.remove_all(&gone), Ok(3));
    assert_eq!(
        ledger.for_machine("vm-1", "node-a").unwrap().len(),
        MAX_LINKS - 3
    );
    // A file larger than any ledger is never read.
    std::fs::write(dir.path().join(LEDGER_FILE), vec![b' '; 300 * 1024]).unwrap();
    assert_eq!(
        ledger.for_machine("vm-1", "node-a"),
        Err(LedgerError::Unreadable)
    );
}

#[test]
fn a_write_the_next_read_would_refuse_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = HomeLinkLedger::new(dir.path());
    // The longest names every field allows: the byte cap is reached before the link cap.
    let (device, pen) = ("d".repeat(256), "p".repeat(256));
    let mut refused = None;
    for i in 0..MAX_LINKS {
        let entry = IssuedHomeLink {
            instance_id: "i".repeat(64),
            ..link(&device, &pen, &format!("lnk_{i:016x}"), 1)
        };
        if let Err(e) = ledger.record_issued(entry) {
            refused = Some((i, e));
            break;
        }
    }
    let (written, error) = refused.expect("long entries reach the byte cap first");
    assert_eq!(error, LedgerError::Full);
    assert_eq!(ledger.for_machine(&device, &pen).unwrap().len(), written);
}

#[cfg(unix)]
#[test]
fn ledger_writes_atomically_0600_without_following_fixed_tmp_or_read_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let dir = tempfile::tempdir().unwrap();
    let victim = dir.path().join("victim.txt");
    std::fs::write(&victim, b"untouched").unwrap();
    let fixed_tmp = dir.path().join("opencodex-home-links.json.tmp");
    symlink(&victim, &fixed_tmp).unwrap();

    let ledger = HomeLinkLedger::new(dir.path());
    ledger.record_issued(link("vm-1", "node-a", A, 1)).unwrap();

    assert_eq!(
        std::fs::read(&victim).unwrap(),
        b"untouched",
        "pre-existing .json.tmp symlink must never be followed"
    );
    let mode = std::fs::metadata(dir.path().join(LEDGER_FILE))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "ledger file must be mode 0600");

    // Replacing ledger file with a symlink must fail closed on read.
    let target = dir.path().join("real-ledger.json");
    std::fs::rename(dir.path().join(LEDGER_FILE), &target).unwrap();
    symlink(&target, dir.path().join(LEDGER_FILE)).unwrap();
    assert_eq!(
        ledger.for_machine("vm-1", "node-a"),
        Err(LedgerError::Unreadable),
        "symlink ledger file must be refused on read"
    );
}
