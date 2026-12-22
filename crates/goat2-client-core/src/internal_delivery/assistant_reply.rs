//! What a person sees of an assistant reply: the text without leaked turn echoes and envelopes.
//!
//! Combines `sanitizeBotAssistantText` (`apps/web/src/bot-home/botReplySanitizer.ts`) with the protocol
//! block rules of `mobileInternalTurnNotice.ts`, so the native clients need no second pass.

use super::assistant_sanitize::{BlockRules, strip_protocol_blocks};
use super::turn_echo::no_reply_echo_answer_start;

/// The visible text of an assistant reply.
///
/// - A silent marker and leaked echo before an answer come off; the answer stays.
/// - Leaked `<USER_REQUEST>`, `<ADDITIONAL_METADATA>` and `<remote_reports>` blocks come off, closed or not,
///   with the `user` line before them.
/// - While `streaming`, an envelope that has only started (`<USER_RE`) stays hidden.
/// - Fenced code and prose about a tag stay as they are, and a reply without a leak is returned unchanged.
///
/// Whether the whole reply should be hidden is [super::is_suppressed_assistant_message].
pub fn sanitize_assistant_reply(text: &str, streaming: bool) -> String {
    let start = no_reply_echo_answer_start(text);
    let answer = match start {
        0 => text,
        at => text.get(at..).unwrap_or(text).trim_start(),
    };
    if !answer.contains('<') {
        return answer.to_owned();
    }
    let stripped = strip_protocol_blocks(
        answer,
        BlockRules {
            reply: true,
            after_echo: start > 0,
            streaming,
            ..BlockRules::default()
        },
    );
    if stripped.changed {
        stripped.text
    } else {
        answer.to_owned()
    }
}
