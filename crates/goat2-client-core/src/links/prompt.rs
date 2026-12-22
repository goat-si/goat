//! The `?prompt=` of a thread deep link (`packages/shared/src/promptLinks.ts` `parseThreadLinkPrompt`).
//!
//! A prompt is free text: it may hold encoded newlines and backslashes, and may be longer than any other link. So it
//! leaves the URL before the strict link checks run, and is bounded and cleaned here instead.

use serde::{Deserialize, Serialize};
use url::form_urlencoded;

use super::parser::{MAX_DEEP_LINK_URL_BYTES, contains_control_char};

/// Longest accepted prompt in UTF-16 code units, counted before hidden characters are removed.
pub const MAX_THREAD_LINK_PROMPT_UTF16: usize = 8_000;

/// Longest raw thread link that carries a prompt: one UTF-16 unit takes at most nine percent-encoded bytes.
pub const MAX_THREAD_PROMPT_LINK_URL_BYTES: usize =
    MAX_DEEP_LINK_URL_BYTES + 9 * MAX_THREAD_LINK_PROMPT_UTF16;

/// Why the prompt of an otherwise valid thread link was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusedPromptReason {
    /// More than [`MAX_THREAD_LINK_PROMPT_UTF16`] UTF-16 code units.
    TooLong,
    /// Nothing but characters a reader cannot see.
    OnlyHiddenCharacters,
}

/// The prompt a thread link asks to put into the composer. Never sent without the person's action.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeepLinkPrompt {
    Text {
        text: String,
        /// Invisible characters removed from `text`, for the notice shown with the draft.
        hidden_characters: u32,
    },
    /// The thread still opens; the app says why its prompt was dropped.
    Refused { reason: RefusedPromptReason },
}

/// A raw link split into the link without its `prompt` parameters and the first decoded prompt.
pub(super) struct SplitPromptLink {
    pub(super) url: String,
    pub(super) prompt: String,
}

/// Takes the `prompt` parameters out of `raw_url`. `None` when there is none, or the link breaks a rule that holds for
/// the prompt too (total length, unencoded control characters).
pub(super) fn split_prompt(raw_url: &str) -> Option<SplitPromptLink> {
    if raw_url.len() > MAX_THREAD_PROMPT_LINK_URL_BYTES || contains_control_char(raw_url) {
        return None;
    }
    let (link, fragment) = match raw_url.split_once('#') {
        Some((link, fragment)) => (link, Some(fragment)),
        None => (raw_url, None),
    };
    let (base, query) = link.split_once('?')?;

    let mut prompt = None;
    let mut kept = Vec::new();
    for pair in query.split('&') {
        match form_urlencoded::parse(pair.as_bytes()).next() {
            Some((key, value)) if key == "prompt" => {
                prompt.get_or_insert_with(|| value.into_owned());
            }
            _ => kept.push(pair),
        }
    }
    let prompt = prompt?;

    let mut url = base.to_owned();
    if !kept.is_empty() {
        url.push('?');
        url.push_str(&kept.join("&"));
    }
    if let Some(fragment) = fragment {
        url.push('#');
        url.push_str(fragment);
    }
    Some(SplitPromptLink { url, prompt })
}

/// Bounds and cleans a decoded prompt. `None` when it is blank.
pub(super) fn read_prompt(raw: &str) -> Option<DeepLinkPrompt> {
    if raw.encode_utf16().count() > MAX_THREAD_LINK_PROMPT_UTF16 {
        return Some(DeepLinkPrompt::Refused {
            reason: RefusedPromptReason::TooLong,
        });
    }
    let (text, hidden_characters) = remove_hidden_characters(raw);
    match (text.is_empty(), hidden_characters) {
        (true, 0) => None,
        (true, _) => Some(DeepLinkPrompt::Refused {
            reason: RefusedPromptReason::OnlyHiddenCharacters,
        }),
        (false, _) => Some(DeepLinkPrompt::Text {
            text,
            hidden_characters,
        }),
    }
}

/// Hidden characters let a model read instructions the person reviewing the prompt cannot see.
fn remove_hidden_characters(raw: &str) -> (String, u32) {
    const ZERO_WIDTH_JOINER: char = '\u{200D}';

    let normalized = raw
        .replace("\r\n", "\n")
        .replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    let mut hidden: u32 = 0;
    let visible: Vec<char> = normalized
        .chars()
        .filter(|&c| {
            let drop = is_hidden(c);
            hidden += u32::from(drop);
            !drop
        })
        .collect();

    let mut text = String::with_capacity(normalized.len());
    for (index, &c) in visible.iter().enumerate() {
        // A joiner stays only inside an emoji sequence.
        let joins_emoji = || {
            index > 0
                && is_emoji_part(visible[index - 1])
                && visible.get(index + 1).copied().is_some_and(is_emoji_part)
        };
        if c == ZERO_WIDTH_JOINER && !joins_emoji() {
            hidden += 1;
        } else {
            text.push(c);
        }
    }
    (text.trim().to_owned(), hidden)
}

fn is_hidden(c: char) -> bool {
    matches!(
        c,
        '\u{0000}'..='\u{0008}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000E}'..='\u{001F}'
            | '\u{007F}'..='\u{009F}'
            | '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'
            | '\u{200C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0D}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{FFF0}'..='\u{FFFB}'
            | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

fn is_emoji_part(c: char) -> bool {
    matches!(c, '\u{1F000}'..='\u{1FAFF}' | '\u{2190}'..='\u{2BFF}' | '\u{FE0F}')
}
