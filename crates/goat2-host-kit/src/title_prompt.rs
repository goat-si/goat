//! The thread title prompt, lifted from v1 at 916b5ccc1b2:
//! packages/provider-core/src/server/textGenerationPrompts.ts:353-520 (`buildThreadTitlePrompt`,
//! both prompt texts verbatim, `avoidRule`, `preserveMessageEnd`, `threadTitlePromptSuffix`,
//! `policyInstruction`), textGenerationUtils.ts:43-48 (`limitSection`) and threadTitleContext.ts
//! (`limitTitleMessage`, `formatThreadTitleContext`). Lengths are UTF-16 code units, as in v1.
//! Not carried: fork sources, linked source-control context, attachment metadata and images,
//! and v1's citation and attachment-only-prompt cleanup (GOAT 2 has none of them yet).

const EARLIER_CONTENT_TRUNCATION_MARKER: &str = "[Earlier content truncated]\n\n";
const MAX_CONTEXT: i64 = 8_000;
const MAX_MESSAGE: i64 = 2_000;
const OMITTED: &str = "[Earlier content truncated]\n\n";
const TRUNCATED: &str = "\n[Content truncated]\n";

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn len16(s: &str) -> i64 {
    s.encode_utf16().count() as i64
}

fn text(u: &[u16]) -> String {
    String::from_utf16_lossy(u)
}

fn high_surrogate(u: u16) -> bool {
    (0xd800..=0xdbff).contains(&u)
}

fn low_surrogate(u: u16) -> bool {
    (0xdc00..=0xdfff).contains(&u)
}

/// v1 `limitTitleMessage`: the start and the end of `text` around a truncation note, within
/// `budget` UTF-16 units, never splitting a surrogate pair.
pub fn limit_title_message(text_in: &str, budget: i64) -> String {
    let u = units(text_in);
    let len = u.len() as i64;
    if len <= budget {
        return text_in.to_owned();
    }
    let note = len16(TRUNCATED);
    if budget <= note {
        return String::new();
    }
    let available = budget - note;
    let mut head = (available + 1) / 2;
    let mut tail = available - head;
    if high_surrogate(u[(head - 1) as usize]) {
        head -= 1;
    }
    if tail > 0 && low_surrogate(u[(len - tail) as usize]) {
        tail -= 1;
    }
    let mut out = text(&u[..head as usize]);
    out.push_str(TRUNCATED);
    if tail > 0 {
        out.push_str(&text(&u[(len - tail) as usize..]));
    }
    out
}

/// v1 `limitSection`.
pub fn limit_section(value: &str, max: usize) -> String {
    let u = units(value);
    if u.len() <= max {
        return value.to_owned();
    }
    let end = if high_surrogate(u[max - 1]) {
        max - 1
    } else {
        max
    };
    format!("{}\n\n[truncated]", text(&u[..end]))
}

fn preserve_message_end(message: &str) -> String {
    let already = message.starts_with(EARLIER_CONTENT_TRUNCATION_MARKER);
    let contents = if already {
        &message[EARLIER_CONTENT_TRUNCATION_MARKER.len()..]
    } else {
        message
    };
    let u = units(contents);
    if !already && u.len() <= 8_000 {
        return contents.to_owned();
    }
    let start = u.len().saturating_sub(8_000);
    format!("{EARLIER_CONTENT_TRUNCATION_MARKER}{}", text(&u[start..]))
}

/// Who wrote a message the title is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

/// One message of the thread (v1 `ThreadTitleMessage`, user and assistant only).
#[derive(Debug, Clone)]
pub struct TitleMessage {
    pub role: Role,
    pub text: String,
    /// Attachment names.
    pub attachments: Vec<String>,
}

/// v1 `formatThreadTitleContext` (its `message`): the first user message, then the most recent
/// user and assistant messages, within 8 000 UTF-16 units.
pub fn format_thread_title_context(messages: &[TitleMessage]) -> String {
    struct Section {
        index: usize,
        role: Role,
        prefix: &'static str,
        contents: String,
    }
    let sections: Vec<Section> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| !m.text.trim().is_empty() || !m.attachments.is_empty())
        .map(|(index, m)| {
            let mut parts = Vec::new();
            let trimmed = m.text.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
            if !m.attachments.is_empty() {
                parts.push(format!("[Attachments: {}]", m.attachments.join(", ")));
            }
            Section {
                index,
                role: m.role,
                prefix: match m.role {
                    Role::User => "USER:\n",
                    Role::Assistant => "ASSISTANT:\n",
                },
                contents: parts.join("\n"),
            }
        })
        .collect();
    let mut selected: std::collections::BTreeMap<usize, String> = Default::default();
    let mut remaining = MAX_CONTEXT - len16(OMITTED);
    let add = |s: &Section,
               budget: i64,
               selected: &mut std::collections::BTreeMap<usize, String>,
               remaining: &mut i64| {
        if selected.contains_key(&s.index) {
            return;
        }
        let limit = budget.min(*remaining) - len16(s.prefix) - 2;
        if limit <= len16(TRUNCATED) {
            return;
        }
        let contents = limit_title_message(&s.contents, limit);
        if contents.is_empty() {
            return;
        }
        let text = format!("{}{contents}", s.prefix);
        *remaining -= len16(&text) + 2;
        selected.insert(s.index, text);
    };
    let first_user = sections.iter().find(|s| s.role == Role::User);
    if let Some(first) = first_user {
        add(first, MAX_MESSAGE, &mut selected, &mut remaining);
    }
    for s in sections.iter().rev().filter(|s| s.role == Role::User) {
        let budget = MAX_MESSAGE.min(remaining - 2_000);
        add(s, budget, &mut selected, &mut remaining);
    }
    for s in sections.iter().rev().filter(|s| s.role == Role::Assistant) {
        add(s, MAX_MESSAGE, &mut selected, &mut remaining);
    }
    for role in [Role::User, Role::Assistant] {
        for s in sections.iter().rev().filter(|s| s.role == role) {
            let Some(previous) = selected.get(&s.index) else {
                continue;
            };
            let budget = len16(previous) + remaining - len16(s.prefix);
            let expanded = format!("{}{}", s.prefix, limit_title_message(&s.contents, budget));
            remaining -= len16(&expanded) - len16(previous);
            selected.insert(s.index, expanded);
        }
    }
    let retained: Vec<&Section> = sections
        .iter()
        .filter(|s| selected.contains_key(&s.index))
        .collect();
    let truncated = retained
        .iter()
        .any(|s| selected[&s.index] != format!("{}{}", s.prefix, s.contents));
    let body: Vec<&str> = retained
        .iter()
        .map(|s| selected[&s.index].as_str())
        .collect();
    let lead = if truncated || retained.len() < sections.len() {
        OMITTED
    } else {
        ""
    };
    format!("{lead}{}", body.join("\n\n"))
}

/// The UI shows the project beside the title; naming it lets small models actually omit it.
fn avoid_rule(project_title: Option<&str>, others: &str) -> String {
    match project_title.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => format!(
            "- Never include the project name ({}); the UI already shows it next to the title. Avoid {others}.",
            serde_json::to_string(name).unwrap_or_default()
        ),
        None => format!("- Avoid project names already visible in the UI, {others}."),
    }
}

fn initial_prompt(project_title: Option<&str>) -> String {
    format!(
        r#"Generate a title that will help the user recognize this GOAT thread weeks later.
Return JSON with keys title and needsRefinement.
Set needsRefinement to true only if the subject is still unknown, such as an unresolved link, "fix this", or an unexplained attachment. Otherwise set it to false.

Before answering, silently reduce the request to:
- Subject: What system, feature, or problem is this really about?
- Outcome: What does the user ultimately want to understand or change?
- Incidental instructions: What only describes how the agent should do the work?

Title the subject and outcome. Discard incidental instructions.

Editorial rules:
- 3-8 words, fewer than 40 characters.
- Use a compact noun phrase or clear action phrase.
- Capture the umbrella goal when the request lists several symptoms or steps.
- When asked about thread behavior, never include the referenced titles' topics. "[Fix login] why didn't this thread start?" means "Thread Startup Failure". Use linked topics only for requests about that work.
- Name the product change, not the mock, plan, report, branch, or PR used to produce it.
- Models, subagents, tools, output formats, and monitoring instructions do not belong in the title unless they are themselves the topic.
- For reviews, name what is being reviewed and the relevant concern. Avoid generic titles such as "Review PR 123" when linked or attached context reveals the subject.
- For research, name the question domain rather than the requested research process.
- Do not claim the work is complete.
- Do not copy and truncate the user's message.
{avoid}
- Use attached images as primary context for UI issues.
- When a URL or attachment is the only source of the subject, use available tools to inspect it directly.
- Local git history is not evidence of what a linked PR or issue is about. Never title the thread after branch names, commit messages, or merged commits found in the checkout.
- If a linked PR or issue cannot be read, fall back to the user's stated action plus its number, such as "Take Over PR 8588". This is the one case where a PR or issue number belongs in the title."#,
        avoid = avoid_rule(
            project_title,
            "quotes, labels, filler, and trailing punctuation"
        )
    )
}

fn regenerate_prompt(previous_title: &str, project_title: Option<&str>) -> String {
    format!(
        r#"Regenerate the title for an existing GOAT thread so the user can recognize it weeks later.
The previous title was {previous}.
Return JSON with keys title and needsRefinement. Set needsRefinement to false.

Determine the title in this order:
1. Read the USER messages first. Identify the latest explicit durable goal. The original subject remains the subject until the user clearly changes what the thread is about.
2. Use ASSISTANT messages to resolve vague links, unnamed code, and discovered product nouns. Do not promote one assistant finding into the thread subject unless the user adopts it as a new goal.
3. Compare that subject with the previous title. Preserve accurate scope words, especially when earlier content is truncated. Replace the previous title when it is generic, artifact-based, a completion update, or contradicted by the thread.
4. Title the durable subject and desired outcome, not the current workflow state.

Editorial rules:
- 3-8 words, fewer than 40 characters.
- Use a compact noun phrase or clear action phrase.
- Preserve the umbrella subject when later messages focus on one finding, provider, platform, or implementation detail.
- When asked about thread behavior, never include the referenced titles' topics. "[Fix login] why didn't this thread start?" means "Thread Startup Failure". Use linked topics only for requests about that work.
- A thread progressing through research, planning, implementation, review, CI, merge, and monitoring has usually not changed subjects.
- Ignore deliverables and operations such as mocks, plans, HTML, branches, PRs, tests, CI, commits, merging, and monitoring unless they are the actual topic.
- Models, subagents, tools, output formats, and monitoring instructions do not belong in the title unless they are themselves the topic.
- Treat final operational follow-ups and assistant completion summaries as weak evidence of subject.
- For reviews, name the reviewed feature or system and its durable concern, not one finding from the review.
- For research, name the question domain rather than the research process.
- Do not claim the work is complete.
- Do not copy and truncate a thread message.
{avoid}
- Use attached images as primary context for UI issues.
- When a URL or attachment is the only source of the subject, use available tools to inspect it directly.
- Local git history is not evidence of what a linked PR or issue is about. Never title the thread after branch names, commit messages, or merged commits found in the checkout.
- If a linked PR or issue cannot be read, fall back to the user's stated action plus its number, such as "Take Over PR 8588". This is the one case where a PR or issue number belongs in the title.
- Keep the previous title unchanged if it is already accurate. Otherwise return a meaningfully improved title, not a cosmetic paraphrase.

Examples of the distinction:
- A subagent-monitoring review that finds a Codex roster bug remains "Review Subagent Monitoring Risks," not "Codex Roster Bug Review."
- A vague failing-test request later identified as a lazy thread-feed mismatch becomes "Fix Lazy Thread Feed Test," not "Prevent Mobile Feed Regressions."
- A QR-sharing overhaul that ends with CI and merge work remains about QR sharing, not the PR lifecycle."#,
        previous = serde_json::to_string(previous_title).unwrap_or_default(),
        avoid = avoid_rule(
            project_title,
            "PR numbers, quotes, labels, filler, and trailing punctuation"
        )
    )
}

/// What a title prompt is built from (v1 `ThreadTitlePromptInput`, the parts GOAT 2 has).
pub struct TitlePromptInput<'a> {
    /// The first message (initial title) or the formatted thread contents (regeneration).
    pub message: &'a str,
    pub project_title: Option<&'a str>,
    /// Set for a regeneration: the thread's current title.
    pub previous_title: Option<&'a str>,
    /// The person's title instructions setting (v1 `threadTitleInstructions`).
    pub instructions: &'a str,
}

/// v1 `buildThreadTitlePrompt`'s prompt.
pub fn build_thread_title_prompt(input: &TitlePromptInput<'_>) -> String {
    let trimmed = input.instructions.trim();
    let suffix = if trimmed.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nAdditional instructions:\n{}",
            limit_section(trimmed, 20_000)
        )
    };
    match input.previous_title {
        None => format!(
            "{}\n\nUser message:\n{}{suffix}",
            initial_prompt(input.project_title),
            limit_title_message(input.message, 8_000)
        ),
        Some(previous) => format!(
            "{}\n\nThread contents:\n{}{suffix}",
            regenerate_prompt(previous, input.project_title),
            preserve_message_end(input.message)
        ),
    }
}

/// v1's output schema `{title: string, needsRefinement: boolean}` as a strict JSON Schema object
/// (v1 `toStrictJsonSchemaObject`).
pub fn output_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "title": {"type": "string"},
            "needsRefinement": {"type": "boolean"}
        },
        "required": ["title", "needsRefinement"],
        "additionalProperties": false
    })
}

/// The model's answer, validated against [output_schema] (v1 decodes with the schema;
/// `needsRefinement` defaults to false when missing). `None` when it does not match.
pub fn read_title(answer: &serde_json::Value) -> Option<String> {
    let object = answer.as_object()?;
    let title = object.get("title")?.as_str()?;
    match object.get("needsRefinement") {
        None | Some(serde_json::Value::Bool(_)) => {}
        Some(_) => return None,
    }
    // The contract promises no answer size: keep only what a card title could ever use.
    Some(goat2_contracts::text::clamp_chars(
        title,
        goat2_contracts::limits::CARD_TITLE_MAX_CHARS + 64,
    ))
}

/// The most characters (trimmed) a first message may have and still be [trivial_first_message].
pub const TRIVIAL_FIRST_MESSAGE_MAX_CHARS: usize = 20;

/// Words that carry no task on their own: greetings, acknowledgements and test pings.
const TRIVIAL_WORDS: &[&str] = &[
    "hi",
    "hii",
    "hello",
    "hey",
    "heya",
    "hiya",
    "yo",
    "sup",
    "howdy",
    "gm",
    "morning",
    "there",
    "all",
    "everyone",
    "again",
    "ok",
    "okay",
    "okey",
    "k",
    "kk",
    "ty",
    "thx",
    "thanks",
    "thank",
    "you",
    "cool",
    "nice",
    "great",
    "good",
    "yes",
    "yep",
    "yeah",
    "no",
    "nope",
    "sure",
    "test",
    "testing",
    "ping",
    "hm",
    "hmm",
    "1",
    "2",
    "3",
    "123",
    "안녕",
    "안녕하세요",
    "하이",
    "헬로",
    "ㅎㅇ",
    "테스트",
    "고마워",
    "고마워요",
    "감사",
    "감사해요",
    "감사합니다",
    "ㅇㅋ",
    "오케이",
    "네",
    "넵",
    "응",
    "ㅇㅇ",
    "좋아",
    "좋아요",
    "굿",
    "ㅋㅋ",
    "ㅎㅎ",
];

/// Part 4 P4-D: a first message too short and too empty of task content to be worth a background
/// model call for its title ("hi", "ok", "test", "안녕하세요", "👍"). Trimmed, it has at most
/// [TRIVIAL_FIRST_MESSAGE_MAX_CHARS] characters and every word is a [TRIVIAL_WORDS] entry once
/// lowercased and stripped of punctuation and symbols (a message of symbols alone has no word).
/// The thread then takes the message itself as its title.
pub fn trivial_first_message(text: &str) -> bool {
    let text = text.trim();
    text.chars().count() <= TRIVIAL_FIRST_MESSAGE_MAX_CHARS
        && text.split_whitespace().all(|word| {
            let word: String = word
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect();
            word.is_empty() || TRIVIAL_WORDS.contains(&word.as_str())
        })
}

/// v1 `hasTitleSetBeforeFirstMessage` (orchestration-v2/threadTitleGenerationEffect.ts:24-35): a title a
/// person chose (`titleSource: person`) or one set on purpose before the first message is kept;
/// an empty title, "New thread", a "<parent> thread N" placeholder or the seed made from the first
/// message gets the automatic title. A side chat always does.
pub fn title_set_before_first_message(
    title: &str,
    first_message: &str,
    side_chat: bool,
    person: bool,
) -> bool {
    if person {
        return true;
    }
    let title = title.trim();
    let placeholder = title
        .rsplit_once(" thread ")
        .is_some_and(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    // Seeds: the host's first non-blank line (core/commands.rs first_line_title) and the
    // composer's first 80 characters.
    let first_line = first_message
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let seeds = [
        goat2_contracts::text::clamp_chars(first_line, 80),
        first_message.chars().take(80).collect::<String>(),
    ];
    !side_chat
        && !title.is_empty()
        && title != "New thread"
        && !placeholder
        && !seeds.iter().any(|seed| seed.trim() == title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trivial_first_messages_are_short_greetings_acks_and_pings() {
        for text in [
            "hi",
            "Hi!",
            "ok",
            "OK.",
            "test",
            "testing 123",
            "hello there",
            "thanks!",
            "👍",
            "?",
            "안녕하세요",
            "ㅎㅇ",
            "테스트",
            "  ok thank you  ",
        ] {
            assert!(trivial_first_message(text), "{text:?} is trivial");
        }
        for text in [
            "fix the login bug",
            "hi, can you fix the build",
            "test the parser",
            "ok now refactor this module",
            "왜 빌드가 실패해?",
            "hello hello hello hello",
            "deploy",
        ] {
            assert!(!trivial_first_message(text), "{text:?} has task content");
        }
    }

    #[test]
    fn limit_title_message_keeps_both_ends_and_never_splits_a_pair() {
        assert_eq!(limit_title_message("short", 100), "short");
        let long = "a".repeat(100);
        let cut = limit_title_message(&long, 50);
        assert_eq!(len16(&cut), 50);
        assert!(cut.contains(TRUNCATED));
        assert_eq!(limit_title_message(&long, 10), "");
        // A surrogate pair at the head boundary moves out whole (v1 head -= 1).
        let pair = format!("{}{}", "a".repeat(14), "😀".repeat(20));
        let cut = limit_title_message(&pair, 50);
        assert!(!cut.contains('\u{fffd}'), "{cut}");
    }

    #[test]
    fn context_keeps_the_first_and_the_latest_messages_within_the_budget() {
        let user = |t: &str| TitleMessage {
            role: Role::User,
            text: t.into(),
            attachments: vec![],
        };
        let bot = |t: &str| TitleMessage {
            role: Role::Assistant,
            text: t.into(),
            attachments: vec![],
        };
        assert_eq!(
            format_thread_title_context(&[user("fix the sidebar"), bot("done"), user("  ")]),
            "USER:\nfix the sidebar\n\nASSISTANT:\ndone"
        );
        let mut many = vec![user("FIRST")];
        for i in 0..40 {
            many.push(bot(&format!("answer {i} {}", "x".repeat(900))));
            many.push(user(&format!("ask {i} {}", "y".repeat(900))));
        }
        let ctx = format_thread_title_context(&many);
        assert!(ctx.starts_with(OMITTED));
        assert!(ctx.contains("USER:\nFIRST"));
        assert!(ctx.contains("ask 39 "));
        assert!(len16(&ctx) <= MAX_CONTEXT);
        let with_files = TitleMessage {
            role: Role::User,
            text: "see".into(),
            attachments: vec!["a.png".into()],
        };
        assert_eq!(
            format_thread_title_context(&[with_files]),
            "USER:\nsee\n[Attachments: a.png]"
        );
    }

    #[test]
    fn the_prompts_are_v1s_with_the_project_and_instructions() {
        let p = build_thread_title_prompt(&TitlePromptInput {
            message: "the sidebar flickers",
            project_title: Some("web"),
            previous_title: None,
            instructions: "  Use Title Case  ",
        });
        assert!(p.starts_with(
            "Generate a title that will help the user recognize this GOAT thread weeks later.\n"
        ));
        assert!(p.contains("- Never include the project name (\"web\"); the UI already shows it next to the title. Avoid quotes, labels, filler, and trailing punctuation.\n"));
        assert!(p.ends_with("This is the one case where a PR or issue number belongs in the title.\n\nUser message:\nthe sidebar flickers\n\nAdditional instructions:\nUse Title Case"));
        let r = build_thread_title_prompt(&TitlePromptInput {
            message: "USER:\nfix it",
            project_title: None,
            previous_title: Some("Old \"title\""),
            instructions: "",
        });
        assert!(r.starts_with("Regenerate the title for an existing GOAT thread so the user can recognize it weeks later.\nThe previous title was \"Old \\\"title\\\"\".\n"));
        assert!(r.contains("- Avoid project names already visible in the UI, PR numbers, quotes, labels, filler, and trailing punctuation.\n"));
        assert!(r.ends_with("not the PR lifecycle.\n\nThread contents:\nUSER:\nfix it"));
    }

    #[test]
    fn the_answer_must_match_the_schema() {
        assert_eq!(
            read_title(&serde_json::json!({"title": "A", "needsRefinement": false})).as_deref(),
            Some("A")
        );
        assert_eq!(
            read_title(&serde_json::json!({"title": "A"})).as_deref(),
            Some("A")
        );
        assert_eq!(read_title(&serde_json::json!({"title": 3})), None);
        assert_eq!(
            read_title(&serde_json::json!({"title": "A", "needsRefinement": "no"})),
            None
        );
        assert_eq!(read_title(&serde_json::json!(["A"])), None);
    }
}
