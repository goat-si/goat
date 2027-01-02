//! Topic routing and topic pages: fact keys, site pages, topic sections, consolidation and
//! rendering.

use super::*;

/// Fact key derived from a claim's subject (Unicode-safe, so Korean subjects keep distinct keys);
/// an empty or symbol-only subject falls back to a deterministic hash of the claim text so
/// unrelated non-ASCII facts can never collapse onto `fact:---` or `fact:default`.
pub(super) fn fact_key_for_subject(subject: &str, text: &str) -> String {
    let trimmed = subject.trim();
    if trimmed.is_empty() {
        return format!("h-{}", &sha256_str_hex(text)[..12]);
    }
    let slug = sanitize_label_slug(trimmed);
    if slug.is_empty()
        || slug.chars().all(|c| c == '-')
        || (slug == "default" && !trimmed.eq_ignore_ascii_case("default"))
    {
        format!("h-{}", &sha256_str_hex(text)[..12])
    } else {
        slug
    }
}

/// Recompute legacy automatic keys from claim text because [sanitize_slug] replaced Hangul
/// syllables with dashes, conflating unrelated facts. Match handwritten keys exactly.
pub(super) fn claim_has_key(existing: &TopicClaim, key: &str) -> bool {
    if existing.key == key {
        return true;
    }
    let subject = extract_subject(&existing.text);
    if subject.trim().is_empty() {
        return false;
    }
    let legacy = sanitize_slug(&subject);
    let auto_legacy = existing.key == legacy || existing.key == sanitize_comment_token(&legacy);
    auto_legacy && fact_key_for_subject(&subject, &existing.text) == key
}

/// Returns `true` when `host` is a real public DNS hostname suitable for a `sites/<host>.md`
/// page, rejecting single-label names/prose slugs (`localhost`, `owner-request-kst-tomorrow`),
/// local/LAN/internal domains, wildcard IP-DNS/relay/tunnel domains (`sslip.io`, `nip.io`,
/// `trycloudflare.com`, `ngrok*`, `ts.net`), and IPv4-encoded leftmost labels (`158-180-76-7.*`).
pub(crate) fn is_allowed_site_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h.len() > 253 || !h.contains('.') {
        return false;
    }
    let labels: Vec<&str> = h.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return false;
        }
    }
    let tld = labels[labels.len() - 1];
    let valid_tld = (tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_lowercase()))
        || (tld.starts_with("xn--") && tld.len() >= 5);
    if !valid_tld {
        return false;
    }
    const DENIED_SUFFIXES: &[&str] = &[
        "localhost",
        "local",
        "internal",
        "lan",
        "arpa",
        "localdomain",
        "invalid",
        "sslip.io",
        "nip.io",
        "xip.io",
        "lvh.me",
        "localtest.me",
        "trycloudflare.com",
        "ngrok.io",
        "ngrok-free.app",
        "ngrok-free.dev",
        "loca.lt",
        "ts.net",
        "tailscale.net",
    ];
    if DENIED_SUFFIXES
        .iter()
        .any(|sfx| h == *sfx || h.ends_with(&format!(".{sfx}")))
    {
        return false;
    }
    if is_ipv4_dash_label(labels[0]) {
        return false;
    }
    true
}

fn is_ipv4_dash_label(label: &str) -> bool {
    let trimmed = label.strip_prefix("ip-").unwrap_or(label);
    let parts: Vec<&str> = trimmed.split('-').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok())
}

/// Normalized hostname of the first parseable `http(s)://` URL in `text` (lowercase, `www.`
/// dropped, port dropped, IDNA as punycode). IP-address, loopback/internal, relay/tunnel, and
/// unparsable URLs return `None`.
pub(super) fn first_url_host(text: &str) -> Option<String> {
    // Byte offsets come from `text` itself: Unicode lowercasing can change byte lengths (`İ`), so a
    // lowercased copy's offsets must never index the original.
    let mut search_from = 0;
    while let Some(start) = find_ascii_ci(text, "http", search_from) {
        let tail = &text[start..];
        search_from = start + "http".len();
        let scheme_len = if starts_with_ascii_ci(tail, "https://") {
            "https://".len()
        } else if starts_with_ascii_ci(tail, "http://") {
            "http://".len()
        } else {
            continue;
        };
        if tail.len() == scheme_len {
            continue;
        }
        let end = tail
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`' | ')' | ']' | '}')
            })
            .unwrap_or(tail.len());
        let candidate = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if let Ok(url) = url::Url::parse(candidate)
            && matches!(url.scheme(), "http" | "https")
            && let Some(domain) = url.domain()
        {
            let host = domain.trim_end_matches('.').to_ascii_lowercase();
            let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
            if is_allowed_site_host(&host) {
                return Some(host);
            }
        }
    }
    None
}

/// Byte offset of the first ASCII-case-insensitive match of ASCII `needle` in `hay` at or after
/// `from` (always a char boundary: the match starts with an ASCII byte).
pub(super) fn find_ascii_ci(hay: &str, needle: &str, from: usize) -> Option<usize> {
    let bytes = hay.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || from >= bytes.len() || bytes.len() < n.len() {
        return None;
    }
    (from..=bytes.len().saturating_sub(n.len()))
        .find(|&i| bytes[i..i + n.len()].eq_ignore_ascii_case(n))
}

pub(super) fn starts_with_ascii_ci(hay: &str, prefix: &str) -> bool {
    hay.as_bytes()
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix.as_bytes()))
}

/// `sites/<host>.md` for a hostname: the host itself when it is a valid page slug, else its
/// Unicode-safe slug.
pub(super) fn site_page_for_host(host: &str) -> String {
    let slug = if goat2_memory::paths::validate_slug(host, host).is_ok() {
        host.to_owned()
    } else {
        sanitize_label_slug(host)
    };
    format!("sites/{slug}.md")
}

/// Prefer project pages, then sites by hostname. Keep an existing subject-based site for URL or
/// portal updates to avoid splitting history. Otherwise reuse an existing fact page before
/// taxonomy, domain and inbox routing.
pub(super) fn topic_path_for_episodic(
    entry: &CollectedEpisodicEntry,
    page_exists: &dyn Fn(&str) -> bool,
    facts: &ConceptFactIndex,
) -> String {
    if let Some(ref pk) = entry.project_key {
        let slug = sanitize_slug(pk);
        if !slug.is_empty() {
            return format!("projects/{slug}.md");
        }
    }
    // Compatibility exception: preserve routing to pre-existing legacy `sites/<slug>.md` pages.
    if let Some(first) = entry.bullets.first() {
        let lower = first.to_lowercase();
        if lower.contains("https://") || lower.contains("http://") || lower.contains("portal") {
            let legacy = format!("sites/{}.md", sanitize_slug(&extract_subject(first)));
            if page_exists(&legacy) {
                return legacy;
            }
        }
    }
    if let Some(host) = entry.bullets.iter().find_map(|b| first_url_host(b)) {
        return site_page_for_host(&host);
    }
    // A fact already on a concept page (legacy `concepts/general.md` included) returns there so a
    // correction supersedes it in place; otherwise the entry's domain, or the inbox.
    if let Some(page) = entry.bullets.iter().find_map(|b| facts.page_for_bullet(b)) {
        return page.to_owned();
    }
    // Require consensus so one incidental mention cannot redirect a multi-bullet entry.
    if let Some(path) = consensus_taxonomy_path(&entry.bullets, &facts.taxonomy) {
        return path;
    }
    topic_routing::concept_page_for_bullets(&entry.bullets)
}

fn consensus_taxonomy_path(
    bullets: &[String],
    taxonomy: &goat2_memory::taxonomy::TaxonomyIndex,
) -> Option<String> {
    let mut counts: BTreeMap<String, (usize, usize, goat2_memory::taxonomy::TaxonomyCategory)> =
        BTreeMap::new();
    for (idx, b) in bullets.iter().enumerate() {
        let Some(route) = goat2_memory::taxonomy::classify(b, taxonomy) else {
            continue;
        };
        counts
            .entry(route.path)
            .and_modify(|(count, _, _)| *count += 1)
            .or_insert((1, idx, route.category));
    }
    let (best_path, (best_count, _, best_cat)) = counts
        .into_iter()
        .max_by(|(_, (ca, ia, _)), (_, (cb, ib, _))| ca.cmp(cb).then_with(|| ib.cmp(ia)))?;
    // A lone incidental entity match inside a 3+ bullet entry must not hijack the whole entry.
    if best_cat == goat2_memory::taxonomy::TaxonomyCategory::Entity
        && bullets.len() >= 3
        && best_count == 1
    {
        return None;
    }
    Some(best_path)
}

/// [topic_path_for_episodic]'s `page_exists` for the live store: a regular file at the logical
/// path under the memory root (symlinks refused).
pub(super) fn memory_page_exists(service: &MemoryService) -> impl Fn(&str) -> bool + '_ {
    move |rel: &str| {
        resolve_no_symlinks(service.memory_root(), Path::new(rel)).is_ok_and(|p| p.is_file())
    }
}

/// Returns `true` when `needle` appears in `hay` starting on a token boundary (not mid-word, so
/// `"저는 "` never matches inside `"브라우저는 "`, `"내 "` never matches inside `"안내 "`, and
/// `"my "` never matches inside `"economy "`).
fn contains_token_start_marker(hay: &str, needle: &str) -> bool {
    let mut from = 0usize;
    while let Some(rel) = hay[from..].find(needle) {
        let start = from + rel;
        let left_ok = hay[..start]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_alphanumeric());
        if left_ok {
            return true;
        }
        let step = hay[start..].chars().next().map_or(1, char::len_utf8);
        from = start + step;
    }
    false
}

/// Rejects assistant self-narration, colloquial vocatives/profanity, raw agent-prohibition
/// commands, ultra-short fragments, and long raw chat dumps from being promoted into `USER.md`.
pub(super) fn is_unsuitable_for_user_l1(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || is_low_signal_markdown_fragment(trimmed) {
        return true;
    }
    // Reject overly long unrefined raw chat transcripts (USER.md prompt slot is only 2,000 chars).
    if trimmed.chars().count() > 220 {
        return true;
    }
    // Reject ultra-short fragments and bare list numbers like `2.` or `1)`.
    let substantive_chars = trimmed
        .chars()
        .filter(|c| c.is_alphanumeric() || is_cjk_char(*c))
        .count();
    if substantive_chars < 5
        || trimmed
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | ')' | '-' | ' '))
    {
        return true;
    }
    let lower: String = trimmed.nfc().collect::<String>().to_lowercase();
    // Assistant-voiced execution/status narration must never enter USER.md.
    const ASSISTANT_NARRATION: &[&str] = &[
        "정리했습니다",
        "멈췄습니다",
        "멈췄고",
        "완료했습니다",
        "수정했습니다",
        "추가했습니다",
        "확인했습니다",
        "적용했습니다",
        "삭제했습니다",
        "진행했습니다",
        "구현했습니다",
        "실행했습니다",
        "테스트했습니다",
        "커밋했습니다",
        "푸시했습니다",
        "대신하지 않고",
        "이 턴에 쓸 수 없",
        "i cleaned up",
        "i stopped here",
        "i have updated",
        "i have fixed",
        "i ran the",
    ];
    if ASSISTANT_NARRATION.iter().any(|p| lower.contains(p)) {
        return true;
    }
    // Colloquial chat vocatives / jamo slang / profanity belong in chat, never in L1.
    const RAW_CHAT_OR_PROFANITY: &[&str] = &[
        "야 ", "야,", "ㅇㅇ", "ㅇㅋ", "ㅋㅋ", "ㅎㅎ", "ㄴㄴ", "ㄱㄱ", "ㄷㄷ", "ㅠㅠ", "ㅜㅜ",
        "ㅅㄱ", "씨발", "시발", "병신", "좆", "개새", "fuck", "wtf",
    ];
    if RAW_CHAT_OR_PROFANITY
        .iter()
        .any(|p| contains_token_start_marker(&lower, p))
    {
        return true;
    }
    // Agent-directed coding prohibitions (e.g. `구현은 절대 ... 하지말고`) are operating rules, not
    // user profile facts.
    if (lower.contains("하지말고") || lower.contains("하지 마"))
        && (lower.contains("구현은") || lower.contains("절대"))
    {
        return true;
    }
    false
}

/// Returns `true` when `text` starts with a numbered-list item prefix (`1. `, `2. `, `3) `)
/// typical of assistant progress-report bullets rather than standalone L1 operating rules.
fn has_numbered_list_prefix(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && digits < 3 && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits == 0 || digits >= bytes.len() {
        return false;
    }
    matches!(bytes[digits], b'.' | b')')
        && bytes
            .get(digits + 1)
            .is_some_and(|b| b.is_ascii_whitespace())
}

/// Returns `true` when `text` contains broken/unbalanced Markdown bold (`**`) outside backtick
/// code spans and outside path globs (`/**`, `**/`), e.g. `3. goat2-host-core** 분할은...`.
fn has_unbalanced_markdown_bold(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut in_code = false;
    let mut bold_markers = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code && i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            let prev = i.checked_sub(1).map(|idx| chars[idx]);
            let next = chars.get(i + 2).copied();
            let is_glob = prev == Some('/') || next == Some('/') || next == Some('.');
            if !is_glob {
                bold_markers += 1;
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    bold_markers % 2 == 1
}

/// Returns `true` when `text` is unsuitable for L1 `MEMORY.md` promotion: numbered progress-report
/// fragments, broken/unbalanced markdown emphasis, assistant status narration, or raw colloquial
/// chat / task-dispatch chatter (without falsely rejecting genuine engineering rules or globs).
pub(super) fn is_unsuitable_for_rules_l1(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty()
        || has_numbered_list_prefix(trimmed)
        || has_unbalanced_markdown_bold(trimmed)
    {
        return true;
    }
    let lower: String = trimmed.nfc().collect::<String>().to_lowercase();

    // Assistant progress reports & task-status fragments never belong in global MEMORY.md rules.
    const PROGRESS_AND_NARRATION: &[&str] = &[
        "방향 결정 대기",
        "대기 후 착수",
        "진행했습니다",
        "구현했습니다",
        "실행했습니다",
        "테스트했습니다",
        "커밋했습니다",
        "푸시했습니다",
        "확인했습니다",
        "완료했습니다",
        "완료되었습니다",
        "수정했습니다",
        "정리했습니다",
        "대신하지 않고",
        "이 턴에 쓸 수 없",
        "i cleaned up",
        "i stopped here",
        "i have updated",
        "i have fixed",
        "i ran the",
        "pending direction decision",
        "all tests pass",
    ];
    if PROGRESS_AND_NARRATION.iter().any(|p| lower.contains(p)) {
        return true;
    }

    // Raw colloquial Korean chat jamo, profanity, or ephemeral batch-dispatch chatter
    // (e.g. `ㅇㅇ 그동안 원격 안티그래비티는 무제한 파견해라 앞으로 남은것들`).
    const CHAT_JAMO_OR_PROFANITY: &[&str] = &[
        "ㅇㅇ", "ㅇㅋ", "ㅋㅋ", "ㅎㅎ", "ㄴㄴ", "ㄱㄱ", "ㄷㄷ", "ㅠㅠ", "ㅜㅜ", "ㅅㄱ", "야 ",
        "야,", "씨발", "시발", "병신", "좆", "개새", "fuck", "wtf",
    ];
    if CHAT_JAMO_OR_PROFANITY
        .iter()
        .any(|p| contains_token_start_marker(&lower, p))
    {
        return true;
    }
    const EPHEMERAL_DISPATCH_CHATTER: &[&str] = &["파견해라", "남은것들", "남은 것들"];
    if EPHEMERAL_DISPATCH_CHATTER.iter().any(|p| lower.contains(p)) {
        return true;
    }
    false
}

pub(super) fn is_user_profile_fact(text: &str) -> bool {
    let decoded = decode_safe_html_entities(text);
    if is_low_signal_markdown_fragment(&decoded)
        || is_ephemeral_session_imperative(&decoded)
        || is_unsuitable_for_user_l1(&decoded)
        || has_numbered_list_prefix(decoded.trim())
    {
        return false;
    }
    let lower = decoded.nfc().collect::<String>().to_lowercase();
    const BOUNDARY_MARKERS: &[&str] = &[
        "i prefer",
        "i use ",
        "i am ",
        "i'm ",
        "my ",
        "user prefers",
        "내 ",
        "나는 ",
        "저는 ",
    ];
    lower.contains("선호")
        || BOUNDARY_MARKERS
            .iter()
            .any(|m| contains_token_start_marker(&lower, m))
}

pub(super) fn is_operating_rule_fact(text: &str) -> bool {
    let decoded = decode_safe_html_entities(text);
    !is_low_signal_markdown_fragment(&decoded)
        && !is_ephemeral_session_imperative(&decoded)
        && !is_unsuitable_for_rules_l1(&decoded)
        && has_durable_signal(&decoded)
}

#[derive(Debug, Clone)]
pub(super) enum CurrentItem {
    Claim(TopicClaim),
    RawLine(String),
}

pub(super) fn parse_topic_sections(content: &str) -> ParsedTopicSections {
    let mut parsed = ParsedTopicSections::default();
    let lines: Vec<&str> = content.lines().collect();
    let mut i = 0usize;

    if lines.first().is_some_and(|l| l.trim() == "---") {
        let mut end = None;
        for (idx, line) in lines.iter().enumerate().skip(1) {
            if line.trim() == "---" || line.trim() == "..." {
                end = Some(idx);
                break;
            }
        }
        if let Some(end_idx) = end {
            parsed.frontmatter = lines[..=end_idx].iter().map(|s| (*s).to_owned()).collect();
            i = end_idx + 1;
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Sec {
        Preamble,
        Current,
        Extra,
        History,
    }
    let mut sec = Sec::Preamble;
    let mut in_current_subsection = false;
    let mut pending_comment: Option<String> = None;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        let is_h2 = trimmed.starts_with("## ") && !trimmed.starts_with("###");
        if is_h2 {
            if let Some(dangling) = pending_comment.take() {
                parsed.current_items.push(CurrentItem::RawLine(dangling));
            }
            if trimmed == "## Current" {
                sec = Sec::Current;
                in_current_subsection = false;
            } else if trimmed == "## History" {
                sec = Sec::History;
            } else {
                sec = Sec::Extra;
                parsed.extra_sections.push(vec![line.to_owned()]);
            }
            i += 1;
            continue;
        }

        match sec {
            Sec::Preamble => {
                parsed.preamble.push(line.to_owned());
            }
            Sec::Current => {
                if trimmed.starts_with("###") {
                    if let Some(dangling) = pending_comment.take() {
                        parsed.current_items.push(CurrentItem::RawLine(dangling));
                    }
                    in_current_subsection = true;
                    parsed
                        .current_items
                        .push(CurrentItem::RawLine(line.to_owned()));
                } else if in_current_subsection {
                    parsed
                        .current_items
                        .push(CurrentItem::RawLine(line.to_owned()));
                } else if trimmed.starts_with("<!-- fact:") && trimmed.ends_with("-->") {
                    if let Some(prev) = pending_comment.replace(line.to_owned()) {
                        parsed.current_items.push(CurrentItem::RawLine(prev));
                    }
                } else if is_bullet_line(line) {
                    let text = strip_bullet_prefix(trimmed).to_owned();
                    let raw_comment = pending_comment.take();
                    let (key, observed, provenance) =
                        parse_fact_comment(raw_comment.as_deref(), &text);
                    let claim = TopicClaim {
                        key,
                        observed,
                        provenance,
                        text,
                        raw_comment,
                        raw_bullet: Some(line.to_owned()),
                    };
                    parsed.current_claims.push(claim.clone());
                    parsed.current_items.push(CurrentItem::Claim(claim));
                } else {
                    if let Some(dangling) = pending_comment.take() {
                        parsed.current_items.push(CurrentItem::RawLine(dangling));
                    }
                    parsed
                        .current_items
                        .push(CurrentItem::RawLine(line.to_owned()));
                }
            }
            Sec::Extra => {
                if let Some(sec_lines) = parsed.extra_sections.last_mut() {
                    sec_lines.push(line.to_owned());
                }
            }
            Sec::History => {
                if !trimmed.is_empty() {
                    parsed.history_lines.push(line.to_owned());
                }
            }
        }
        i += 1;
    }

    if let Some(dangling) = pending_comment.take() {
        parsed.current_items.push(CurrentItem::RawLine(dangling));
    }

    // Trim leading/trailing blank lines on preamble and extra sections for clean spacing.
    while parsed.preamble.first().is_some_and(|l| l.trim().is_empty()) {
        parsed.preamble.remove(0);
    }
    while parsed.preamble.last().is_some_and(|l| l.trim().is_empty()) {
        parsed.preamble.pop();
    }
    for sec_lines in &mut parsed.extra_sections {
        while sec_lines.last().is_some_and(|l| l.trim().is_empty()) {
            sec_lines.pop();
        }
    }
    while matches!(parsed.current_items.last(), Some(CurrentItem::RawLine(l)) if l.trim().is_empty())
    {
        parsed.current_items.pop();
    }

    parsed
}

pub(super) fn parse_fact_comment(
    comment: Option<&str>,
    fallback_text: &str,
) -> (String, String, String) {
    let mut key = String::new();
    let mut observed = String::new();
    let mut provenance = "user".to_owned();
    if let Some(c) = comment {
        let inner = c.trim_start_matches("<!--").trim_end_matches("-->").trim();
        for tok in inner.split_whitespace() {
            if let Some(v) = tok.strip_prefix("fact:") {
                key = v.to_owned();
            } else if let Some(v) = tok.strip_prefix("observed:") {
                observed = v.to_owned();
            } else if let Some(v) = tok.strip_prefix("src:") {
                provenance = v.to_owned();
            }
        }
    }
    if key.is_empty() || key.chars().all(|c| c == '-') {
        key = fact_key_for_subject(&extract_subject(fallback_text), fallback_text);
    }
    (key, observed, provenance)
}

pub(super) fn consolidate_topic_page(
    path: &str,
    base_content: &str,
    entries: &[CollectedEpisodicEntry],
    today: &str,
    tombstones: &[ForgetTombstone],
) -> (String, u32, u32, BTreeSet<String>, u32) {
    let mut parsed = parse_topic_sections(base_content);
    let max_contradictions = contradiction_limit(parsed.current_items.iter().filter(|i| matches!(i, CurrentItem::Claim(_) | CurrentItem::RawLine(_) if match i { CurrentItem::Claim(_) => true, CurrentItem::RawLine(l) => is_bullet_line(l) })).count());
    let mut deferred_ids = BTreeSet::new();
    let mut deferred_count: u32 = 0;
    let mut facts_added: u32 = 0;
    let mut facts_moved: u32 = 0;

    for entry in entries {
        for raw_bullet in &entry.bullets {
            let clean = neutralize_memory_tags(raw_bullet.trim());
            if clean.is_empty()
                || is_low_signal_markdown_fragment(&clean)
                || scan_for_secrets_and_pii(&clean).is_err()
            {
                continue;
            }
            if tombstones
                .iter()
                .any(|t| t.matches_item(Some(path), None, None, &clean))
            {
                continue;
            }
            let norm = normalize_for_dedup(&clean);
            let already_present = parsed.current_items.iter().any(|item| match item {
                CurrentItem::Claim(c) => normalize_for_dedup(&c.text) == norm,
                CurrentItem::RawLine(l) => {
                    is_bullet_line(l) && normalize_for_dedup(strip_bullet_prefix(l.trim())) == norm
                }
            });
            if already_present {
                continue;
            }

            let subject = extract_subject(&clean);
            let key = fact_key_for_subject(&subject, &clean);
            let is_corr = detect_correction(&clean);

            // Check if an existing `## Current` claim has the same key (or same subject on a
            // correction) -> move old claim into `## History` with `superseded:<today>`!
            let supersede_idx = parsed.current_items.iter().position(|item| match item {
                CurrentItem::Claim(existing) => {
                    claim_has_key(existing, &key)
                        || (is_corr
                            && !subject.is_empty()
                            && extract_subject(&existing.text) == subject)
                }
                CurrentItem::RawLine(_) => false,
            });

            if supersede_idx.is_some() && facts_moved as usize >= max_contradictions {
                deferred_ids.insert(entry.entry_id.clone());
                deferred_count = deferred_count.saturating_add(1);
                continue;
            }
            if let Some(idx) = supersede_idx
                && let CurrentItem::Claim(old) = parsed.current_items.remove(idx)
            {
                if let Some(remainder) = supersede_remainder(&old.text, &subject) {
                    let mut remaining_claim = old.clone();
                    remaining_claim.key =
                        fact_key_for_subject(&extract_subject(&remainder), &remainder);
                    remaining_claim.text = remainder;
                    remaining_claim.raw_comment = None;
                    remaining_claim.raw_bullet = None;
                    parsed
                        .current_items
                        .insert(idx, CurrentItem::Claim(remaining_claim));
                }
                let old_obs = if old.observed.is_empty() {
                    today.to_owned()
                } else {
                    old.observed.clone()
                };
                parsed.history_lines.push(format!(
                    "<!-- fact:{} observed:{} superseded:{} src:{} -->",
                    sanitize_comment_token(&old.key),
                    sanitize_comment_token(&old_obs),
                    sanitize_comment_token(today),
                    sanitize_comment_token(&old.provenance),
                ));
                parsed
                    .history_lines
                    .push(format!("- [{old_obs}] {}", old.text));
                facts_moved = facts_moved.saturating_add(1);
            }

            let new_claim = CurrentItem::Claim(TopicClaim {
                key,
                observed: entry.observed_date.clone(),
                provenance: entry.provenance.as_tag(),
                text: clean,
                raw_comment: None,
                raw_bullet: None,
            });
            // Insert new top-level `## Current` claim BEFORE any `### ` sub-heading so
            // hand-written sub-sections stay intact in their original position.
            if let Some(sub_pos) = parsed.current_items.iter().position(
                |item| matches!(item, CurrentItem::RawLine(l) if l.trim().starts_with("###")),
            ) {
                let mut insert_at = sub_pos;
                while insert_at > 0
                    && matches!(parsed.current_items[insert_at - 1], CurrentItem::RawLine(ref l) if l.trim().is_empty())
                {
                    insert_at -= 1;
                }
                parsed.current_items.insert(insert_at, new_claim);
            } else {
                parsed.current_items.push(new_claim);
            }
            facts_added = facts_added.saturating_add(1);
        }
    }

    if facts_added == 0 && facts_moved == 0 {
        return (base_content.to_owned(), 0, 0, deferred_ids, deferred_count);
    }

    (
        render_topic_page(path, &parsed, today),
        facts_added,
        facts_moved,
        deferred_ids,
        deferred_count,
    )
}

/// Renders one `## Current` item (a claim keeps its original comment and bullet lines).
pub(super) fn render_current_item(out: &mut String, item: &CurrentItem, today: &str) {
    match item {
        CurrentItem::RawLine(line) => {
            out.push_str(line);
            out.push('\n');
        }
        CurrentItem::Claim(claim) => {
            if let Some(ref raw_bullet) = claim.raw_bullet {
                if let Some(ref raw_comment) = claim.raw_comment {
                    out.push_str(raw_comment);
                    out.push('\n');
                }
                out.push_str(raw_bullet);
                out.push('\n');
            } else {
                let obs = if claim.observed.is_empty() {
                    today
                } else {
                    &claim.observed
                };
                out.push_str(&format!(
                    "<!-- fact:{} observed:{} src:{} -->\n- {}\n",
                    sanitize_comment_token(&claim.key),
                    sanitize_comment_token(obs),
                    sanitize_comment_token(&claim.provenance),
                    claim.text
                ));
            }
        }
    }
}

/// Renders a topic page from its sections; a page without frontmatter gets a generated one.
/// Frontmatter `kind` of a page dreaming creates: the folder for v2 folders; for Memory v3 taxonomy
/// folders the singular kind, and for `entities/` the classifier's entity kind of the first fact.
fn new_page_kind(path: &str, parsed: &ParsedTopicSections) -> String {
    let dir = path.split('/').next().unwrap_or("concept");
    match goat2_memory::taxonomy::TaxonomyCategory::from_dir(dir) {
        Some(goat2_memory::taxonomy::TaxonomyCategory::Entity) => parsed
            .current_items
            .iter()
            .find_map(|item| {
                let text = match item {
                    CurrentItem::Claim(c) => c.text.as_str(),
                    CurrentItem::RawLine(l) => l.trim().trim_start_matches("- "),
                };
                goat2_memory::taxonomy::classify(
                    text,
                    &goat2_memory::taxonomy::TaxonomyIndex::default(),
                )
                .and_then(|r| r.entity_kind)
            })
            .unwrap_or_else(|| "entity".to_owned()),
        Some(goat2_memory::taxonomy::TaxonomyCategory::Work) => "work".to_owned(),
        Some(goat2_memory::taxonomy::TaxonomyCategory::Playbook) => "playbook".to_owned(),
        Some(goat2_memory::taxonomy::TaxonomyCategory::Task) => "tasks".to_owned(),
        None => dir.to_owned(),
    }
}

pub(super) fn render_topic_page(path: &str, parsed: &ParsedTopicSections, today: &str) -> String {
    let mut out = String::new();
    if parsed.frontmatter.is_empty() {
        let title = path
            .rsplit('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".md");
        let kind = new_page_kind(path, parsed);
        let page_id = crate::memory::extract::generate_entry_id(Utc::now());
        out.push_str(&format!(
            "---\nid: {page_id}\nkind: {kind}\ntitle: {title}\nupdated: {today}T00:00:00Z\nprovenance: user\n---\n\n"
        ));
    } else {
        for line in &parsed.frontmatter {
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
    }

    for line in &parsed.preamble {
        out.push_str(line);
        out.push('\n');
    }
    if !parsed.preamble.is_empty() {
        out.push('\n');
    }

    out.push_str("## Current\n");
    for item in &parsed.current_items {
        render_current_item(&mut out, item, today);
    }

    for sec_lines in &parsed.extra_sections {
        out.push('\n');
        for line in sec_lines {
            out.push_str(line);
            out.push('\n');
        }
    }

    if !parsed.history_lines.is_empty() {
        out.push_str("\n## History\n");
        for hline in &parsed.history_lines {
            out.push_str(hline);
            out.push('\n');
        }
    }

    out
}
