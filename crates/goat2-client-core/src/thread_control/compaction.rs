// Parity-Pair: packages/goat2-client/src/shared/claudeCompaction.ts
//! Context compaction: its state in the running turn, and whether the next send compacts first
//! (packages/client-runtime/src/state/contextWindow.ts compactBeforeSendTokens).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{MAX_MODEL_SWITCH_JSON_BYTES, ThreadControlError, check_json_size, trim_non_empty};

/// Context size below which GOAT does not suggest a compaction.
pub const COMPACTION_SUGGESTION_MIN_TOKENS: u64 = 200_000;
/// Claude's one-hour prompt cache plus slack, used when the provider reports no lifetime.
pub const RESUME_COMPACTION_FALLBACK_MS: i64 = 70 * 60_000;
const RESUME_COMPACTION_NEVER_ANSWER: &str = "Don't ask again";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionPhase {
    Compacting,
    Completed,
    Failed,
    Stopped,
}

/// The compaction of the running turn, or how the last turn's one ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionState {
    pub phase: CompactionPhase,
    pub label: String,
    pub before_tokens: Option<u64>,
    pub after_tokens: Option<u64>,
}

/// State and label of a compaction item from its status and token counts.
pub fn compaction_state(
    status: &str,
    before_tokens: Option<u64>,
    after_tokens: Option<u64>,
) -> CompactionState {
    let phase = match status.trim().to_ascii_lowercase().as_str() {
        "completed" => CompactionPhase::Completed,
        "failed" => CompactionPhase::Failed,
        "cancelled" | "interrupted" => CompactionPhase::Stopped,
        _ => CompactionPhase::Compacting,
    };
    let label = match (phase, before_tokens.zip(after_tokens)) {
        (CompactionPhase::Compacting, _) => "Compacting context".to_owned(),
        (CompactionPhase::Failed, _) => "Context compaction failed".to_owned(),
        (CompactionPhase::Stopped, _) => "Context compaction stopped".to_owned(),
        (CompactionPhase::Completed, None) => "Conversation compacted".to_owned(),
        (CompactionPhase::Completed, Some((before, after))) => format!(
            "Conversation compacted {} → {} tokens",
            format_token_count(before),
            format_token_count(after)
        ),
    };
    CompactionState {
        phase,
        label,
        before_tokens,
        after_tokens,
    }
}

/// 293611 reads 294K, as formatTokens in packages/shared/src/usageFormat.ts.
pub fn format_token_count(value: u64) -> String {
    const SUFFIXES: [&str; 4] = ["K", "M", "B", "T"];
    if value < 1_000 {
        return value.to_string();
    }
    let mut unit = 1_000_u128;
    let mut text = String::new();
    for suffix in SUFFIXES {
        let (whole, rounded) = scale(u128::from(value), unit);
        text = format!("{rounded}{suffix}");
        // The unit is chosen after rounding, so 999,999 reads 1M.
        if whole < 1_000 {
            break;
        }
        unit *= 1_000;
    }
    text
}

/// value / unit with 0, 1 or 2 decimals by size, rounded half up, without an all-zero fraction.
fn scale(value: u128, unit: u128) -> (u128, String) {
    let decimals = match value / unit {
        100.. => 0,
        10.. => 1,
        _ => 2,
    };
    let power = 10_u128.pow(decimals);
    let rounded = (value * power + unit / 2) / unit;
    let (whole, fraction) = (rounded / power, rounded % power);
    if fraction == 0 {
        return (whole, whole.to_string());
    }
    let width = usize::try_from(decimals).unwrap_or(0);
    (whole, format!("{whole}.{fraction:0width$}"))
}

/// Whether the host runs this text as a compaction on this driver (goat2-engine-api
/// classify_input). Pi, OmO and mhc allow leading white space and match case. Every other driver
/// takes /compact in any case at the very start.
pub fn is_compact_command(text: &str, driver: Option<&str>) -> bool {
    const COMMAND: &str = "/compact";
    if matches!(driver, Some("pi" | "omo" | "mhc")) {
        return text
            .trim_start()
            .strip_prefix(COMMAND)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace));
    }
    text.get(..COMMAND.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(COMMAND))
        && text
            .get(COMMAND.len()..)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t', '\r', '\n']))
}

/// When GOAT compacts a thread that sat idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IdleCompactionMode {
    #[default]
    OnReturn,
    BeforeCacheExpires,
    Off,
}

impl IdleCompactionMode {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "onReturn" => Some(Self::OnReturn),
            "beforeCacheExpires" => Some(Self::BeforeCacheExpires),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

fn parse_object(
    raw: &str,
    field: &str,
) -> Result<serde_json::Map<String, Value>, ThreadControlError> {
    check_json_size(raw, MAX_MODEL_SWITCH_JSON_BYTES)?;
    serde_json::from_str(raw).map_err(|err| ThreadControlError::InvalidJson {
        field: field.to_owned(),
        reason: err.to_string(),
    })
}

/// The idle compaction mode of a provider instance: its own choice, else the environment's, from
/// the server settings object (packages/contracts/src/settings.ts resolveIdleCompaction).
pub fn resolve_idle_compaction(
    server_settings_json: &str,
    provider_instance_id: &str,
) -> Result<IdleCompactionMode, ThreadControlError> {
    let settings = parse_object(server_settings_json, "server_settings_json")?;
    let mode = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .and_then(IdleCompactionMode::parse)
    };
    let instance = settings
        .get("providerInstances")
        .and_then(|instances| instances.get(provider_instance_id))
        .and_then(|instance| instance.get("config"))
        .and_then(|config| config.get("idleCompaction"));
    let legacy = settings.get("compactIdleThreads");
    Ok(mode(instance)
        .or_else(|| mode(settings.get("idleCompaction")))
        .or_else(|| mode(legacy))
        .unwrap_or(if legacy.and_then(Value::as_bool) == Some(true) {
            IdleCompactionMode::BeforeCacheExpires
        } else {
            IdleCompactionMode::OnReturn
        }))
}

/// Whether an answered question told Claude to stop asking about compaction. answers_json is the
/// answers object of one resolved question request.
pub fn resume_compaction_dismissed(answers_json: &str) -> Result<bool, ThreadControlError> {
    Ok(parse_object(answers_json, "answers_json")?
        .iter()
        .any(|(question, answer)| {
            answer.as_str() == Some(RESUME_COMPACTION_NEVER_ANSWER)
                && is_resume_compaction_question(question)
        }))
}

/// "This session is 1h 30m old and uses 250,000 tokens. Compact it before continuing?"
fn is_resume_compaction_question(question: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let Some((age, tokens)) = question
        .strip_prefix("This session is ")
        .and_then(|rest| rest.strip_suffix(" tokens. Compact it before continuing?"))
        .and_then(|rest| rest.split_once(" old and uses "))
    else {
        return false;
    };
    let minutes = match age.split_once("h ") {
        Some((hours, minutes)) if digits(hours) => minutes,
        Some(_) => return false,
        None => age,
    };
    let mut groups = tokens.split(',');
    minutes.strip_suffix('m').is_some_and(digits)
        && groups
            .next()
            .is_some_and(|first| digits(first) && first.len() <= 3)
        && groups.all(|group| digits(group) && group.len() == 3)
}

/// What the composer knows when it decides whether the next send compacts first.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompactBeforeSendInput {
    /// Driver of the provider instance the next message goes to.
    pub driver: Option<String>,
    /// From [resolve_idle_compaction].
    pub idle_compaction: IdleCompactionMode,
    /// The provider lists a compact slash command.
    pub supports_compact_command: bool,
    /// Nothing runs, compacts or waits in the outbox.
    pub thread_idle: bool,
    /// The provider holds a conversation besides compaction commands.
    pub has_conversation: bool,
    /// The next message goes to another conversation, which starts fresh.
    pub has_pending_handoff: bool,
    pub has_open_request: bool,
    pub queue_held: bool,
    /// From [resume_compaction_dismissed], for any answered question of the thread.
    pub dismissed: bool,
    /// The person chose to keep the full history for the next send.
    pub keep_full_history: bool,
    /// The composer's text.
    pub text: String,
    /// Context tokens of the conversation, with the time of that report.
    pub used_tokens: Option<u64>,
    pub usage_updated_at_ms: Option<i64>,
    /// Lifetime of the provider's prompt cache, when it reports one.
    pub prompt_cache_ttl_ms: Option<i64>,
    /// End of the newest completed compaction, and the tokens it left.
    pub compacted_at_ms: Option<i64>,
    pub compacted_tokens: Option<u64>,
    pub now_ms: i64,
}

/// Why the next send does not compact first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactBeforeSendBlock {
    /// The provider is not Claude, or has no compact command.
    Provider,
    Busy,
    /// The text is a compaction command itself.
    CompactCommand,
    Off,
    Handoff,
    OpenRequest,
    QueueHeld,
    NoConversation,
    Dismissed,
    UnknownUsage,
    SmallContext,
    /// The prompt cache may still be warm. eligible_at_ms says when it is not.
    Recent,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactBeforeSendDecision {
    /// Tokens the offer names. None when there is no offer.
    pub tokens: Option<u64>,
    /// Send /compact before the message. False while the person keeps the full history.
    pub compacts: bool,
    pub notice: Option<String>,
    pub block: Option<CompactBeforeSendBlock>,
    /// When the offer starts if nothing changes, set with [CompactBeforeSendBlock::Recent].
    pub eligible_at_ms: Option<i64>,
}

pub fn compact_before_send(input: &CompactBeforeSendInput) -> CompactBeforeSendDecision {
    let refuse = |block| CompactBeforeSendDecision {
        block: Some(block),
        ..CompactBeforeSendDecision::default()
    };
    let driver = input.driver.as_deref().and_then(trim_non_empty);
    let refusals = [
        (
            driver != Some("claudeAgent") || !input.supports_compact_command,
            CompactBeforeSendBlock::Provider,
        ),
        (!input.thread_idle, CompactBeforeSendBlock::Busy),
        (
            is_compact_command(&input.text, driver),
            CompactBeforeSendBlock::CompactCommand,
        ),
        (
            input.idle_compaction == IdleCompactionMode::Off,
            CompactBeforeSendBlock::Off,
        ),
        (input.has_pending_handoff, CompactBeforeSendBlock::Handoff),
        (input.has_open_request, CompactBeforeSendBlock::OpenRequest),
        (input.queue_held, CompactBeforeSendBlock::QueueHeld),
        (
            !input.has_conversation,
            CompactBeforeSendBlock::NoConversation,
        ),
        (input.dismissed, CompactBeforeSendBlock::Dismissed),
    ];
    if let Some((_, block)) = refusals.into_iter().find(|(refused, _)| *refused) {
        return refuse(block);
    }
    let compacted_later = input
        .compacted_at_ms
        .filter(|at| input.usage_updated_at_ms.is_none_or(|usage| *at > usage));
    let (tokens, updated_at) = match compacted_later {
        Some(at) => (input.compacted_tokens, Some(at)),
        None => (input.used_tokens, input.usage_updated_at_ms),
    };
    let Some((tokens, updated_at)) = tokens.zip(updated_at) else {
        return refuse(CompactBeforeSendBlock::UnknownUsage);
    };
    if tokens < COMPACTION_SUGGESTION_MIN_TOKENS {
        return refuse(CompactBeforeSendBlock::SmallContext);
    }
    let lifetime = input
        .prompt_cache_ttl_ms
        .unwrap_or(RESUME_COMPACTION_FALLBACK_MS);
    let eligible_at = updated_at.saturating_add(lifetime);
    if input.now_ms < eligible_at {
        return CompactBeforeSendDecision {
            eligible_at_ms: Some(eligible_at),
            ..refuse(CompactBeforeSendBlock::Recent)
        };
    }
    let label = format_token_count(tokens);
    CompactBeforeSendDecision {
        tokens: Some(tokens),
        compacts: !input.keep_full_history,
        notice: Some(if input.keep_full_history {
            format!("Your next message keeps all {label} tokens of history.")
        } else {
            format!("Your next message compacts {label} tokens of history first.")
        }),
        ..CompactBeforeSendDecision::default()
    }
}
