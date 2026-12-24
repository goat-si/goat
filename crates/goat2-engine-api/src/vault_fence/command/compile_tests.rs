use std::time::{Duration, Instant};

use super::super::super::FenceFailure;
use super::super::super::test_support::write_script;
use super::compile_profile;

#[test]
fn the_launcher_gets_the_framed_policy_and_gives_the_profile() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = dir.path().join("launcher");
    let body = r#"[ "$*" = "--compile-vault-fence" ] || exit 9
cat > "$0.input"
printf 'the profile'"#;
    write_script(&launcher, body);
    // More than fits into a pipe, so that writing and reading have to take turns.
    let policy = vec![b'p'; 300_000];
    assert_eq!(compile_profile(&launcher, &policy).unwrap(), b"the profile");
    let input = std::fs::read(dir.path().join("launcher.input")).unwrap();
    assert!(input.starts_with(b"300000\npp"));
    assert_eq!(input.len(), "300000\n".len() + policy.len());
}

#[test]
fn a_launcher_without_a_profile_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    for (name, body) in [
        ("fails", "cat >/dev/null; printf half; echo why >&2; exit 1"),
        ("empty", "cat >/dev/null"),
        ("deaf", "exec <&-; exit 0"),
    ] {
        let launcher = dir.path().join(name);
        write_script(&launcher, body);
        let error = compile_profile(&launcher, b"policy").unwrap_err();
        assert_eq!(error.failure, FenceFailure::Closed, "{name}");
        assert_eq!(error.detail().contains("why"), name == "fails");
    }
    let large = dir.path().join("large");
    write_script(&large, "cat >/dev/null; head -c 3000000 /dev/zero");
    let started = Instant::now();
    let error = compile_profile(&large, b"policy").unwrap_err();
    assert_eq!(error.failure, FenceFailure::UnexpectedAnswer);
    assert!(started.elapsed() < Duration::from_secs(10));
}
