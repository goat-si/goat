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
    assert_eq!(ledger.remove(A), Ok(true));
    assert_eq!(ledger.remove(A), Ok(false));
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
    assert_eq!(ledger.remove(A), Err(LedgerError::Unreadable));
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
