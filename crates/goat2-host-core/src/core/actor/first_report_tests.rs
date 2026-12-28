#[test]
fn a_refusal_is_reported_once_until_it_changes() {
    let mut last = None;
    assert!(super::first_report(&mut last, ("grok", "provider off")));
    assert!(!super::first_report(&mut last, ("grok", "provider off")));
    assert!(super::first_report(&mut last, ("grok", "model gone")));
    assert!(!super::first_report(&mut last, ("grok", "model gone")));
    last = None;
    assert!(super::first_report(&mut last, ("grok", "model gone")));
}
