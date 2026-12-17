use super::*;

#[test]
fn drops_only_whole_outros_credits_and_nonverbal_captions() {
    for text in [
        " 시청해 주셔서 감사합니다. ",
        "시청해주셔서 감사합니다!",
        "구독과 좋아요 부탁드려요",
        "자막 제공",
        "자막 제공: 홍길동",
        "MBC 뉴스 홍길동입니다.",
        "MBC 뉴스 ...입니다",
        "MBC 뉴스입니다.",
        "Subtitles by ...",
        "시청해 주셔서, 감사합니다!",
        "Thanks FOR watching!",
        "please subscribe",
        "Subtitles by Alex Smith.",
        "♪ ♫ 🎵",
        "...?!",
        " ",
        "Thanks for watching Thanks for watching Thanks for watching",
    ] {
        assert_eq!(guard(text, 2000), None, "{text}");
    }
    for text in [
        "감사합니다",
        "네",
        "thank you",
        "네 네",
        "42",
        "MBC 뉴스 봤어요",
        "MBC 뉴스 관련 질문입니다",
        "please subscribe to alerts",
        "I said thanks for watching",
        "자막 제공 방법을 알려줘",
    ] {
        assert_eq!(guard(text, 100).as_deref(), Some(text));
    }
}

#[test]
fn removes_only_adjacent_runs_of_three_or_more_up_to_six_words() {
    for width in 1..=7 {
        let phrase = ["하나", "둘", "셋", "넷", "다섯", "여섯", "일곱"][..width].join(" ");
        let input = format!("앞 {phrase} {phrase} {phrase} {phrase} 뒤");
        let expected = if width <= 6 {
            format!("앞 {phrase} 뒤")
        } else {
            input.clone()
        };
        assert_eq!(guard(&input, 3000), Some(expected));
    }
    assert_eq!(
        guard("안녕하세요 안녕하세요 안녕하세요 안녕하세요", 120),
        Some("안녕하세요".into())
    );
    assert_eq!(
        guard("네 네 아니 네 네", 120),
        Some("네 네 아니 네 네".into())
    );
}

#[test]
fn rejects_implausible_length_only_below_a_quarter_second() {
    let text = "one two three four five six seven";
    assert_eq!(guard(text, 249), None);
    assert_eq!(guard(text, 250).as_deref(), Some(text));
    assert!(guard("one two three four five six", 240).is_some());
}

#[test]
fn keeps_repeated_numbers_that_are_said_on_purpose() {
    for spoken in [
        "7 7 7",
        "100 100 100 원",
        "비밀번호는 1 2 1 2 1 2",
        "3층 3층 3층",
    ] {
        assert_eq!(guard(spoken, 3000), Some(spoken.to_owned()));
    }
    assert_eq!(guard("가자 가자 가자 7", 3000), Some("가자 7".into()));
}

#[test]
fn keeps_repeated_full_width_and_other_script_digits() {
    for spoken in ["７ ７ ７", "٣ ٣ ٣"] {
        assert_eq!(guard(spoken, 3000), Some(spoken.to_owned()));
    }
}
