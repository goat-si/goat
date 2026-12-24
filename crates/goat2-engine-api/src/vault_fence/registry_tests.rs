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
