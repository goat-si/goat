use super::*;

fn silence_ms(text: &str, voiced_ms: u32) -> u32 {
    Ending::classify(text).silence_ms(voiced_ms)
}

#[test]
fn unfinished_beats_short_duration_and_is_limited_to_the_last_word() {
    for word in [
        "끝나고",
        "왔는데",
        "좋은데",
        "걸으면서",
        "하지만",
        "그래서",
        "그러니까",
        "끝나면",
        "가거나",
        "가다가",
        "하도록",
        "하려고",
        "저는",
        "오늘은",
        "생각이",
        "제가",
        "일을",
        "저를",
        "집에",
        "집에서",
        "안으로",
        "위로",
        "너와",
        "일과",
        "저하고",
        "나랑",
        "우리의",
        "내일도",
        "and",
        "but",
        "SO",
        "or",
        "because",
        "the",
        "a",
        "to",
        "of",
        "with",
        "um",
        "uh",
        "맞아,",
        "네…",
        "yes...",
        "잠깐，",
        "“그래서”",
        "그리고—",
    ] {
        assert_eq!(silence_ms(word, 200), 1400, "{word}");
    }
    assert_eq!(silence_ms("the island", 1000), 800);
    assert_eq!(silence_ms("시작하고 끝났어요", 1000), 650);
    assert_eq!(silence_ms("그러니까?", 1000), 650);
}

#[test]
fn short_final_and_unknown_have_distinct_budgets() {
    for word in ["네", "응", "아니", "어", "YeS!", "no", "yeah", "okay"] {
        assert_eq!(silence_ms(word, 900), 550);
    }
    for word in [
        "끝났다",
        "할게요",
        "맞죠",
        "할까",
        "합니다",
        "그렇네",
        "그렇지",
        "done.",
        "“done!”  ",
        "끝。",
    ] {
        assert_eq!(silence_ms(word, 900), 650, "{word}");
    }
    assert_eq!(silence_ms("two words", 699), 550);
    assert_eq!(silence_ms("two words", 700), 800);
    assert_eq!(silence_ms("one two three", 100), 800);
    assert_eq!(silence_ms("  ", 40), 800);
}

#[test]
fn a_late_preview_can_extend_or_shorten_a_pause_without_losing_resumed_speech() {
    let mut turn = LiveTurn::default();
    let mut vad = live_vad(16_000);
    let voice = [32; 640 * 2];
    let quiet = [0; 640];
    turn.push(&mut vad, &voice);
    turn.preview("yes").unwrap();
    assert!(!turn.push(&mut vad, &quiet.repeat(25)).end_of_speech);
    turn.preview("yes and").unwrap();
    assert!(turn.preview("Please subscribe").is_none());
    assert!(!turn.push(&mut vad, &quiet.repeat(25)).end_of_speech);
    turn.preview("yes").unwrap();
    assert_eq!(turn.push(&mut vad, &voice).voiced_frames, 2);
    assert_eq!(turn.voiced_ms, 80);
    assert_eq!(
        turn.push(&mut vad, &quiet.repeat(30)).processed_bytes,
        640 * 28
    );
}

#[test]
fn standalone_korean_answers_do_not_override_continuations() {
    for text in ["사과", "보고서", "여기서"] {
        assert_eq!(silence_ms(text, 400), 550, "{text}");
        assert_eq!(silence_ms(&format!("{text},"), 400), 1400);
        assert_eq!(silence_ms(&format!("일단 {text}"), 400), 1400);
    }
    for text in ["사과를", "보고서를", "집에서", "도착해서", "그리고"] {
        assert_eq!(silence_ms(text, 400), 1400, "{text}");
    }
}
