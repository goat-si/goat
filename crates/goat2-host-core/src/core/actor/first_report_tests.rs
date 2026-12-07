#[test]
fn a_refusal_is_reported_once_until_it_changes() {
    let mut last = None;
    assert!(super::first_report(&mut last, ("cursor", "provider off")));
    assert!(!super::first_report(&mut last, ("cursor", "provider off")));
    assert!(super::first_report(&mut last, ("cursor", "model gone")));
    assert!(!super::first_report(&mut last, ("cursor", "model gone")));
    last = None;
    assert!(super::first_report(&mut last, ("cursor", "model gone")));
}
