//! The words of a progress message, in English or Korean, from a fixed table. The only model-written text is plan step
//! text, and only where [Detail::Steps] allows it.

use std::time::Duration;

use super::projector::{Phase, Step, StepState, TurnView};

const MAX_LINES: usize = 6;
const MAX_STEP_CHARS: usize = 80;
/// A run shorter than this shows no elapsed time.
const SHOW_ELAPSED_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Lang {
    #[default]
    En,
    Ko,
}

impl Lang {
    /// The language of the person's message.
    pub(crate) fn of(text: &str) -> Self {
        let hangul = |c| matches!(c, '\u{AC00}'..='\u{D7A3}' | '\u{3131}'..='\u{318E}');
        if text.chars().any(hangul) {
            Self::Ko
        } else {
            Self::En
        }
    }
}

/// How much of the plan this audience may read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Detail {
    /// Step text: a private chat with a linked person.
    Steps,
    /// Step numbers only.
    Counts,
}

/// The fixed sentences that end a progress message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Closing {
    Stopped,
    AlreadyFinished,
    Unconfirmed,
    /// Nothing updates the message any more, whatever became of the run.
    Ended,
}

pub(crate) fn closing(kind: Closing, lang: Lang) -> &'static str {
    match (kind, lang) {
        (Closing::Stopped, Lang::En) => "Stopped.",
        (Closing::Stopped, Lang::Ko) => "중지했어요.",
        (Closing::AlreadyFinished, Lang::En) => "Run already finished.",
        (Closing::AlreadyFinished, Lang::Ko) => "이미 끝난 작업이에요.",
        (Closing::Unconfirmed, Lang::En) => "The reply may not have arrived. Open GOAT to read it.",
        (Closing::Unconfirmed, Lang::Ko) => {
            "답변이 전달되지 않았을 수 있어요. GOAT에서 확인해 주세요."
        }
        (Closing::Ended, Lang::En) => "Live updates have ended. Open GOAT to see the conversation.",
        (Closing::Ended, Lang::Ko) => "실시간 업데이트가 끝났어요. 대화는 GOAT에서 볼 수 있어요.",
    }
}

/// Shown once live updates reach their limit.
pub(crate) fn still_running(lang: Lang) -> &'static str {
    match lang {
        Lang::En => "Still running. Open GOAT to follow.",
        Lang::Ko => "아직 작업 중이에요. GOAT에서 진행 상황을 볼 수 있어요.",
    }
}

pub(crate) fn render(view: &TurnView, detail: Detail, lang: Lang, elapsed: Duration) -> String {
    let mut head = label(view.phase, lang).to_owned();
    if let Some((at, total)) = position(&view.plan) {
        head.push_str(&match (detail, lang) {
            (Detail::Steps, _) => format!(" ({at}/{total})"),
            (Detail::Counts, Lang::En) => format!(" (step {at} of {total})"),
            (Detail::Counts, Lang::Ko) => format!(" ({total}단계 중 {at}단계)"),
        });
    }
    if elapsed >= SHOW_ELAPSED_AFTER {
        let minutes = elapsed.as_secs() / 60;
        head.push_str(&match lang {
            Lang::En => format!(" · {minutes} min"),
            Lang::Ko => format!(" · {minutes}분"),
        });
    }
    if detail == Detail::Steps {
        for line in checklist(&view.plan, lang) {
            head.push('\n');
            head.push_str(&line);
        }
    }
    head
}

fn label(phase: Phase, lang: Lang) -> &'static str {
    let (en, ko) = match phase {
        Phase::Working => ("Working…", "작업하는 중…"),
        Phase::Thinking => ("Thinking…", "생각하는 중…"),
        Phase::Reading => ("Reading files…", "파일을 읽는 중…"),
        Phase::Searching => ("Searching files…", "파일을 찾는 중…"),
        Phase::Testing => ("Running tests…", "테스트를 돌리는 중…"),
        Phase::Command => ("Running a command…", "명령을 실행하는 중…"),
        Phase::Editing => ("Editing files…", "파일을 고치는 중…"),
        Phase::Web => ("Searching the web…", "웹을 검색하는 중…"),
        Phase::Screen => ("Using the computer…", "컴퓨터를 사용하는 중…"),
        Phase::Helpers => ("Working with a helper…", "도우미와 함께 작업하는 중…"),
        Phase::Tool => ("Using a tool…", "도구를 사용하는 중…"),
        Phase::Tidying => ("Tidying up the conversation…", "대화를 정리하는 중…"),
        Phase::Writing => ("Writing the reply…", "답변을 쓰는 중…"),
        Phase::Waiting => (
            "Waiting for your answer in GOAT",
            "GOAT에서 답변을 기다리고 있어요",
        ),
        Phase::WaitingHere => ("Waiting for your answer…", "답변을 기다리는 중…"),
    };
    match lang {
        Lang::En => en,
        Lang::Ko => ko,
    }
}

/// The step being worked on (1-based) and the number of steps.
fn position(plan: &[Step]) -> Option<(usize, usize)> {
    if plan.is_empty() {
        return None;
    }
    let done = plan.iter().filter(|s| s.state == StepState::Done).count();
    let at = plan
        .iter()
        .position(|s| s.state == StepState::Running)
        .map_or((done + 1).min(plan.len()), |i| i + 1);
    Some((at, plan.len()))
}

/// At most [MAX_LINES] lines, kept around the step being worked on.
fn checklist(plan: &[Step], lang: Lang) -> Vec<String> {
    let Some((at, total)) = position(plan) else {
        return Vec::new();
    };
    let shown = if total > MAX_LINES {
        MAX_LINES - 1
    } else {
        total
    };
    let first = at.saturating_sub(2).min(total - shown);
    let mut lines: Vec<String> = plan[first..first + shown]
        .iter()
        .map(|step| {
            let mark = match step.state {
                StepState::Done => '✓',
                StepState::Running => '▸',
                StepState::Pending => '○',
            };
            format!("{mark} {}", step_text(&step.text))
        })
        .collect();
    if shown < total {
        let more = total - shown;
        lines.push(match lang {
            Lang::En => format!("+{more} more"),
            Lang::Ko => format!("외 {more}개"),
        });
    }
    lines
}

/// One redacted line that can neither mention anyone nor become a link.
fn step_text(raw: &str) -> String {
    let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = goat2_secret_redaction::redact_text(&line);
    goat2_contracts::text::clamp_chars(&clean, MAX_STEP_CHARS)
        .replace('@', "@\u{200B}")
        .replace("://", ":\u{200B}//")
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
