// Parity-Pair: packages/goat2-client/src/leafDirectives.ts
//! What a person sees of an assistant reply: the text without leaked turn echoes and envelopes.
//!
//! Combines `sanitizeBotAssistantText` (`apps/web/src/bot-home/botReplySanitizer.ts`) with the protocol
//! block rules of `mobileInternalTurnNotice.ts`, so the native clients need no second pass.

use std::borrow::Cow;

use goat2_contracts::leaf_directives::strip_leaf_directives;

use super::assistant_sanitize::{BlockRules, strip_protocol_blocks};
use super::citation_tags::strip_citation_tags;
use super::turn_echo::no_reply_echo_answer_start;

/// The visible text of an assistant reply.
///
/// - A silent marker and leaked echo before an answer come off; the answer stays.
/// - Leaked `<USER_REQUEST>`, `<ADDITIONAL_METADATA>` and `<remote_reports>` blocks come off, closed or not,
///   with the `user` line before them.
/// - While `streaming`, an envelope that has only started (`<USER_RE`) stays hidden.
/// - A line that is only an engine's own directive (`::browser-complete{...}`) comes off.
/// - Fenced code and prose about a tag stay as they are, and a reply without a leak is returned unchanged.
///
/// Whether the whole reply should be hidden is [super::is_suppressed_assistant_message].
pub fn sanitize_assistant_reply(text: &str, streaming: bool) -> String {
    let text = &*without_directives(text, streaming);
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
        strip_citation_tags(&stripped.text).into_owned()
    } else {
        strip_citation_tags(answer).into_owned()
    }
}

/// `text` without leaked directive lines and the blank lines they leave at its ends.
pub(super) fn without_directives(text: &str, streaming: bool) -> Cow<'_, str> {
    match strip_leaf_directives(text, streaming) {
        Cow::Owned(rest) => Cow::Owned(rest.trim_end().trim_start_matches(['\n', '\r']).to_owned()),
        whole => whole,
    }
}
