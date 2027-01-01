use super::*;
use goat2_contracts::limits::{COMMAND_OUTPUT_LIVE_MAX, COMMAND_OUTPUT_TAIL_UTF16};
use goat2_contracts::text::utf16_len;

fn stream(item: &str, kind: ContentStreamKind) -> StreamingText {
    StreamingText {
        item_id: ItemId::from(item),
        stream: 0,
        kind,
        text: String::new(),
        units: 0,
        base: 0,
        written: 0,
        after_seq: 0,
        at: String::new(),
        secret_tail: Default::default(),
        genui_gate: None,
        hidden: false,
    }
}

/// A command's output keeps its last 64 Ki units with offsets into the whole stream; other
/// kinds keep everything.
#[test]
fn command_output_keeps_its_tail_with_whole_stream_offsets() {
    let tail = COMMAND_OUTPUT_TAIL_UTF16 as u64;
    let mut out = stream("cmd", ContentStreamKind::CommandOutput);
    let chunk = "x".repeat(10_000);
    let mut offsets = Vec::new();
    for _ in 0..10 {
        offsets.push(out.push(&chunk));
    }
    assert_eq!(offsets, (0..10).map(|i| i * 10_000).collect::<Vec<u64>>());
    assert_eq!(out.units, 100_000);
    // Stored: cut back to the tail only past the slack, so not on every append.
    let held = utf16_len(&out.text);
    assert!(
        held >= tail && held <= tail + crate::util::command_tail_slack(),
        "{held}"
    );
    assert_eq!(out.base + held, out.units);
    // Sent: exactly the tail, at its base.
    let (base, sent) = out.sendable();
    assert_eq!((base, utf16_len(sent)), (100_000 - tail, tail));
    let mut text = stream("msg", ContentStreamKind::AssistantText);
    for _ in 0..10 {
        text.push(&chunk);
    }
    assert_eq!((text.base, utf16_len(&text.text)), (0, 100_000));
}

/// Past the live limit the least recently written command loses its text, keeps its length,
/// and a later append still lands at the right offset.
#[test]
fn past_the_live_limit_the_least_recently_written_tail_goes() {
    let mut live: HashMap<ThreadId, LiveThread> = HashMap::new();
    for i in 0..=COMMAND_OUTPUT_LIVE_MAX {
        let mut thread = new_live();
        let mut s = stream(&format!("cmd-{i}"), ContentStreamKind::CommandOutput);
        s.push("output");
        thread.streaming.push(s);
        live.insert(ThreadId::from(format!("t{i}").as_str()), thread);
        bound_command_tails(&mut live);
    }
    let kept: Vec<&StreamingText> = live.values().flat_map(|t| t.streaming.iter()).collect();
    assert_eq!(
        kept.iter().filter(|s| s.holds_command_tail()).count(),
        COMMAND_OUTPUT_LIVE_MAX
    );
    let first = live
        .get_mut(&ThreadId::from("t0"))
        .unwrap()
        .streaming
        .first_mut()
        .unwrap();
    assert_eq!((first.text.as_str(), first.base, first.units), ("", 6, 6));
    assert_eq!(
        first.push("more"),
        6,
        "offsets continue after the tail went"
    );
    assert_eq!((first.text.as_str(), first.base), ("more", 6));
}
