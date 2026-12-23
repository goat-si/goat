use super::*;

fn request() -> FenceRequest {
    FenceRequest::new(
        "/opt/goat/goat2-sandbox-exec",
        &b"{\"hidden\":\"/home/me/.goat2\"}"[..],
        ["user_namespace_blocked"],
    )
}

fn unavailable(code: &str) -> FenceOutcome {
    FenceOutcome::Unavailable { code: code.into() }
}

/// Runs [FenceRequest::confirm] against a launcher that reads the policy if `reads` and then writes `says`.
/// Also returns what the launcher read and what is left on its output.
async fn answer(
    request: &FenceRequest,
    reads: bool,
    says: &[u8],
) -> (Result<FenceAnswer, FenceStartError>, Vec<u8>, Vec<u8>) {
    // Small enough that the policy does not fit at once.
    let (mut stdin, mut launcher_in) = tokio::io::duplex(8);
    let (mut launcher_out, mut stdout) = tokio::io::duplex(4096);
    let expected = format!("{}\n", request.policy.len()).len() + request.policy.len();
    let says = says.to_vec();
    let launcher = tokio::spawn(async move {
        let mut read = vec![0; if reads { expected } else { 0 }];
        launcher_in.read_exact(&mut read).await.unwrap();
        launcher_out.write_all(&says).await.unwrap();
        (read, launcher_in)
    });
    let answer = request.confirm(&mut stdin, &mut stdout).await;
    let (mut read, mut launcher_in) = launcher.await.unwrap();
    drop(stdin);
    if reads {
        launcher_in.read_to_end(&mut read).await.unwrap();
    }
    let mut left = Vec::new();
    stdout.read_to_end(&mut left).await.unwrap();
    (answer, read, left)
}

#[tokio::test]
async fn the_agent_keeps_every_byte_after_the_answer() {
    let request = request();
    let (answer, read, left) = answer(&request, true, b"exec\n{\"id\":1}\nfence:x\n").await;
    assert_eq!(answer, Ok(FenceAnswer::Started));
    assert_eq!(left, b"{\"id\":1}\nfence:x\n");
    let policy = b"{\"hidden\":\"/home/me/.goat2\"}";
    assert_eq!(read, [b"28\n", &policy[..]].concat());
}

#[tokio::test]
async fn only_the_two_answers_count() {
    let request = request();
    for (says, expected) in [
        (&b"fence:kernel_too_old\n"[..], Ok("kernel_too_old")),
        (b"", Err(FenceStartError::Closed)),
        (b"exec", Err(FenceStartError::Closed)),
        (b"fence:unsupported", Err(FenceStartError::Closed)),
        (b"exec \n", Err(FenceStartError::UnexpectedAnswer)),
        (b"\n", Err(FenceStartError::UnexpectedAnswer)),
        (b"hello\n", Err(FenceStartError::UnexpectedAnswer)),
        (b"fence:\n", Err(FenceStartError::UnexpectedAnswer)),
        (b"fence:/home/me\n", Err(FenceStartError::UnexpectedAnswer)),
        (b"fence:a\nexec\n", Err(FenceStartError::UnexpectedAnswer)),
        (&[b'x'; 500], Err(FenceStartError::UnexpectedAnswer)),
    ] {
        let expected = expected.map(|code: &str| FenceAnswer::Refused { code: code.into() });
        let (answer, ..) = answer(&request, true, says).await;
        assert_eq!(answer, expected, "{:?}", String::from_utf8_lossy(says));
    }
}

#[tokio::test]
async fn an_answer_before_the_whole_policy_can_only_be_a_refusal() {
    let request = request();
    let (started, ..) = answer(&request, false, b"exec\n").await;
    assert_eq!(started, Err(FenceStartError::UnexpectedAnswer));
    let (refused, ..) = answer(&request, false, b"fence:unsupported\n").await;
    let code = "unsupported".into();
    assert_eq!(refused, Ok(FenceAnswer::Refused { code }));
}

#[test]
fn equality_leaves_out_the_outcome_and_debug_names_no_path() {
    let first = request();
    let second = request();
    assert!(first.record(FenceOutcome::Enforced));
    assert_eq!(first, second);
    assert_eq!(first.clone().outcome(), Some(&FenceOutcome::Enforced));
    assert_eq!(first.with_own_slot().outcome(), None);
    let codes = ["user_namespace_blocked"];
    let policy = Arc::clone(&first.policy);
    for other in [
        FenceRequest::new("/opt/other", Arc::clone(&policy), codes),
        FenceRequest::new(first.launcher(), &b"{}"[..], codes),
        FenceRequest::new(first.launcher(), policy, ["kernel_too_old"]),
    ] {
        assert_ne!(first, other);
    }
    let debug = format!("{first:?}");
    assert!(!debug.contains('/') && !debug.contains("hidden"), "{debug}");
}

#[test]
fn an_enforced_outcome_is_never_replaced_by_a_weaker_one() {
    let enforced = request();
    assert!(enforced.record(FenceOutcome::Enforced));
    assert_eq!(
        enforced.admit_plain_start("user_namespace_blocked"),
        Err(FenceStartError::Lost)
    );
    assert_eq!(enforced.outcome(), Some(&FenceOutcome::Enforced));

    let plain = request();
    let refused = plain.admit_plain_start("hard_linked_secret").unwrap_err();
    assert!(refused.to_string().contains("(hard_linked_secret)"));
    assert_eq!(plain.outcome(), None);
    plain.admit_plain_start("user_namespace_blocked").unwrap();
    assert!(plain.record(FenceOutcome::Enforced));
    assert_eq!(plain.outcome(), Some(&unavailable("user_namespace_blocked")));
}
