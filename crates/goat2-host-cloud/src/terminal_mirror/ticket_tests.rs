use std::sync::Arc;

use super::redact::MirrorRedactor;
use super::reducer::PromptKind;
use super::ticket::*;

const ACTOR: &str = "device-1";

fn book() -> TicketBook {
    TicketBook::new(Arc::default())
}

fn stamp(output_seq: u64) -> ScreenStamp {
    ScreenStamp {
        attach_id: 9,
        grid_seq: 2,
        output_seq,
    }
}

fn approval(command: &str) -> PromptContent {
    let option = |label: &str, role| PromptOption {
        label: label.into(),
        role,
    };
    PromptContent {
        kind: PromptKind::Approval,
        question: "Run this command?".into(),
        subject: PromptSubject::Command {
            text: command.into(),
            complete: true,
        },
        options: vec![
            option("Yes", OptionRole::Approve),
            option("No", OptionRole::Deny),
        ],
    }
}

/// The terminal with `content` on screen, seen by `tracker`.
fn live(tracker: &mut PromptTracker, content: &PromptContent, output_seq: u64) -> LiveTerminal {
    let id = tracker.observe(7, Some(content), stamp(output_seq));
    LiveTerminal {
        epoch: 7,
        child_pid: 100,
        child_start_time: 5_000,
        screen: stamp(output_seq),
        cols: 80,
        rows: 24,
        prompt: id.map(|id| (id, content.clone())),
    }
}

fn shown() -> (PromptTracker, LiveTerminal) {
    let mut tracker = PromptTracker::default();
    let live = live(&mut tracker, &approval("cargo test"), 1);
    (tracker, live)
}

#[test]
fn a_ticket_works_once() {
    let (_, live) = shown();
    let mut book = book();
    let yes = book.issue(&live, "Yes", ACTOR, 0, 60_000).unwrap();
    let no = book.issue(&live, "No", ACTOR, 0, 60_000).unwrap();
    let answer = book.redeem(yes.id(), "req-1", ACTOR, &live, 10).unwrap();
    assert_eq!(answer.option_label, "Yes");
    assert_eq!(answer.screen, live.screen);

    for (request, ticket, refusal) in [
        ("req-1", &yes, TicketRefusal::AlreadyAccepted),
        ("req-2", &yes, TicketRefusal::Spent),
        ("req-1", &no, TicketRefusal::RequestIdReused),
        ("req-3", &no, TicketRefusal::NotFound),
        ("", &no, TicketRefusal::InvalidRequestId),
    ] {
        assert_eq!(
            book.redeem(ticket.id(), request, ACTOR, &live, 10),
            Err(refusal),
            "{request}"
        );
    }
    assert_eq!(
        book.issue(&live, "Yes", ACTOR, 0, 60_000),
        Err(TicketRefusal::AlreadyAnswered)
    );
}

#[test]
fn the_same_question_asked_twice_is_two_prompts() {
    let question = approval("cargo test");
    let (mut tracker, first) = shown();
    let mut book = book();
    let ticket = book.issue(&first, "Yes", ACTOR, 0, 60_000).unwrap();
    // Seen again without anything in between: the same one.
    let again = tracker.observe(7, Some(&question), stamp(2));
    assert_eq!(again, first.prompt.as_ref().map(|(id, _)| *id));

    // Gone and back, with everything else exactly as the ticket knows it.
    assert_eq!(tracker.observe(7, None, stamp(3)), None);
    let second = live(&mut tracker, &question, 1);
    assert_ne!(second.prompt, first.prompt);
    assert_eq!(
        LiveTerminal {
            prompt: None,
            ..second.clone()
        },
        LiveTerminal {
            prompt: None,
            ..first
        }
    );
    assert_eq!(
        book.redeem(ticket.id(), "req-1", ACTOR, &second, 10),
        Err(TicketRefusal::OtherPrompt)
    );
}

#[test]
fn an_answered_prompt_comes_back_only_on_a_later_screen() {
    let question = approval("cargo test");
    let (mut tracker, first) = shown();
    tracker.input_sent();
    // The screen has not moved since the answer.
    assert_eq!(tracker.observe(7, Some(&question), stamp(1)), None);
    let asked_again = tracker.observe(7, Some(&question), stamp(2));
    assert!(asked_again.is_some());
    assert_ne!(asked_again, first.prompt.map(|(id, _)| id));
    // The same content in another epoch is another prompt too.
    assert_ne!(tracker.observe(8, Some(&question), stamp(2)), asked_again);
}

#[test]
fn a_ticket_fits_only_the_terminal_it_was_made_for() {
    let (mut tracker, was) = shown();
    let other_prompt = live(&mut tracker, &approval("rm -r build"), 1).prompt;
    type Change = Box<dyn Fn(&mut LiveTerminal)>;
    let changes: Vec<(TicketRefusal, Change)> = vec![
        (TicketRefusal::OtherEpoch, Box::new(|t| t.epoch += 1)),
        (TicketRefusal::OtherProcess, Box::new(|t| t.child_pid += 1)),
        (
            TicketRefusal::OtherProcess,
            Box::new(|t| t.child_start_time += 1),
        ),
        (TicketRefusal::Resized, Box::new(|t| t.cols += 1)),
        (TicketRefusal::Resized, Box::new(|t| t.rows += 1)),
        (
            TicketRefusal::ScreenMoved,
            Box::new(|t| t.screen.output_seq += 1),
        ),
        (
            TicketRefusal::ScreenMoved,
            Box::new(|t| t.screen.grid_seq += 1),
        ),
        (
            TicketRefusal::ScreenMoved,
            Box::new(|t| t.screen.attach_id += 1),
        ),
        (TicketRefusal::NoPrompt, Box::new(|t| t.prompt = None)),
        (
            TicketRefusal::OtherPrompt,
            Box::new(move |t| t.prompt = other_prompt.clone()),
        ),
        (
            TicketRefusal::NoSuchOption,
            Box::new(|t| {
                if let Some((_, content)) = t.prompt.as_mut() {
                    content.options[0].label = "Yes, always".into();
                }
            }),
        ),
    ];
    for (refusal, change) in changes {
        let mut book = book();
        let ticket = book.issue(&was, "Yes", ACTOR, 0, 60_000).unwrap();
        let mut now = was.clone();
        change(&mut now);
        assert_eq!(
            book.redeem(ticket.id(), "req-1", ACTOR, &now, 10),
            Err(refusal)
        );
        // Gone for good, even if the terminal looked right again.
        assert_eq!(
            book.redeem(ticket.id(), "req-1", ACTOR, &was, 10),
            Err(TicketRefusal::NotFound)
        );
    }
}

#[test]
fn tickets_expire_belong_to_one_actor_and_can_be_voided() {
    let (_, live) = shown();
    let mut book = book();
    let ticket = book.issue(&live, "Yes", ACTOR, 1_000, u64::MAX).unwrap();
    assert_eq!(ticket.expires_at_ms(), 1_000 + MAX_TICKET_TTL_MS);
    assert_eq!(
        book.redeem(ticket.id(), "req-1", "device-2", &live, 1_001),
        Err(TicketRefusal::WrongActor)
    );
    assert_eq!(
        book.redeem(ticket.id(), "req-1", ACTOR, &live, ticket.expires_at_ms()),
        Err(TicketRefusal::Expired)
    );
    let ticket = book.issue(&live, "Yes", ACTOR, 1_000, 60_000).unwrap();
    book.void_all();
    assert_eq!(
        book.redeem(ticket.id(), "req-1", ACTOR, &live, 1_001),
        Err(TicketRefusal::NotFound)
    );
    for _ in 0..=MAX_OPEN_TICKETS {
        book.issue(&live, "No", ACTOR, 0, 60_000).unwrap();
    }
    let first = book.issue(&live, "Yes", ACTOR, 0, 60_000).unwrap();
    for _ in 0..MAX_OPEN_TICKETS {
        book.issue(&live, "No", ACTOR, 0, 60_000).unwrap();
    }
    assert_eq!(
        book.redeem(first.id(), "req-1", ACTOR, &live, 1),
        Err(TicketRefusal::NotFound)
    );
}

#[test]
fn an_option_must_be_on_screen_exactly_once() {
    let mut tracker = PromptTracker::default();
    let mut content = approval("cargo test");
    content.options.push(content.options[0].clone());
    let live = live(&mut tracker, &content, 1);
    let mut book = book();
    for label in ["Yes", "yes", "Ye", ""] {
        assert_eq!(
            book.issue(&live, label, ACTOR, 0, 60_000),
            Err(TicketRefusal::NoSuchOption),
            "{label:?}"
        );
    }
}

#[test]
fn a_command_that_is_not_fully_shown_can_only_be_denied() {
    let mut cut_short = approval("cargo test");
    cut_short.subject = PromptSubject::Command {
        text: "cargo test".into(),
        complete: false,
    };
    for content in [
        cut_short,
        approval("curl -H 'Authorization: Bearer abcdefghijklmnop' https://x.example"),
        approval("echo safe\x1b[2K\rrm -r ~"),
        approval("echo \u{202e}safe"),
        approval(&"x".repeat(100_000)),
    ] {
        let mut tracker = PromptTracker::default();
        let live = live(&mut tracker, &content, 1);
        let mut book = book();
        assert_eq!(
            book.issue(&live, "Yes", ACTOR, 0, 60_000),
            Err(TicketRefusal::NotFullyShown)
        );
        assert!(book.issue(&live, "No", ACTOR, 0, 60_000).is_ok());
    }
}

#[test]
fn a_command_with_a_value_of_the_cli_can_only_be_denied() {
    // Broken across rows in a box, beside a wider row, in a form no shared rule knows.
    let value = "plum orchard violet kettle";
    let content = approval(
        "a row that is wider than the box below it
│ say plum orch │
│ ard violet    │
│ kettle now    │",
    );
    let mut tracker = PromptTracker::default();
    let live = live(&mut tracker, &content, 1);
    let mut book = TicketBook::new(Arc::new(MirrorRedactor::new([value])));
    assert_eq!(
        book.issue(&live, "Yes", ACTOR, 0, 60_000),
        Err(TicketRefusal::NotFullyShown)
    );
}

#[test]
fn an_answer_that_was_not_typed_can_be_given_again() {
    let (_, live) = shown();
    let mut book = book();
    let ticket = book.issue(&live, "Yes", ACTOR, 0, 60_000).unwrap();
    let answer = book.redeem(ticket.id(), "req-1", ACTOR, &live, 1).unwrap();
    book.not_typed(&answer);
    let ticket = book.issue(&live, "No", ACTOR, 2, 60_000).unwrap();
    // The first request stays used up.
    assert_eq!(
        book.redeem(ticket.id(), "req-1", ACTOR, &live, 3),
        Err(TicketRefusal::RequestIdReused)
    );
    assert!(book.redeem(ticket.id(), "req-2", ACTOR, &live, 3).is_ok());
}

#[test]
fn debug_output_holds_no_prompt_text() {
    let (_, live) = shown();
    let ticket = book().issue(&live, "Yes", ACTOR, 0, 1).unwrap();
    let shown = format!("{live:?} {ticket:?}");
    assert!(
        !shown.contains("cargo") && !shown.contains("Yes"),
        "{shown}"
    );
}

#[test]
fn a_paste_is_one_frame_of_clean_text() {
    assert_eq!(
        frame_paste("one\r\ntwo\n한글").unwrap(),
        "\x1b[200~one\ntwo\n한글\x1b[201~".as_bytes()
    );
    for (text, refusal) in [
        ("", PasteRefusal::Empty),
        ("a\x1b[201~\rb", PasteRefusal::PasteMarker),
        ("a[201~b", PasteRefusal::PasteMarker),
        ("a\u{9b}200~b", PasteRefusal::ControlCharacter),
        ("a\x1bb", PasteRefusal::ControlCharacter),
        ("a\rb", PasteRefusal::ControlCharacter),
        ("a\tb", PasteRefusal::ControlCharacter),
        ("a\x03", PasteRefusal::ControlCharacter),
        ("a\x7f", PasteRefusal::ControlCharacter),
        ("a\u{85}", PasteRefusal::ControlCharacter),
    ] {
        assert_eq!(frame_paste(text), Err(refusal), "{text:?}");
    }
    // Characters are counted after the line ends were unified.
    let longest = "한\r\n".repeat(MAX_PASTE_CHARS / 2);
    assert!(frame_paste(&longest).is_ok());
    assert_eq!(
        frame_paste(&format!("{longest}x")),
        Err(PasteRefusal::TooLong)
    );
}
