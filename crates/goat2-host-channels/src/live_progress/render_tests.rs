use super::*;

fn step(text: &str, state: StepState) -> Step {
    Step {
        text: text.to_owned(),
        state,
    }
}

fn view(phase: Phase, plan: Vec<Step>) -> TurnView {
    TurnView { phase, plan }
}

fn plan(total: usize, running: usize) -> Vec<Step> {
    (1..=total)
        .map(|n| {
            let state = match n.cmp(&running) {
                std::cmp::Ordering::Less => StepState::Done,
                std::cmp::Ordering::Equal => StepState::Running,
                std::cmp::Ordering::Greater => StepState::Pending,
            };
            step(&format!("Step {n}"), state)
        })
        .collect()
}

#[test]
fn hangul_in_the_message_picks_korean() {
    assert_eq!(Lang::of("fix the 빌드"), Lang::Ko);
    assert_eq!(Lang::of("ㅇㅇ"), Lang::Ko);
    assert_eq!(Lang::of("fix the build"), Lang::En);
    assert_eq!(Lang::of("直して"), Lang::En);
    let reading = view(Phase::Reading, Vec::new());
    let show = |lang| render(&reading, Detail::Steps, lang, Duration::ZERO);
    assert_eq!(show(Lang::En), "Reading files…");
    assert_eq!(show(Lang::Ko), "파일을 읽는 중…");
}

#[test]
fn a_private_chat_reads_the_steps_and_a_group_reads_their_number() {
    let view = view(Phase::Testing, plan(3, 2));
    let minutes = Duration::from_secs(185);
    assert_eq!(
        render(&view, Detail::Steps, Lang::En, minutes),
        "Running tests… (2/3) · 3 min\n✓ Step 1\n▸ Step 2\n○ Step 3"
    );
    assert_eq!(
        render(&view, Detail::Counts, Lang::En, Duration::from_secs(59)),
        "Running tests… (step 2 of 3)"
    );
    assert_eq!(
        render(&view, Detail::Counts, Lang::Ko, minutes),
        "테스트를 돌리는 중… (3단계 중 2단계) · 3분"
    );
}

#[test]
fn a_long_plan_is_cut_around_the_running_step() {
    let shown = |running| {
        let view = view(Phase::Working, plan(20, running));
        render(&view, Detail::Steps, Lang::En, Duration::ZERO)
    };
    for running in [1, 2, 10, 19, 20] {
        let text = shown(running);
        assert!(text.contains(&format!("▸ Step {running}")), "{text}");
        assert_eq!(text.lines().count(), 1 + MAX_LINES, "{text}");
        assert!(text.ends_with("+15 more"), "{text}");
    }
}

#[test]
fn step_text_is_one_short_redacted_line_without_mentions_or_links() {
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let raw = format!("Ask @jun about\nhttps://example.com with {token}");
    let text = step_text(&raw);
    assert!(!text.contains(&token), "{text}");
    assert!(!text.contains('\n'), "{text}");
    assert!(!text.contains("@jun") && !text.contains("://"), "{text}");
    let long = step_text(&"가".repeat(500));
    assert!(long.chars().count() <= MAX_STEP_CHARS + 1, "{long}");
}
