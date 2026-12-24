use super::super::test_support::FixedFence;
use super::*;

fn refusal() -> FenceDecision {
    FenceDecision::Refuse(FenceStartError::refused(
        "unsupported",
        "a probe gave no answer",
    ))
}

#[test]
fn without_a_fence_every_answer_is_the_one_from_before() {
    let _none = fence_for_this_thread(None);
    assert!(installed().is_none());
    assert_eq!(decide(FenceScope::Startup), FenceDecision::Plain);
    assert_eq!(decide(FenceScope::Startup).request(), Ok(None));
    assert_eq!(folders(), None);
    assert!(denied_ports().is_empty());
    assert!(!agent_writable(Path::new("/tmp/planted")));
    let planted = Path::new("/tmp/planted");
    let arguments = [planted.to_path_buf()];
    assert_eq!(unfenced_start(Path::new("claude"), &arguments), Ok(None));
    let check = sign_in_check(Path::new("claude"), &arguments);
    assert!(check.unwrap().is_none());
    assert_eq!(program_updated("claude", planted), Ok(()));
    assert_eq!(program_installed("claude", planted), Ok(()));
    assert!(!is_fenced("fenced"));
    assert_eq!(account_refusal("refused"), None);
}

#[test]
fn an_installed_fence_answers_about_programs_and_threads() {
    let fence = FixedFence::new(FenceDecision::Plain);
    let updated = fence.updated.clone();
    let _fence = fence_for_this_thread(fence.shared());
    let program = Path::new("/usr/bin/claude");
    let start = unfenced_start(program, &[]).unwrap().unwrap();
    assert_eq!(start.program, program);
    let check = sign_in_check(program, &[]).unwrap().unwrap();
    assert_eq!(
        (check.start.clone(), &*check.path),
        (start, "/usr/bin".as_ref())
    );
    let planted = Path::new("/nonexistent/claude");
    let refused = unfenced_start(planted, &[]).unwrap_err();
    assert!(sign_in_check(planted, &[]).is_err());
    let arguments = [planted.to_path_buf()];
    assert_eq!(unfenced_start(program, &arguments), Err(refused.clone()));
    assert!(sign_in_check(program, &arguments).is_err());
    assert_eq!(program_installed("claude", planted), Err(refused.clone()));
    assert_eq!(program_installed("claude", program), Ok(()));
    for word in ["sessions", "scripts", "/nonexistent/claude"] {
        assert!(refused.to_string().contains(word), "{refused}");
    }
    assert_eq!(program_updated("claude", program), Ok(()));
    let expected = ("claude".to_owned(), program.to_path_buf());
    assert_eq!(*updated.lock().unwrap(), [expected]);
    assert!(is_fenced("fenced") && !is_fenced("other"));
    let refused = account_refusal("refused").unwrap().to_string();
    assert!(refused.contains("commandPath"), "{refused}");
    assert_eq!(account_refusal("other"), None);
}

/// A person looks for the setting, not for the path.
#[test]
fn a_refusal_says_which_setting_the_path_comes_from() {
    let home = PathBuf::from("/home/me/.goat2/claude-home");
    let refused = ProgramRefusal::WrittenByAgents { home };
    let setting = "the home folder of the account Work".to_owned();
    let named = ProgramRefusal::FromSetting {
        setting: setting.clone(),
        refusal: Box::new(refused.clone()),
    };
    assert_eq!(named.cause(), &refused);
    let text = named.to_string();
    for part in [&*setting, "/home/me/.goat2/claude-home", "another home"] {
        assert!(text.contains(part), "{text}");
    }
}

/// The folder may hold what the check wrote.
#[test]
fn the_folder_of_a_sign_in_check_goes_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("check");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("left"), "").unwrap();
    let start = UnfencedStart {
        program: "/usr/bin/claude".into(),
        args: Vec::new(),
    };
    let check = SignInCheck::new(start, "/usr/bin".into(), folder.clone());
    assert_eq!(check.folder(), folder);
    drop(check);
    assert!(!folder.exists());
}

#[test]
fn a_registry_is_filled_replaced_and_cleared() {
    let registry = Registry::new();
    assert!(registry.get().is_none());
    registry.set(FixedFence::new(FenceDecision::Plain).shared());
    let held = registry.get().unwrap();
    assert_eq!(held.decide(FenceScope::Startup), FenceDecision::Plain);
    registry.set(FixedFence::new(refusal()).shared());
    assert_eq!(
        registry.get().unwrap().decide(FenceScope::Startup),
        refusal()
    );
    registry.set(None);
    assert!(registry.get().is_none());
    assert_eq!(
        held.denied_ports(),
        [4949],
        "a caller that already asked keeps its answer"
    );
}

#[test]
fn a_thread_fence_answers_here_and_nowhere_else() {
    let outer = fence_for_this_thread(FixedFence::new(refusal()).shared());
    assert_eq!(decide(FenceScope::Startup), refusal());
    assert_eq!(
        folders().unwrap().private,
        [PathBuf::from("/home/me/.goat2")]
    );
    assert_eq!(denied_ports(), [4949]);
    assert!(agent_writable(Path::new("/nonexistent/tool")));
    std::thread::spawn(|| assert!(installed().is_none()))
        .join()
        .unwrap();
    {
        let _inner = fence_for_this_thread(None);
        assert!(installed().is_none());
    }
    assert!(
        installed().is_some(),
        "the inner one gives the outer one back"
    );
    drop(outer);
    assert!(installed().is_none());
}

#[test]
fn a_decision_becomes_a_request_or_an_error() {
    let request = FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"{}"[..]);
    assert_eq!(
        FenceDecision::Fenced(request.clone()).request(),
        Ok(Some(request))
    );
    assert_eq!(
        refusal().request().unwrap_err().failure.code(),
        "unsupported"
    );
}
