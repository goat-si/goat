use super::*;

/// An update removes old versions that nothing names, and an install that fails points back at one.
#[test]
fn an_install_waits_for_an_update_of_its_prefix() {
    let (tmp, fake, prefix) = stable_fixture();
    let before = mutations(&fake);
    let held = crate::update::activation::lock_prefix_within(&prefix, Duration::ZERO).unwrap();
    let mut new = managed_context(&fake, tmp.path(), &prefix, "new");
    new.deadline = Instant::now() + Duration::from_millis(300);
    let err = new.execute(install()).unwrap_err();
    assert!(err.contains("another update is running"), "{err}");
    assert_eq!(mutations(&fake), before);
    drop(held);
    let new = managed_context(&fake, tmp.path(), &prefix, "new");
    new.execute(install()).unwrap();
}
