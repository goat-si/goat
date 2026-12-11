//! The language of a bot's host-written wait lines (#4245: a Korean UI read "Got your message. I'll start on it…" and
//! "Still on it…" in English). GOAT 2's host knows no UI language, and the same lines also reach Slack and other
//! channels, so a line follows the language the person wrote their message in, as GOAT 1's reception model answered in
//! the person's language (v1 `channels/ChannelSessionFirst.ts` @916b5ccc1b2 wrote the 20 s line with a model). The
//! script tells it: Hangul, Japanese kana, Chinese characters or Cyrillic; anything else (Latin scripts included,
//! which a script cannot tell apart) stays English, the lines GOAT 1 had.

use super::guards::{Progress, Step};

/// A language the host writes wait lines in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReceiptLang {
    #[default]
    En,
    Ko,
    Ja,
    Zh,
    Ru,
}

/// One CJK character carries about as much as a short Latin word.
const CJK_WEIGHT: usize = 3;

impl ReceiptLang {
    /// The language of a person's message by its letters: a non-Latin script that makes up at least a fifth of the
    /// message (CJK characters weighted as words) decides it, so a Korean message with a code name or a URL in it is
    /// Korean, and an English message naming one Korean word stays English.
    pub fn of_message(text: &str) -> Self {
        let (mut hangul, mut kana, mut han, mut cyrillic, mut latin) =
            (0usize, 0usize, 0usize, 0usize, 0usize);
        for c in text.chars() {
            match c as u32 {
                0x1100..=0x11FF
                | 0x3130..=0x318F
                | 0xA960..=0xA97F
                | 0xAC00..=0xD7AF
                | 0xD7B0..=0xD7FF => hangul += 1,
                0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => kana += 1,
                0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF => han += 1,
                0x0400..=0x04FF => cyrillic += 1,
                _ if c.is_ascii_alphabetic() || matches!(c as u32, 0x00C0..=0x024F) => latin += 1,
                _ => {}
            }
        }
        let script = (hangul + kana + han) * CJK_WEIGHT + cyrillic;
        if script == 0 || script * 5 < latin + script {
            return Self::En;
        }
        // Japanese mixes kana with kanji; Chinese has no kana; Korean rarely uses Hanja.
        if hangul > 0 && hangul >= kana {
            Self::Ko
        } else if kana > 0 {
            Self::Ja
        } else if han > 0 {
            Self::Zh
        } else {
            Self::Ru
        }
    }

    /// v1 CHANNEL_COPY.sessionWorking, the 55 s line.
    pub fn session_working(self) -> &'static str {
        match self {
            Self::En => "Working on it — I'll reply here.",
            Self::Ko => "작업 중이에요. 끝나면 여기로 답할게요.",
            Self::Ja => "作業中です。終わったらここで返信します。",
            Self::Zh => "正在处理，完成后会在这里回复。",
            Self::Ru => "Работаю над этим — отвечу здесь.",
        }
    }

    /// The 20 s line for a session that has not replied itself ([super::guards::progress_line]).
    pub fn progress_line(self, progress: &Progress) -> Option<String> {
        match progress {
            Progress::Answering | Progress::Composing => None,
            Progress::Working(steps) if steps.is_empty() => Some(
                match self {
                    Self::En => "Still on it. I'll reply here when it's done.",
                    Self::Ko => "아직 작업 중이에요. 끝나면 여기로 답할게요.",
                    Self::Ja => "まだ作業中です。終わったらここで返信します。",
                    Self::Zh => "还在处理中，完成后会在这里回复。",
                    Self::Ru => "Всё ещё работаю. Отвечу здесь, когда закончу.",
                }
                .to_owned(),
            ),
            Progress::Working(steps) => {
                let words: Vec<&str> = steps.iter().map(|s| self.step(*s)).collect();
                // Work a worker has is not the session stalling: say who reports back.
                let delegated = steps.contains(&Step::Delegated);
                Some(match self {
                    Self::En => format!(
                        "Still on it. So far I've {}. {}",
                        english_list(&words),
                        if delegated {
                            "I'll reply here when it reports back."
                        } else {
                            "I'll reply here when it's done."
                        }
                    ),
                    Self::Ko => format!(
                        "아직 작업 중이에요. 지금까지 한 일: {}. {}",
                        words.join(", "),
                        if delegated {
                            "작업자가 보고하면 여기로 답할게요."
                        } else {
                            "끝나면 여기로 답할게요."
                        }
                    ),
                    Self::Ja => format!(
                        "まだ作業中です。ここまでに{}ました。{}",
                        words.join("、"),
                        if delegated {
                            "ワーカーから報告が来たらここで返信します。"
                        } else {
                            "終わったらここで返信します。"
                        }
                    ),
                    Self::Zh => format!(
                        "还在处理中。目前已经{}。{}",
                        words.join("、"),
                        if delegated {
                            "等工作者汇报后会在这里回复。"
                        } else {
                            "完成后会在这里回复。"
                        }
                    ),
                    Self::Ru => format!(
                        "Всё ещё работаю. Пока что: {}. {}",
                        words.join(", "),
                        if delegated {
                            "Отвечу здесь, когда исполнитель отчитается."
                        } else {
                            "Отвечу здесь, когда закончу."
                        }
                    ),
                })
            }
            Progress::Queued => Some(
                match self {
                    Self::En => {
                        "Got your message. I'll start on it as soon as I finish the one before it."
                    }
                    Self::Ko => "메시지 받았어요. 앞의 일을 끝내는 대로 시작할게요.",
                    Self::Ja => {
                        "メッセージを受け取りました。前の作業が終わり次第、取りかかります。"
                    }
                    Self::Zh => "收到你的消息了。等我完成上一个任务就开始处理。",
                    Self::Ru => "Сообщение получено. Начну, как только закончу предыдущее.",
                }
                .to_owned(),
            ),
        }
    }

    /// A kind of work, as the line names it (English: what follows "So far I've").
    fn step(self, step: Step) -> &'static str {
        match (self, step) {
            (Self::En, Step::Checks) => "run a few checks",
            (Self::En, Step::Lookups) => "looked a few things up",
            (Self::En, Step::WebSearch) => "searched the web",
            (Self::En, Step::FileSearch) => "searched the files",
            (Self::En, Step::FileChange) => "started on a file change",
            (Self::En, Step::Helper) => "asked a helper to pitch in",
            (Self::En, Step::Delegated) => "handed the longer part to a worker",
            (Self::Ko, Step::Checks) => "몇 가지 확인 실행",
            (Self::Ko, Step::Lookups) => "몇 가지 찾아보기",
            (Self::Ko, Step::WebSearch) => "웹 검색",
            (Self::Ko, Step::FileSearch) => "파일 검색",
            (Self::Ko, Step::FileChange) => "파일 수정 시작",
            (Self::Ko, Step::Helper) => "도우미에게 도움 요청",
            (Self::Ko, Step::Delegated) => "긴 작업을 작업자에게 맡김",
            (Self::Ja, Step::Checks) => "いくつか確認を実行し",
            (Self::Ja, Step::Lookups) => "いくつか調べ",
            (Self::Ja, Step::WebSearch) => "ウェブを検索し",
            (Self::Ja, Step::FileSearch) => "ファイルを検索し",
            (Self::Ja, Step::FileChange) => "ファイルの変更に着手し",
            (Self::Ja, Step::Helper) => "ヘルパーに協力を頼み",
            (Self::Ja, Step::Delegated) => "長い作業をワーカーに任せ",
            (Self::Zh, Step::Checks) => "运行了几项检查",
            (Self::Zh, Step::Lookups) => "查了一些资料",
            (Self::Zh, Step::WebSearch) => "搜索了网页",
            (Self::Zh, Step::FileSearch) => "搜索了文件",
            (Self::Zh, Step::FileChange) => "开始修改文件",
            (Self::Zh, Step::Helper) => "请了一个助手帮忙",
            (Self::Zh, Step::Delegated) => "把较长的部分交给了工作者",
            (Self::Ru, Step::Checks) => "несколько проверок",
            (Self::Ru, Step::Lookups) => "поиск нужных сведений",
            (Self::Ru, Step::WebSearch) => "поиск в интернете",
            (Self::Ru, Step::FileSearch) => "поиск по файлам",
            (Self::Ru, Step::FileChange) => "начатые правки в файле",
            (Self::Ru, Step::Helper) => "помощь ассистента",
            (Self::Ru, Step::Delegated) => "длинная часть передана исполнителю",
        }
    }
}

/// "a", "a and b", "a, b and c".
fn english_list(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_of_the_message_picks_the_language() {
        assert_eq!(
            ReceiptLang::of_message("PR #7712 리뷰해 줘"),
            ReceiptLang::Ko
        );
        assert_eq!(
            ReceiptLang::of_message(
                "check https://github.com/goat-si/goat/pull/4245 그리고 머지해"
            ),
            ReceiptLang::Ko
        );
        assert_eq!(
            ReceiptLang::of_message("このPRをレビューして"),
            ReceiptLang::Ja
        );
        assert_eq!(ReceiptLang::of_message("帮我看一下这个PR"), ReceiptLang::Zh);
        assert_eq!(
            ReceiptLang::of_message("Посмотри этот PR, пожалуйста"),
            ReceiptLang::Ru
        );
        assert_eq!(
            ReceiptLang::of_message("Review #7712 and tell 근범 when it is merged"),
            ReceiptLang::En
        );
        assert_eq!(
            ReceiptLang::of_message("Bitte prüfe den PR"),
            ReceiptLang::En
        );
        assert_eq!(ReceiptLang::of_message("👍"), ReceiptLang::En);
        assert_eq!(ReceiptLang::of_message(""), ReceiptLang::En);
    }

    #[test]
    fn korean_lines_read_as_korean() {
        let ko = ReceiptLang::Ko;
        assert_eq!(
            ko.progress_line(&Progress::Queued).unwrap(),
            "메시지 받았어요. 앞의 일을 끝내는 대로 시작할게요."
        );
        assert_eq!(
            ko.progress_line(&Progress::Working(vec![Step::WebSearch, Step::Delegated]))
                .unwrap(),
            "아직 작업 중이에요. 지금까지 한 일: 웹 검색, 긴 작업을 작업자에게 맡김. 작업자가 보고하면 여기로 답할게요."
        );
        assert_eq!(
            ko.session_working(),
            "작업 중이에요. 끝나면 여기로 답할게요."
        );
        assert_eq!(ko.progress_line(&Progress::Composing), None);
        assert_eq!(
            ReceiptLang::En.session_working(),
            super::super::guards::SESSION_WORKING
        );
    }

    #[test]
    fn every_language_names_every_step_without_english() {
        let steps = [
            Step::Checks,
            Step::Lookups,
            Step::WebSearch,
            Step::FileSearch,
            Step::FileChange,
            Step::Helper,
            Step::Delegated,
        ];
        for lang in [
            ReceiptLang::Ko,
            ReceiptLang::Ja,
            ReceiptLang::Zh,
            ReceiptLang::Ru,
        ] {
            for line in [
                lang.progress_line(&Progress::Working(steps.to_vec()))
                    .unwrap(),
                lang.progress_line(&Progress::Working(Vec::new())).unwrap(),
                lang.progress_line(&Progress::Queued).unwrap(),
                lang.session_working().to_owned(),
            ] {
                assert!(
                    !line.chars().any(|c| c.is_ascii_alphabetic()),
                    "{lang:?}: {line}"
                );
            }
        }
    }
}
