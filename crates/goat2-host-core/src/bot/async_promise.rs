use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenObligations {
    pub running_children: usize,
    pub open_ledger_entries: usize,
    /// Injectable until the host tracks active waits.
    pub active_waits: usize,
    pub active_pr_watches: usize,
    pub scheduled_tasks_created_in_run: usize,
    pub open_human_asks: usize,
}

impl OpenObligations {
    pub fn any(&self) -> bool {
        self.running_children != 0
            || self.open_ledger_entries != 0
            || self.active_waits != 0
            || self.active_pr_watches != 0
            || self.scheduled_tasks_created_in_run != 0
            || self.open_human_asks != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromiseCheck {
    Clean,
    UnbackedPromise { matched_clause: String },
}

static SHIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?ms)```.*?```|`[^`\n]*`|^\s*>[^\n]*").unwrap());
static SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[.!?;]\s+|\n|[。！？]|\bbut\b|하지만|그런데").unwrap());
static OFFER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"할까요|드릴까요|볼까요|원하시면|원하면|필요하시면|말씀해 주시면").unwrap()
});
static NEGATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:not|no|won't|cannot|can't|unable to|didn't|don't|never)\b|nothing is running|no background|안 할|못 하|할 수 없|진행 중이지 않|실행 중인 .*없|백그라운드.*없").unwrap()
});
static PAST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:already|finished|completed|done|checked and found)\b|완료했|끝났|확인했습|마쳤습").unwrap()
});
static CONDITIONAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:once|when|after|as soon as)\b.*\b(?:finishes|finish|finished|completes|complete|completed|done)\b|끝나면|완료되면").unwrap()
});
static FUTURE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)I'll|I will|will let you know|알려드릴|보고드릴").unwrap());
static PROMISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:I'll|I will|I'm going to).*(?:check|monitor|watch|keep an eye|follow up|ping|notify|update|report|let you know).*(?:in the background|once it (?:finishes|completes|is done)|when it(?:'s| is) (?:done|finished|ready)|as soon as|later|shortly|back to you)|(?:running|working|monitoring|watching|checking) (?:on it )?in the background|I'll get back to you|백그라운드에서|(?:끝나면|완료되면|끝나는 대로|완료되는 대로).*(?:알려|보고)드|(?:확인해 두고|돌려 놓고|돌려놓고|지켜보고).*(?:알려|보고)|잠시만 기다려 주시면.*(?:알려|보고)").unwrap()
});

pub fn check_unbacked_async_promise(reply_text: &str, open: OpenObligations) -> PromiseCheck {
    if open.any() {
        return PromiseCheck::Clean;
    }
    let mut masked = reply_text.as_bytes().to_vec();
    for m in SHIELD.find_iter(reply_text) {
        for b in &mut masked[m.start()..m.end()] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    let masked = String::from_utf8(masked).expect("mask preserves UTF-8");
    let mut start = 0;
    for end in SPLIT
        .find_iter(&masked)
        .map(|m| m.end())
        .chain(std::iter::once(masked.len()))
    {
        let clause = &masked[start..end];
        let trimmed = clause.trim();
        if !trimmed.ends_with('?')
            && !OFFER.is_match(clause)
            && !NEGATION.is_match(clause)
            && !(PAST.is_match(clause)
                && !(FUTURE.is_match(clause) && CONDITIONAL.is_match(clause)))
            && PROMISE.is_match(clause)
        {
            return PromiseCheck::UnbackedPromise {
                matched_clause: reply_text[start..end].trim().to_owned(),
            };
        }
        start = end;
    }
    PromiseCheck::Clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_negation_does_not_shield_a_later_promise() {
        for text in [
            "I don't have an update yet, but I'll ping you once it finishes.",
            "아직 모릅니다. 하지만 완료되면 알려드릴게요",
        ] {
            assert!(
                matches!(
                    check_unbacked_async_promise(text, OpenObligations::default()),
                    PromiseCheck::UnbackedPromise { .. }
                ),
                "{text}"
            );
        }
        for text in [
            "I won't be able to ping you once it finishes",
            "I can't monitor it in the background",
        ] {
            assert_eq!(
                check_unbacked_async_promise(text, OpenObligations::default()),
                PromiseCheck::Clean,
                "{text}"
            );
        }
    }

    #[test]
    fn detects_promises_and_shields_other_text() {
        for text in [
            "I'll check later.",
            "I'll ping you once it finishes.",
            "I'll update you when it's done.",
            "완료되면 알려드릴게요",
            "백그라운드에서 확인합니다",
        ] {
            assert!(
                matches!(
                    check_unbacked_async_promise(text, OpenObligations::default()),
                    PromiseCheck::UnbackedPromise { .. }
                ),
                "{text}"
            );
        }
        for text in [
            "I already checked and found it.",
            "I finished; I'll check later?",
            "확인했습니다.",
            "I won't check later.",
            "백그라운드에서 실행 중인 작업은 없습니다",
            "원하시면 확인해 드릴까요?",
            "`I'll check later`",
            "> I'll check later.",
            "```\nI'll check later.\n```",
            "Would you like me to check later?",
        ] {
            assert!(
                matches!(
                    check_unbacked_async_promise(text, OpenObligations::default()),
                    PromiseCheck::Clean
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn each_obligation_shields_a_promise() {
        let obligations = [
            OpenObligations {
                running_children: 1,
                ..Default::default()
            },
            OpenObligations {
                open_ledger_entries: 1,
                ..Default::default()
            },
            OpenObligations {
                active_waits: 1,
                ..Default::default()
            },
            OpenObligations {
                active_pr_watches: 1,
                ..Default::default()
            },
            OpenObligations {
                scheduled_tasks_created_in_run: 1,
                ..Default::default()
            },
            OpenObligations {
                open_human_asks: 1,
                ..Default::default()
            },
        ];
        for open in obligations {
            assert!(matches!(
                check_unbacked_async_promise("I'll check later.", open),
                PromiseCheck::Clean
            ));
        }
    }
}
