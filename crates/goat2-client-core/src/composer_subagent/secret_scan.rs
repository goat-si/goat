//! Keys in text a person writes or pastes. What a key looks like comes from `packages/secret-redaction/rules.json`.
//! This module adds what a composer needs: a name for each key, no placeholders or public values, and keys that are
//! still being typed.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use goat2_secret_redaction::find_secret_matches;

/// The longest name that a `[secret:NAME]` token may carry on every client.
pub const MAX_SECRET_NAME_LEN: usize = 64;

/// Rules that need a look at the value, because ordinary text matches them too.
const CONTEXT_RULES: [&str; 2] = ["bearer-auth", "url-userinfo"];

/// How the name of a secret value ends, without `_` and `-`: the names of the `secret-assignment` rules.
const CREDENTIAL_ENDINGS: [&str; 13] = [
    "token",
    "apikey",
    "secret",
    "secretkey",
    "password",
    "passwd",
    "passphrase",
    "credential",
    "credentials",
    "privatekey",
    "accesskey",
    "signingkey",
    "authkey",
];

/// A front-end build ships these variables to every browser.
const PUBLIC_NAMES: [&str; 9] = [
    "NEXT_PUBLIC_",
    "NUXT_PUBLIC_",
    "EXPO_PUBLIC_",
    "PUBLIC_",
    "VITE_",
    "REACT_APP_",
    "VUE_APP_",
    "GATSBY_",
    "STORYBOOK_",
];

const PLACEHOLDERS: [&str; 7] = [
    "vault:",
    "op://",
    "your",
    "process.env",
    "os.environ",
    "example",
    "changeme",
];

/// A shorter start of a key is an ordinary word too often. No word starts like a JWT, so one character less will do there.
const MIN_UNFINISHED_LEN: usize = 9;

/// A key in a text. The range covers the value only, without its name or quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerSecret {
    pub rule_id: &'static str,
    pub suggested_name: String,
    pub utf8: Range<usize>,
    pub utf16: Range<usize>,
}

/// How sure the end of a finding is. Of two with one start, the surer one goes first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum End {
    Known,
    /// The value may go on after it, or end before.
    Guessed,
    /// The start of a key in a draft. It only ever hides more than the other findings.
    Draft,
}

#[derive(Clone, Copy)]
struct Found {
    rule_id: &'static str,
    start: usize,
    end: usize,
    sure: End,
}

impl Found {
    fn token(rule_id: &'static str, start: usize, end: usize) -> Self {
        Self {
            rule_id,
            start,
            end,
            sure: End::Known,
        }
    }
}

/// The keys of `text`, in order and without overlaps. `unfinished` also finds a key that is still being typed, for text
/// that is about to be stored.
pub fn scan_composer_secrets(text: &str, unfinished: bool) -> Vec<ComposerSecret> {
    let bytes = text.as_bytes();
    let mut found: Vec<Found> = find_secret_matches(text, &CONTEXT_RULES)
        .into_iter()
        .filter_map(|hit| read_match(bytes, hit.rule_id, hit.start, hit.end))
        .chain(google_aq_keys(bytes))
        .collect();
    // Of two keys with one start, the exact one and then the longer one stays in the map.
    found.sort_by_key(|hit| (Reverse(hit.sure), hit.end));
    let ends = found.iter().map(|hit| (hit.start, hit.end)).collect();
    found.extend(named_values(bytes, &ends));
    if unfinished {
        let drafts = unfinished_tokens(text).into_iter();
        let sure = End::Draft;
        found.extend(
            drafts
                .chain(unfinished_password(text))
                .map(|hit| Found { sure, ..hit }),
        );
    }
    found.sort_by_key(|hit| (hit.start, hit.sure, Reverse(hit.end)));

    let mut names: HashMap<String, Option<String>> = HashMap::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut secrets: Vec<ComposerSecret> = Vec::new();
    let (mut covered, mut utf8_at, mut utf16_at) = (0, 0, 0);
    let mut last_end = End::Known;
    for hit in found {
        if hit.start < covered {
            // Two findings overlap: hide both. A guessed end does not move a known one.
            let is_longer = hit.end > covered && (hit.sure, last_end) != (End::Guessed, End::Known);
            if let Some(last) = secrets.last_mut().filter(|_| is_longer) {
                utf16_at += text[covered..hit.end].encode_utf16().count();
                (last.utf8.end, last.utf16.end) = (hit.end, utf16_at);
                (covered, utf8_at) = (hit.end, hit.end);
                last_end = hit.sure;
            }
            continue;
        }
        let assigned = assigned_name(bytes, hit.start);
        if assigned.as_deref().is_some_and(is_public_name) {
            continue;
        }
        let own = assigned.and_then(|name| {
            names
                .entry(name)
                .or_insert_with_key(|raw| {
                    let name = raw.replace('-', "_");
                    is_valid_secret_name(&name, None).then_some(name)
                })
                .clone()
        });
        let name = own.unwrap_or_else(|| fallback_name(hit.rule_id, &text[hit.start..]).to_owned());
        utf16_at += text[utf8_at..hit.start].encode_utf16().count();
        let utf16_end = utf16_at + text[hit.start..hit.end].encode_utf16().count();
        secrets.push(ComposerSecret {
            rule_id: hit.rule_id,
            suggested_name: numbered(name, &mut counts, &mut used),
            utf8: hit.start..hit.end,
            utf16: utf16_at..utf16_end,
        });
        (covered, utf8_at, utf16_at) = (hit.end, hit.end, utf16_end);
        last_end = hit.sure;
    }
    secrets
}

/// Whether `name` may stand for a key in a message. It must not hold a key, nor `value`.
pub fn is_valid_secret_name(name: &str, value: Option<&str>) -> bool {
    let bytes = name.as_bytes();
    if !(1..=MAX_SECRET_NAME_LEN).contains(&bytes.len())
        || bytes[0].is_ascii_digit()
        || !bytes.iter().copied().all(is_word)
    {
        return false;
    }
    // A shorter value is found in ordinary names by chance, for example while it is being typed.
    if value.is_some_and(|value| value.len() >= 6 && name.contains(value)) {
        return false;
    }
    let any = |test: fn(&u8) -> bool| bytes.iter().any(test);
    if bytes.len() >= 32
        && any(u8::is_ascii_digit)
        && any(u8::is_ascii_uppercase)
        && any(u8::is_ascii_lowercase)
    {
        return false;
    }
    // A key can follow a prefix such as `MY_`, where the rules see no boundary.
    let mut parts = name.to_owned();
    for (at, _) in name.match_indices('_') {
        parts.push('\n');
        parts.push_str(&name[at + 1..]);
    }
    find_secret_matches(&parts, &[]).is_empty() && unfinished_tokens(name).is_empty()
}

/// Checks a match of a rule and cuts it down to the value.
fn read_match(bytes: &[u8], rule_id: &'static str, start: usize, end: usize) -> Option<Found> {
    let (mut start, mut end) = (start, end);
    match rule_id {
        // xai-grok-4 is a model.
        "xai-api-key" if bytes[start..].starts_with(b"xai-grok-") => return None,
        "url-userinfo" if b"$<%*".contains(&bytes[start]) => return None,
        "bearer-auth" => {
            start = run(bytes, start, is_blank);
            while end > start && bytes[end - 1] == b'.' {
                end -= 1;
            }
            if end - start < 16 {
                return None;
            }
        }
        _ => {}
    }
    Some(Found {
        rule_id,
        start,
        end,
        sure: match rule_id {
            "bearer-auth" => End::Guessed,
            _ => End::Known,
        },
    })
}

/// The values of `API_KEY=value` and `"apiKey": "value"`, also when the closing quote is missing. Each value is read once.
/// `ends` has the end of each key that a rule knows, by its start. Without a closing quote the value ends there.
fn named_values(bytes: &[u8], ends: &HashMap<usize, usize>) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let is_json = bytes[at] == b':';
        at += 1;
        if !is_json && bytes[at - 1] != b'=' {
            continue;
        }
        let gap = |byte| is_blank(byte) || (is_json && is_line_end(byte));
        let mut start = run(&bytes[..bytes.len().min(at + 8)], at, gap);
        let is_escaped = bytes.get(start) == Some(&b'\\');
        let quote = bytes
            .get(start + usize::from(is_escaped))
            .copied()
            .filter(|byte| *byte == b'"' || (*byte == b'\'' && !is_json));
        if quote.is_some() {
            start += 1 + usize::from(is_escaped);
        } else if is_json {
            continue;
        }
        start = after_bearer(bytes, start);
        let Some(name) = assigned_name(bytes, start).filter(|name| !is_public_name(name)) else {
            continue;
        };
        let folded = name.to_ascii_lowercase().replace(['_', '-'], "");
        if !CREDENTIAL_ENDINGS.iter().any(|end| folded.ends_with(end)) {
            continue;
        }
        if let (None, Some(end)) = (quote, ends.get(&start)) {
            at = *end;
            continue;
        }
        let in_value = |byte| {
            !is_line_end(byte)
                && match quote {
                    Some(quote) => byte != quote,
                    None => !is_blank(byte) && !matches!(byte, b'"' | b'\'' | b'`'),
                }
        };
        // The start of the value decides. The rest is read only when it is skipped afterwards.
        let judged = run(&bytes[..bytes.len().min(start + 256)], start, in_value);
        let is_variable = is_json || !name.bytes().any(|byte| byte.is_ascii_lowercase());
        if !is_likely_value(&bytes[start..judged], is_variable) {
            continue;
        }
        at = run(bytes, judged, in_value);
        let is_closed = quote.is_some() && bytes.get(at).copied() == quote;
        if let (false, Some(end)) = (is_closed, ends.get(&start)) {
            at = *end;
            continue;
        }
        let end = at - usize::from(is_escaped && bytes[at - 1] == b'\\');
        found.push(Found {
            rule_id: "secret-assignment",
            start,
            end,
            sure: if is_closed { End::Known } else { End::Guessed },
        });
    }
    found
}

fn after_bearer(bytes: &[u8], start: usize) -> usize {
    match bytes.get(start..start + 6) {
        Some(word) if word.eq_ignore_ascii_case(b"bearer") => {
            let value = run(bytes, start + 6, is_blank);
            if value > start + 6 { value } else { start }
        }
        _ => start,
    }
}

/// Variables, placeholders and code are not values. A name that is no variable, such as `token` in code, needs a digit.
fn is_likely_value(value: &[u8], is_variable: bool) -> bool {
    if value.len() < 8
        || b"$<{[(*=".contains(&value[0])
        || value.iter().all(|byte| *byte == value[0])
    {
        return false;
    }
    let is_placeholder = PLACEHOLDERS.iter().any(|start| {
        value
            .get(..start.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(start.as_bytes()))
    });
    !is_placeholder
        && !value.iter().any(|byte| b"(){}<>;".contains(byte))
        && (is_variable || value.iter().any(u8::is_ascii_digit))
}

fn is_public_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    PUBLIC_NAMES.iter().any(|start| name.starts_with(start))
}

/// The name in `NAME=value`, `NAME = "value"` or `"name": "value"`, for the value at `start`. A parameter of a link names nothing.
fn assigned_name(bytes: &[u8], start: usize) -> Option<String> {
    let back = |from: usize, limit: usize, accepts: fn(u8) -> bool| {
        let mut at = from;
        while at > 0 && from - at < limit && accepts(bytes[at - 1]) {
            at -= 1;
        }
        at
    };
    let is_gap = |byte: u8| is_blank(byte) || is_line_end(byte);
    let mut at = back(start, 8, is_blank);
    if at < start && at >= 6 && bytes[at - 6..at].eq_ignore_ascii_case(b"bearer") {
        at -= 6;
    }
    let mut is_json = false;
    if at > 0 && matches!(bytes[at - 1], b'"' | b'\'') {
        is_json = bytes[at - 1] == b'"';
        at = back(at - 1, 1, |byte| byte == b'\\');
    }
    let sign = back(at, 8, is_blank);
    let end = if sign > 0 && bytes[sign - 1] == b'=' {
        back(sign - 1, 8, is_blank)
    } else {
        let sign = back(at, 8, is_gap);
        if !is_json || sign == 0 || bytes[sign - 1] != b':' {
            return None;
        }
        let quote = back(sign - 1, 8, is_gap).checked_sub(1)?;
        if bytes[quote] != b'"' {
            return None;
        }
        quote
    };
    let first = back(end, 129, is_token_byte);
    let is_query = first > 0 && b"?&;".contains(&bytes[first - 1]);
    let is_name = first < end && end - first <= 128 && !is_query;
    is_name.then(|| String::from_utf8_lossy(&bytes[first..end]).into_owned())
}

/// Google's `AQ.` keys, which rules.json does not list.
fn google_aq_keys(bytes: &[u8]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + 3 <= bytes.len() {
        if &bytes[at..at + 3] == b"AQ." && (at == 0 || !is_token_byte(bytes[at - 1])) {
            let end = run(bytes, at + 3, is_token_byte);
            if end - at >= 23 {
                found.push(Found::token("google-api-key", at, end));
            }
            at = end;
        } else {
            at += 1;
        }
    }
    found
}

/// The start of a key: a word that the rules take for one once more characters follow.
fn unfinished_tokens(text: &str) -> Vec<Found> {
    let zeros = "0".repeat(40);
    let mut probe = String::new();
    let mut lines: Vec<(usize, Range<usize>)> = Vec::new();
    let is_break = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    for word in text.split(is_break) {
        let word = word.trim_end_matches('.');
        if word.len() + 1 < MIN_UNFINISHED_LEN || !looks_random(word) {
            continue;
        }
        let start = word.as_ptr() as usize - text.as_ptr() as usize;
        // The second one completes keys that are made of several parts.
        for more in [zeros.as_str(), "000000000000000000000000.000000.000000"] {
            lines.push((probe.len(), start..start + word.len()));
            probe.extend([word, more, "\n"]);
        }
    }
    find_secret_matches(&probe, &[])
        .into_iter()
        .map(|hit| (hit.rule_id, hit.start))
        .chain(
            google_aq_keys(probe.as_bytes())
                .into_iter()
                .map(|hit| (hit.rule_id, hit.start)),
        )
        .filter_map(|(rule_id, hit)| {
            let (line, word) = &lines[lines.partition_point(|(start, _)| *start <= hit) - 1];
            let start = word.start + hit - line;
            let is_model =
                rule_id == "xai-api-key" && text[start.min(word.end)..].starts_with("xai-grok-");
            let min = MIN_UNFINISHED_LEN - usize::from(rule_id == "jwt");
            (start + min <= word.end && !is_model).then(|| Found::token(rule_id, start, word.end))
        })
        .collect()
}

/// Words such as `npm_config` or `pypi-server2` are not the start of a key.
fn looks_random(word: &str) -> bool {
    word.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| {
            let count = |test: fn(&u8) -> bool| part.as_bytes().iter().filter(|b| test(b)).count();
            part.len() >= 6
                && (count(u8::is_ascii_digit) >= 2
                    || (count(u8::is_ascii_uppercase) > 0 && count(u8::is_ascii_lowercase) > 0))
        })
}

/// The password of an address that ends before its host. Up to five digits are a port.
fn unfinished_password(text: &str) -> Option<Found> {
    let shown = text.strip_suffix([' ', '@', '\n']).unwrap_or(text);
    let word = shown.split(char::is_whitespace).next_back()?;
    let start = shown.len() - word.len();
    let probe = format!("{word}@h");
    let hit = find_secret_matches(&probe, &["url-userinfo"])
        .into_iter()
        .rfind(|hit| hit.rule_id == "url-userinfo" && hit.end == word.len())?;
    let value = &word.as_bytes()[hit.start..];
    let digits = value
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let is_port =
        (1..=5).contains(&digits) && value.get(digits).is_none_or(|byte| b".!:*~".contains(byte));
    let is_password =
        value.len() >= 6 && value.is_ascii() && !is_port && !b"$<%*".contains(&value[0]);
    is_password.then_some(Found {
        rule_id: hit.rule_id,
        start: start + hit.start,
        end: shown.len(),
        sure: End::Draft,
    })
}

fn fallback_name(rule_id: &str, value: &str) -> &'static str {
    match rule_id {
        "openai-style-key" if value.starts_with("sk-ant-") => "ANTHROPIC_API_KEY",
        "openai-style-key" if value.starts_with("sk-or-") => "OPENROUTER_API_KEY",
        "openai-style-key" if value.starts_with("sk-proj-") => "OPENAI_API_KEY",
        // Many providers use a plain `sk-`.
        "openai-style-key" => "API_KEY",
        "github-token" | "github-pat" => "GITHUB_TOKEN",
        "gitlab-token" => "GITLAB_TOKEN",
        "xai-api-key" => "XAI_API_KEY",
        "google-api-key" => "GOOGLE_API_KEY",
        "google-oauth-token" => "GOOGLE_OAUTH_TOKEN",
        "slack-token" => "SLACK_TOKEN",
        "goat-mcp-token" => "GOAT_MCP_TOKEN",
        "goat-share-token" => "GOAT_SHARE_TOKEN",
        "goat-public-webhook-token" => "GOAT_WEBHOOK_TOKEN",
        "aws-access-key" => "AWS_ACCESS_KEY_ID",
        "stripe-key" => "STRIPE_SECRET_KEY",
        "huggingface-token" => "HF_TOKEN",
        "npm-token" => "NPM_TOKEN",
        "pypi-token" => "PYPI_TOKEN",
        "groq-api-key" => "GROQ_API_KEY",
        "perplexity-api-key" => "PERPLEXITY_API_KEY",
        "linear-api-key" => "LINEAR_API_KEY",
        "onepassword-service-token" => "OP_SERVICE_ACCOUNT_TOKEN",
        "onepassword-secret-key" => "OP_SECRET_KEY",
        "jwt" => "JWT_TOKEN",
        "bearer-auth" => "API_TOKEN",
        "url-userinfo" => "URL_PASSWORD",
        "pem-private-key-block" | "pem-private-key-header" => "PRIVATE_KEY",
        _ => "SECRET_TOKEN",
    }
}

/// The second key of one name gets `_2`, or the next number that is free.
fn numbered(
    name: String,
    counts: &mut HashMap<String, usize>,
    used: &mut HashSet<String>,
) -> String {
    if used.insert(name.clone()) {
        return name;
    }
    // Long names that differ only where the number goes share one count, or each would try all numbers again.
    let stem = &name[..name.len().min(MAX_SECRET_NAME_LEN - 2)];
    let count = counts.entry(stem.to_owned()).or_insert(1);
    loop {
        *count += 1;
        let tail = format!("_{count}");
        let room = name.len().min(MAX_SECRET_NAME_LEN - tail.len());
        let next = format!("{}{tail}", &name[..room]);
        if used.insert(next.clone()) {
            return next;
        }
    }
}

fn run(bytes: &[u8], start: usize, accepts: impl Fn(u8) -> bool) -> usize {
    let rest = &bytes[start..];
    start
        + rest
            .iter()
            .position(|byte| !accepts(*byte))
            .unwrap_or(rest.len())
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_token_byte(byte: u8) -> bool {
    is_word(byte) || byte == b'-'
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

fn is_line_end(byte: u8) -> bool {
    matches!(byte, b'\n' | b'\r')
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "Ab3De5Gh7Jk9Mn2Pq4Rs6Tu8Vw1Xy3Za5Bc7De9Fg2Hi4Jk6";

    /// Rule, name, start of the key and the fewest characters after it.
    const KEYS: &str = "openai-style-key API_KEY sk- 16;github-token GITHUB_TOKEN ghp_ 20;github-pat GITHUB_TOKEN github_pat_ 20;\
        gitlab-token GITLAB_TOKEN glpat- 20;xai-api-key XAI_API_KEY xai- 20;google-api-key GOOGLE_API_KEY AIza 35;\
        google-api-key GOOGLE_API_KEY AQ. 20;google-oauth-token GOOGLE_OAUTH_TOKEN ya29. 20;\
        slack-token SLACK_TOKEN xoxb- 10;goat-mcp-token GOAT_MCP_TOKEN goat_mcp_ 20;\
        goat-public-webhook-token GOAT_WEBHOOK_TOKEN whpub_ 20;aws-access-key AWS_ACCESS_KEY_ID AKIA 16;\
        stripe-key STRIPE_SECRET_KEY sk_live_ 20;huggingface-token HF_TOKEN hf_ 20;npm-token NPM_TOKEN npm_ 20;\
        pypi-token PYPI_TOKEN pypi- 20;groq-api-key GROQ_API_KEY gsk_ 20;perplexity-api-key PERPLEXITY_API_KEY pplx- 20;\
        linear-api-key LINEAR_API_KEY lin_api_ 20;jwt JWT_TOKEN eyJAb3De.Ab3De. 5;\
        goat-share-token GOAT_SHARE_TOKEN g2s1.Ab3De. 1";

    fn keys() -> impl Iterator<Item = (&'static str, &'static str, &'static str, String)> {
        KEYS.split(';').map(|line| {
            let row: Vec<_> = line.split_whitespace().collect();
            let mut body = BODY[..row[3].parse().unwrap()].to_owned();
            if row[2] == "AKIA" {
                body.make_ascii_uppercase();
            }
            (row[0], row[1], row[2], format!("{}{body}", row[2]))
        })
    }

    fn key(start: &str, len: usize) -> String {
        format!("{start}{}", &BODY[..len])
    }

    fn found(text: &str) -> Vec<(&'static str, String, &str)> {
        let hits = scan_composer_secrets(text, false).into_iter();
        hits.map(|hit| (hit.rule_id, hit.suggested_name, &text[hit.utf8]))
            .collect()
    }

    fn replaced(text: &str, unfinished: bool) -> String {
        let hits = scan_composer_secrets(text, unfinished).into_iter().rev();
        hits.fold(text.to_owned(), |mut text, hit| {
            text.replace_range(hit.utf8, &hit.suggested_name);
            text
        })
    }

    #[test]
    fn every_kind_of_key_is_found_whole_and_one_character_less_is_not() {
        for (rule, name, _, key) in keys() {
            for around in ["~", "값은 ~.", "(~)", "Authorization: Bearer ~"] {
                let text = around.replace('~', &key);
                assert_eq!(found(&text), [(rule, name.to_owned(), key.as_str())]);
            }
            assert_eq!(found(&key[..key.len() - 1]), [], "{rule}");
            assert_eq!(found(&format!("x{key}")), [], "{rule}");
        }
        assert_eq!(found(&key("Bearer ", 16))[0].1, "API_TOKEN");
        let hit = &scan_composer_secrets(&key("🐐 가 sk-", 16), false)[0];
        assert_eq!((hit.utf16.clone(), hit.utf8.start), (5..24, 9));
    }

    #[test]
    fn a_variable_gives_its_name_and_a_public_one_hides_nothing() {
        let sk = key("sk-", 20);
        for text in "OPENAI_KEY=~|export OPENAI_KEY = \"~\"|a=1 OPENAI_KEY='~' npm start|OPENAI-KEY=Bearer ~|{\"OPENAI_KEY\": \"~\"}".split('|') {
            let text = text.replace('~', &sk);
            assert_eq!(found(&text), [("openai-style-key", "OPENAI_KEY".into(), sk.as_str())]);
        }
        assert_eq!(
            found("DB_PASSWORD=correct-horse#1 x")[0].2,
            "correct-horse#1"
        );
        for text in "A_TOKEN=\"~\"|A_TOKEN=\"~|a-token='~|{\"privateKey\": \"~|\"my_passphrase\":\n \"~\"|{\\\"x\\\": \"A_TOKEN=\\\"~\\\"\"}".split('|') {
            assert_eq!(found(&text.replace('~', "two words 1&2"))[0].2, "two words 1&2", "{text}");
        }
        let link = format!("https://a.com/?token=abcdef123456&key={sk}");
        assert_eq!(
            found(&link),
            [("openai-style-key", "API_KEY".into(), sk.as_str())]
        );
        let password = format!("postgres://app:{sk}!tail@db.example.com");
        assert_eq!(
            replaced(&password, false),
            "postgres://app:URL_PASSWORD@db.example.com"
        );
        for text in ["VITE_API_KEY=~", "NEXT_PUBLIC_TOKEN=\"~\"", "STORYBOOK_X=~"] {
            assert_eq!(found(&text.replace('~', &sk)), [], "{text}");
        }
        assert_eq!(found(&format!("VITE_A={sk}\nB_KEY={sk}"))[0].1, "B_KEY");
        assert_eq!(found(&format!("VITE_MODE=1 {sk}"))[0].1, "API_KEY");
        assert_eq!(
            found(&format!("{}={sk}", key("ghp_", 20)))[0].1,
            "GITHUB_TOKEN"
        );
        assert_eq!(
            replaced(&format!("{sk} and {sk}1"), false),
            "API_KEY and API_KEY_2"
        );
        for (text, shown) in [
            (
                "API_KEY=~,NEXT_TOKEN=correct-horse1",
                "API_KEY=API_KEY,NEXT_TOKEN=NEXT_TOKEN",
            ),
            (
                "🐐 A_TOKEN=~를 써줘. B_KEY=~.",
                "🐐 A_TOKEN=A_TOKEN를 써줘. B_KEY=B_KEY.",
            ),
            ("A_TOKEN=\"~ and more", "A_TOKEN=\"A_TOKEN and more"),
            ("A_2=~ A=~ A=~", "A_2=A_2 A=A A=A_3"),
            ("A_PASSWORD=sk-Ab3De5!tail 1", "A_PASSWORD=A_PASSWORD 1"),
            ("A_PASSWORD=\"sk-Ab3De5 tail", "A_PASSWORD=\"A_PASSWORD"),
            (
                "A_TOKEN=Bearer Ab3De5Gh7Jk9Mn2Pq를",
                "A_TOKEN=Bearer A_TOKEN를",
            ),
        ] {
            for unfinished in [false, true] {
                assert_eq!(replaced(&text.replace('~', &sk), unfinished), shown);
            }
        }
    }

    #[test]
    fn placeholders_references_and_code_are_no_keys() {
        for text in "API_KEY=<your-api-key>|API_KEY=$OTHER_KEY|API_KEY=[secret:API_KEY]|API_KEY=vault:API_KEY|API_KEY=op://vault/item/field|\
            API_KEY=process.env.KEY|token = getToken()|if token == expected_1|token==expected_1|https://a.com/?token=abcdef123456|\
            https://a.com:8080/x@y|https://a.com/a:b@c|ssh://git@github.com/x|postgres://app:$PASS@db|{\"token\": 3}|\
            {\"apiKey\": \"<your key here>\"}|{\"title\": \"a long title 123\"}|xai-grok-4-fast-reasoning-latest|12:30 회의|Bearer authentication".split('|')
        {
            assert_eq!(found(text), [], "{text}");
        }
        let address = "postgres://app:Ab3De5Gh7@db.example.com/main";
        assert_eq!(
            replaced(address, false),
            "postgres://app:URL_PASSWORD@db.example.com/main"
        );
        let pair = "{\"apiKey\": \"Ab3De5Gh7Jk9\", \"count\": 3}";
        assert_eq!(
            replaced(pair, false),
            "{\"apiKey\": \"apiKey\", \"count\": 3}"
        );
    }

    #[test]
    fn private_keys_are_taken_whole() {
        let line = "A".repeat(64);
        let block = format!(
            "-----BEGIN RSA PRIVATE@KEY-----\nProc-Type: 4,ENCRYPTED\n\n{line}\nshort==\n-----END RSA PRIVATE@KEY-----"
        );
        let cut = format!("-----BEGIN PRIVATE@KEY-----\n{line}\n{line}");
        for (text, shown) in [
            (
                format!("키:\n{block}\n{block}\n끝"),
                "키:\nPRIVATE_KEY\nPRIVATE_KEY_2\n끝",
            ),
            (cut, "PRIVATE_KEY"),
            (
                format!("KEY=\"{}\"", block.replace('\n', "\\n")),
                "KEY=\"KEY\"",
            ),
        ] {
            assert_eq!(replaced(&text.replace('@', " "), false), shown);
        }
    }

    #[test]
    fn a_draft_never_stores_much_of_a_key_that_is_being_typed() {
        for (rule, _, start, key) in keys().filter(|row| row.0 != "goat-share-token") {
            let shown = start
                .find('A')
                .filter(|_| rule == "jwt")
                .unwrap_or(start.len());
            for length in shown + 6..=key.len() {
                let stored = replaced(&format!("메모 {}", &key[..length]), true);
                assert!(
                    !stored.contains(&key[..shown + 6]),
                    "{rule} at {length}: {stored}"
                );
            }
        }
        let address = "postgres://app:hunter2x";
        assert_eq!(replaced(address, true), "postgres://app:URL_PASSWORD");
        for text in "안녕 sk-1|npm_config_registry|hf_transformers|pypi-publish|sk-loading|pypi-server2|ASIA2026|Compare xai-grok-4|\
            xai-grok-4-fast-reasoning|http://localhost:8080|http://localhost:PORT|http://localhost:3000이야|http://localhost:18789.|\
            http://localhost:포트번호예요|https://a.com:443/x|git 0123456789abcdef0123456789abcdef01234567".split('|')
        {
            assert_eq!(replaced(text, true), text);
        }
    }

    #[test]
    fn a_name_holds_no_key_and_no_value() {
        assert!(is_valid_secret_name("OPENAI_API_KEY", Some("A")));
        assert!(!is_valid_secret_name("MY_hunter2_KEY", Some("hunter2")));
        let long = "A".repeat(65);
        for name in [
            &key("ghp_", 20),
            &key("MY_ghp_", 20),
            &BODY[..40],
            "1KEY",
            "A B",
            "키",
            "",
            &long,
        ] {
            assert!(!is_valid_secret_name(name, None), "{name}");
        }
    }

    #[test]
    fn the_shared_fixtures_hide_what_the_rules_hide() {
        let fixtures: serde_json::Value =
            serde_json::from_str(goat2_secret_redaction::FIXTURES_JSON).unwrap();
        let mut hits = 0;
        for fixture in fixtures["texts"].as_array().unwrap() {
            let whole = std::slice::from_ref(&fixture["input"]);
            let parts = fixture["inputParts"]
                .as_array()
                .map_or(whole, Vec::as_slice);
            let text: String = parts.iter().map(|part| part.as_str().unwrap()).collect();
            let ours = scan_composer_secrets(&text, false);
            for rule in find_secret_matches(&text, &[]) {
                hits += 1;
                let hides =
                    |hit: &ComposerSecret| hit.utf8.start <= rule.start && hit.utf8.end >= rule.end;
                assert!(
                    ours.iter().any(hides) || text.contains("VITE_"),
                    "{}: {text}",
                    rule.rule_id
                );
            }
        }
        assert!(hits > 20);
    }

    #[test]
    fn time_grows_with_the_text_only() {
        for part in "sk-a |sk-aaaaaaaaaaaaaaa|eyJaaaaa.|eyJabcde.a.|-----BEGIN PRIVATE@KEY-----\nAAAA\n|a=|token=|token=a1b2c3d4,|API_KEY = |Bearer |xoxb-|\
            ya29.a.|a://a:|\"token\":\"a|https://|g2s1.|[secret:a|vault:a|A1b2C3d4E5f6 |[a](goat-context://v1/secret| (saved in `".split('|')
        {
            let part = part.replace('@', " ");
            let time = |size: usize| {
                let text = part.repeat(size / part.len());
                let run = |_| {
                    let start = std::time::Instant::now();
                    scan_composer_secrets(&text, true);
                    super::super::read_secret_references(&text);
                    start.elapsed()
                };
                (0..3).map(run).min().unwrap()
            };
            // 8 times the text. A rescan would take 64 times as long. The rest is room for a busy machine.
            let (small, large) = (time(8 * 1024), time(64 * 1024));
            let room = small.max(std::time::Duration::from_millis(1)) * 32;
            assert!(large < room, "{part}: {small:?} {large:?}");
        }
    }
}
