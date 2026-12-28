//! The language of a bot's host-written wait lines (#4245: a Korean UI read "Got your message. I'll start on it…" and
//! "Still on it…" in English). GOAT 2's host knows no UI language, and the same lines also reach Slack and other
//! channels, so a line follows the language the person wrote their message in, as GOAT 1's reception model answered in
//! the person's language (v1 `channels/ChannelSessionFirst.ts` @916b5ccc1b2 wrote the 20 s line with a model). The
//! script tells it: Hangul, Japanese kana, Chinese characters or Cyrillic; anything else (Latin scripts included,
//! which a script cannot tell apart) stays English, the lines GOAT 1 had.

use super::guards::{Progress, Step};
use goat2_contracts::ChildResultStatus;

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
    /// A short stable tag for storing the language ([Self::from_tag]).
    pub fn tag(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Ko => "ko",
            Self::Ja => "ja",
            Self::Zh => "zh",
            Self::Ru => "ru",
        }
    }

    /// The language a [Self::tag] names; English for anything else.
    pub fn from_tag(tag: &str) -> Self {
        match tag {
            "ko" => Self::Ko,
            "ja" => Self::Ja,
            "zh" => Self::Zh,
            "ru" => Self::Ru,
            _ => Self::En,
        }
    }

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

    /// How a worker's round ended, after its title in the line the host writes for it.
    pub fn work_state(self, status: &ChildResultStatus) -> &'static str {
        let words = match self {
            Self::En => ["finished", "failed", "stopped", "ended"],
            Self::Ko => ["완료", "실패", "중지됨", "종료"],
            Self::Ja => ["完了", "失敗", "停止", "終了"],
            Self::Zh => ["已完成", "失败", "已停止", "已结束"],
            Self::Ru => ["завершено", "ошибка", "остановлено", "закончено"],
        };
        words[match status {
            ChildResultStatus::Completed => 0,
            ChildResultStatus::Failed => 1,
            ChildResultStatus::Interrupted | ChildResultStatus::InterruptedByRestart => 2,
            _ => 3,
        }]
    }

    /// The line of a run GOAT's permissions stopped. It has to make sense to someone who reads it
    /// long after a routine ran.
    pub fn policy_stop(self) -> &'static str {
        match self {
            Self::En => {
                "GOAT refused several actions in this run because this bot isn't allowed to do them. The same request will be refused every time. To allow it, change what this bot may do in GOAT, then start the run once more."
            }
            Self::Ko => {
                "이 봇에 허용되지 않은 작업이라 GOAT이 이번 실행에서 여러 번 거절했어요. 같은 요청은 몇 번을 해도 거절돼요. 허용하려면 GOAT에서 이 봇의 권한을 바꾼 뒤 새로 실행해 주세요."
            }
            Self::Ja => {
                "このボットに許可されていない操作のため、GOAT がこの実行で複数回拒否しました。同じ依頼は何度でも拒否されます。許可するには、GOAT でこのボットの権限を変更してから実行し直してください。"
            }
            Self::Zh => {
                "此机器人没有相应权限，GOAT 在这次运行中多次拒绝了它的操作。同样的请求每次都会被拒绝。如需允许，请先在 GOAT 中更改此机器人的权限，然后重新运行。"
            }
            Self::Ru => {
                "GOAT несколько раз отклонил действия в этом запуске: у этого бота нет на них прав. Такой же запрос будет отклонён каждый раз. Чтобы разрешить, измените права бота в GOAT и запустите заново."
            }
        }
    }

    /// [super::guards::SESSION_NO_REPLY]: a completed run that wrote no reply and handed no work on.
    pub fn session_no_reply(self) -> &'static str {
        match self {
            Self::En => super::guards::SESSION_NO_REPLY,
            Self::Ko => "답장을 쓰지 못한 채 끝났어요. 다시 물어봐 주세요.",
            Self::Ja => "返信を書かずに終わってしまいました。もう一度聞いてください。",
            Self::Zh => "我没有写出回复就结束了。请再问我一次。",
            Self::Ru => "Я закончил, не написав ответа. Спросите меня ещё раз.",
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
                // Background work is active (not stalled): keep the wait line natural, with no worker jargon.
                let delegated = steps.contains(&Step::Delegated);
                Some(match self {
                    Self::En => format!(
                        "Still on it. So far I've {}. {}",
                        english_list(&words),
                        if delegated {
                            "I'll reply here once it's ready."
                        } else {
                            "I'll reply here when it's done."
                        }
                    ),
                    Self::Ko => format!(
                        "아직 작업 중이에요. 지금까지 한 일: {}. {}",
                        words.join(", "),
                        if delegated {
                            "정리되는 대로 여기로 답할게요."
                        } else {
                            "끝나면 여기로 답할게요."
                        }
                    ),
                    Self::Ja => format!(
                        "まだ作業中です。ここまでに{}ました。{}",
                        words.join("、"),
                        if delegated {
                            "まとまり次第ここで返信します。"
                        } else {
                            "終わったらここで返信します。"
                        }
                    ),
                    Self::Zh => format!(
                        "还在处理中。目前已经{}。{}",
                        words.join("、"),
                        if delegated {
                            "整理好后会在这里回复。"
                        } else {
                            "完成后会在这里回复。"
                        }
                    ),
                    Self::Ru => format!(
                        "Всё ещё работаю. Пока что: {}. {}",
                        words.join(", "),
                        if delegated {
                            "Отвечу здесь, как только будет готово."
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
            (Self::En, Step::Helper) => "started a parallel check",
            (Self::En, Step::Delegated) => "started the deeper work in the background",
            (Self::Ko, Step::Checks) => "몇 가지 확인 실행",
            (Self::Ko, Step::Lookups) => "몇 가지 찾아보기",
            (Self::Ko, Step::WebSearch) => "웹 검색",
            (Self::Ko, Step::FileSearch) => "파일 검색",
            (Self::Ko, Step::FileChange) => "파일 수정 시작",
            (Self::Ko, Step::Helper) => "추가 확인 진행",
            (Self::Ko, Step::Delegated) => "자세히 확인하는 중",
            (Self::Ja, Step::Checks) => "いくつか確認を実行し",
            (Self::Ja, Step::Lookups) => "いくつか調べ",
            (Self::Ja, Step::WebSearch) => "ウェブを検索し",
            (Self::Ja, Step::FileSearch) => "ファイルを検索し",
            (Self::Ja, Step::FileChange) => "ファイルの変更に着手し",
            (Self::Ja, Step::Helper) => "追加の確認を進め",
            (Self::Ja, Step::Delegated) => "詳しく確認を進めてい",
            (Self::Zh, Step::Checks) => "运行了几项检查",
            (Self::Zh, Step::Lookups) => "查了一些资料",
            (Self::Zh, Step::WebSearch) => "搜索了网页",
            (Self::Zh, Step::FileSearch) => "搜索了文件",
            (Self::Zh, Step::FileChange) => "开始修改文件",
            (Self::Zh, Step::Helper) => "进行了补充检查",
            (Self::Zh, Step::Delegated) => "开始深入处理",
            (Self::Ru, Step::Checks) => "несколько проверок",
            (Self::Ru, Step::Lookups) => "поиск нужных сведений",
            (Self::Ru, Step::WebSearch) => "поиск в интернете",
            (Self::Ru, Step::FileSearch) => "поиск по файлам",
            (Self::Ru, Step::FileChange) => "начатые правки в файле",
            (Self::Ru, Step::Helper) => "дополнительная проверка",
            (Self::Ru, Step::Delegated) => "начата детальная проработка",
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
            "아직 작업 중이에요. 지금까지 한 일: 웹 검색, 자세히 확인하는 중. 정리되는 대로 여기로 답할게요."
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
                lang.session_no_reply().to_owned(),
            ] {
                assert!(
                    !line.chars().any(|c| c.is_ascii_alphabetic()),
                    "{lang:?}: {line}"
                );
            }
        }
    }
}
