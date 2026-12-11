//! Generated ids are written into memory files next to the person's text, so they must never trip
//! the secret scanner themselves: `m-6511502419104f0ebfcb2e4b688e1708` holds a 13-digit run that
//! passes the Luhn check, and the scanner's card rule refused the whole remember.

use goat2_memory::io::generated_hex_id_from;
use goat2_memory::secrets::scan_for_secrets;

const CARD_LIKE: &str = "6511502419104f0ebfcb2e4b688e1708";
const CLEAN: &str = "a6511502419b04f0ebfcb2e4b688e170";

#[test]
fn the_flaky_memory_id_is_refused_by_the_scanner() {
    let content = format!("<!-- mem:m-{CARD_LIKE} -->\nOsprey locker pin WQ9033 noted\n");
    assert_eq!(
        scan_for_secrets(&content),
        Err(vec!["secret_redaction".to_owned()])
    );
}

#[test]
fn a_generated_id_never_holds_a_card_like_digit_run() {
    let mut candidates = vec![CARD_LIKE.to_owned(), CLEAN.to_owned()].into_iter();
    let id = generated_hex_id_from("m-", || candidates.next().expect("a candidate"));
    assert_eq!(id, format!("m-{CLEAN}"));
    let content = format!("<!-- mem:{id} -->\nOsprey locker pin WQ9033 noted\n");
    assert_eq!(scan_for_secrets(&content), Ok(()));
}
