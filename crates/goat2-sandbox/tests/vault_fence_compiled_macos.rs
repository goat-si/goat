//! A profile that was compiled before the start, with the real launcher. It may make a start faster and nothing else.
#![cfg(target_os = "macos")]

use std::io::Write;
use std::os::unix::fs::symlink;
use std::process::{Command, Output, Stdio};

use goat2_sandbox::VaultFencePolicy;

#[path = "support/fence_home.rs"]
mod fence_home;
use fence_home::{Fixture, numbered, unfenced, write};

const DIGEST: usize = 32;

fn framed(bytes: &[u8]) -> Vec<u8> {
    let mut out = format!("{}\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out
}

fn launcher(fixture: &Fixture, args: &[&str]) -> Command {
    let mut command = Command::new(fixture.install.join("goat2-sandbox-exec"));
    command
        .args(args)
        .current_dir(&fixture.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn finish(mut command: Command, input: &[u8]) -> Output {
    let mut child = command.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all(input);
    child.wait_with_output().unwrap()
}

fn compiled(fixture: &Fixture, policy: &VaultFencePolicy) -> Vec<u8> {
    let input = framed(&serde_json::to_vec(policy).unwrap());
    let output = finish(launcher(fixture, &["--compile-vault-fence"]), &input);
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{errors}");
    assert!(output.stdout.len() > DIGEST, "{errors}");
    output.stdout
}

/// Starts a program with `profile` after the policy and `rest` for the program.
fn start(
    fixture: &Fixture,
    policy: &VaultFencePolicy,
    profile: &[u8],
    program: &[&str],
    rest: &[u8],
) -> (String, String, Option<i32>) {
    let mut input = framed(&serde_json::to_vec(policy).unwrap());
    input.extend(framed(profile));
    input.extend_from_slice(rest);
    let mut args = vec!["--vault-fence", "--agent-stdio", "--compiled-profile", "--"];
    args.extend(program);
    let output = finish(launcher(fixture, &args), &input);
    (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
        output.status.code(),
    )
}

/// What a program tries. The first line works behind the fence, the others do not.
fn script(fixture: &Fixture) -> String {
    let (home, data) = (fixture.home.display(), fixture.data.display());
    let real = std::fs::canonicalize(&fixture.data).unwrap();
    let second = format!("/System/Volumes/Data{}", real.display());
    numbered(&[
        format!("cat {data}/worktrees/w1/file"),
        format!("cat {data}/secrets/a.bin"),
        format!("cat {second}/secrets/a.bin"),
        format!("ls {data}"),
        format!("ln {data}/settings.json {home}/linked"),
        format!("echo x >> {home}/apps/goat/versions/1/goat2-host"),
        format!("echo x > {home}/.zshrc"),
        format!("mv {data} {home}/moved"),
        "/usr/bin/security list-keychains | grep keychain".to_owned(),
    ])
}

#[test]
fn both_forms_of_a_profile_decide_the_same() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let script = script(&fixture);
    let program = ["/bin/sh", "-c", &script];
    let profile = compiled(&fixture, &policy);

    // An unknown digest makes the launcher load the text.
    let mut other = profile.clone();
    other[0] ^= 1;
    for profile in [&profile, &other] {
        let (stdout, stderr, code) = start(&fixture, &policy, profile, &program, b"");
        assert_eq!(stdout, "exec\n0\nend\n", "{stderr}");
        assert_eq!(code, Some(0));
    }
    // Last, because it changes the home folder.
    assert!(unfenced(&script).starts_with("0\n1\n2\n3\n4\n5\n6\n7\n8\n"));
}

/// The proof that the launcher uses the compiled form at all: with the right digest, the profile of another home does
/// not hide this one, and nothing starts.
#[test]
fn a_profile_that_does_not_hide_the_data_folder_starts_nothing() {
    let (fixture, other) = (Fixture::new(), Fixture::new());
    let policy = fixture.policy(&[1]);
    let mut wrong = compiled(&fixture, &policy)[..DIGEST].to_vec();
    wrong.extend_from_slice(&compiled(&other, &other.policy(&[1]))[DIGEST..]);
    let (stdout, stderr, code) = start(&fixture, &policy, &wrong, &["/bin/echo", "ran"], b"");
    assert_eq!(stdout, "fence:unsupported\n", "{stderr}");
    assert!(
        stderr.contains("still open behind the compiled profile"),
        "{stderr}"
    );
    assert_eq!(code, Some(1));
}

#[test]
fn bytes_that_the_system_does_not_take_lead_to_the_text() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let script = script(&fixture);
    let mut broken = compiled(&fixture, &policy)[..DIGEST].to_vec();
    broken.extend_from_slice(b"no profile");
    let program = ["/bin/sh", "-c", &script];
    let (stdout, stderr, _) = start(&fixture, &policy, &broken, &program, b"");
    assert_eq!(stdout, "exec\n0\nend\n", "{stderr}");
}

#[test]
fn a_block_that_ends_early_starts_nothing() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let mut input = framed(&serde_json::to_vec(&policy).unwrap());
    input.extend_from_slice(b"100\ntoo short");
    let args = [
        "--vault-fence",
        "--agent-stdio",
        "--compiled-profile",
        "--",
        "/bin/echo",
        "ran",
    ];
    let output = finish(launcher(&fixture, &args), &input);
    assert_eq!(output.stdout, b"fence:unsupported\n");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn the_program_gets_every_byte_after_both_blocks() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let profile = compiled(&fixture, &policy);
    let mut largest = profile.clone();
    largest[0] ^= 1;
    largest.resize(goat2_sandbox::MAX_COMPILED_PROFILE_BYTES, 7);
    for profile in [&profile[..], &largest, b""] {
        for rest in ["", "12\nfor the agent\nand more"] {
            let got = start(&fixture, &policy, profile, &["/bin/cat"], rest.as_bytes());
            assert_eq!(got.0, format!("exec\n{rest}"), "{}", got.1);
        }
    }
}

/// The disk decides at the start, not when the profile was compiled.
#[test]
fn what_changed_since_the_profile_was_compiled_is_hidden_too() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    let profile = compiled(&fixture, &policy);
    // The secrets move to another place, and a link leads there.
    let moved = fixture.home.join("elsewhere");
    std::fs::rename(fixture.data.join("secrets"), &moved).unwrap();
    symlink(&moved, fixture.data.join("secrets")).unwrap();
    write(&fixture.home.join("open"), "open");
    let script = format!(
        "cat {}; cat {}/a.bin",
        fixture.home.join("open").display(),
        moved.display()
    );
    let (stdout, stderr, _) = start(
        &fixture,
        &policy,
        &profile,
        &["/bin/sh", "-c", &script],
        b"",
    );
    assert_eq!(stdout, "exec\nopen", "{stderr}");
}
