use std::ffi::OsString;

use super::super::test_support::{FixedFence, write_script};
use super::super::{FenceDecision, FenceFailure, FenceStartError, fence_for_this_thread};
use super::*;

/// Two folders on a PATH. Agents can change the first.
struct Fixture {
    _dir: tempfile::TempDir,
    planted: PathBuf,
    system: PathBuf,
    path: OsString,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (planted, system) = (dir.path().join("home/bin"), dir.path().join("system"));
    for name in ["ps", "lsof", "ssh", "gh"] {
        write_script(&planted.join(name), "exit 0");
    }
    write_script(&system.join("gh"), "exit 0");
    write_script(&system.join("aside"), "exit 0");
    let path = std::env::join_paths([Path::new("relative"), &planted, &system]).unwrap();
    Fixture {
        _dir: dir,
        planted,
        system,
        path,
    }
}

impl Fixture {
    fn fence(&self, decision: FenceDecision) -> super::super::ThreadFence {
        let fence = FixedFence {
            writable: self.planted.clone(),
            ..FixedFence::new(decision)
        };
        fence_for_this_thread(fence.shared())
    }

    fn find(&self, name: &str, scope: Option<FenceScope<'_>>) -> io::Result<FoundProgram> {
        find(name, Some(&self.path), scope)
    }
}

fn fenced() -> FenceRequest {
    FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"{}"[..])
}

#[test]
fn without_a_fence_names_stay_names() {
    let fixture = fixture();
    let _none = fence_for_this_thread(None);
    assert_eq!(system("ps").unwrap(), Path::new("ps"));
    for name in ["gh", "missing", "bin/tool"] {
        let found = fixture.find(name, Some(FenceScope::Startup)).unwrap();
        assert_eq!(found.path, Path::new(name));
        assert_eq!(found.fence, None);
    }
}

#[test]
fn a_system_program_has_a_fixed_path_and_never_a_planted_one() {
    let fixture = fixture();
    let _fence = fixture.fence(FenceDecision::Plain);
    // Every system this runs on has these two. The rest differs between systems.
    for name in ["ps", "sh"] {
        let path = system(name).unwrap();
        assert!(path.is_absolute(), "{}", path.display());
        assert_eq!(path.file_name(), Some(OsStr::new(name)));
        assert!(!path.starts_with(&fixture.planted));
    }
    for name in SYSTEM_PROGRAMS.iter().chain(OF_THIS_SYSTEM) {
        match system(name) {
            Ok(path) => assert!(path.is_absolute(), "{name}"),
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::NotFound, "{name}"),
        }
    }
}

/// Each belongs to one system, and on another one its name says nothing.
#[test]
fn a_program_of_one_system_is_known_only_there() {
    let _fence = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    for (name, is_here) in [
        ("tmutil", cfg!(target_os = "macos")),
        ("security", cfg!(target_os = "macos")),
        ("gdbus", cfg!(target_os = "linux")),
        // Git finds its helpers itself, behind the fence.
        ("git-credential-osxkeychain", false),
        ("git-credential-libsecret", false),
    ] {
        match system(name) {
            Ok(path) => assert!(is_here && path.is_absolute(), "{name}: {path:?}"),
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
                assert!(!is_here, "{name}: {error}");
            }
            // A Linux without the package.
            Err(error) => assert!(is_here && !cfg!(target_os = "macos"), "{name}: {error}"),
        }
    }
}

#[test]
fn a_system_program_agents_can_change_is_not_used() {
    let fence = FixedFence {
        writable: "/".into(),
        ..FixedFence::new(FenceDecision::Plain)
    };
    let _fence = fence_for_this_thread(fence.shared());
    let error = system("ps").unwrap_err();
    let failure = &FenceStartError::of(&error)
        .expect("a fence failure")
        .failure;
    assert_eq!(failure.code(), "program_agent_writable");
}

#[test]
fn an_unknown_system_program_is_an_error_with_and_without_a_fence() {
    for fence in [None, FixedFence::new(FenceDecision::Plain).shared()] {
        let _fence = fence_for_this_thread(fence);
        let error = system("gh").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}

#[test]
fn a_program_agents_can_change_is_refused_unless_it_starts_fenced() {
    let fixture = fixture();
    let planted = fixture.planted.join("gh");
    {
        let _fence = fixture.fence(FenceDecision::Fenced(fenced()));
        let found = fixture.find("gh", Some(FenceScope::Startup)).unwrap();
        assert_eq!((found.path, found.fence), (planted.clone(), Some(fenced())));
        // Without a scope the caller says it cannot start it behind the fence.
        let error = fixture.find("gh", None).unwrap_err();
        let expected = FenceFailure::AgentWritable {
            program: planted.clone(),
        };
        assert_eq!(FenceStartError::of(&error).unwrap().failure, expected);
        assert!(error.to_string().contains("gh"), "{error}");
    }
    let _fence = fixture.fence(FenceDecision::Plain);
    assert!(fixture.find("gh", Some(FenceScope::Startup)).is_err());
    assert!(
        find(&planted, None, None).is_err(),
        "a full path is judged too"
    );
    let found = fixture.find("aside", None).unwrap();
    assert_eq!(found.path, fixture.system.join("aside"));
    assert_eq!(found.fence, None);
}

#[test]
fn a_refusal_a_missing_program_and_a_relative_one_are_errors() {
    let fixture = fixture();
    let refused = FenceStartError::refused("unsupported", "why");
    let _fence = fixture.fence(FenceDecision::Refuse(refused.clone()));
    let error = fixture
        .find("aside", Some(FenceScope::Startup))
        .unwrap_err();
    assert_eq!(FenceStartError::of(&error), Some(&refused));
    let missing = fixture.find("missing", None).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    for name in ["./gh", "bin/gh", ""] {
        let error = fixture.find(name, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
    }
    let gone = fixture.system.join("gone");
    let error = find(&gone, None, None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

#[test]
fn a_credential_goes_to_the_systems_program_or_one_that_was_written_down() {
    let fixture = fixture();
    {
        let _none = fence_for_this_thread(None);
        assert_eq!(for_credential(Path::new("gh")).unwrap(), None);
    }
    let _fence = fixture.fence(FenceDecision::Fenced(fenced()));
    let start = for_credential(Path::new("sh")).unwrap().unwrap();
    assert!(
        ["/usr/bin/sh", "/bin/sh"]
            .map(Path::new)
            .contains(&&*start.program)
    );
    let written_down = fixture.system.join("aside");
    let start = for_credential(&written_down).unwrap().unwrap();
    assert_eq!(start.program, written_down);
    assert!(for_credential(&fixture.planted.join("gh")).is_err());
}
