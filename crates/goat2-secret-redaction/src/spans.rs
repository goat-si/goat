use crate::cards::{collect_card_spans_in_slice, collect_exposed_card_at_start};
use crate::rules::{
    CompiledRule, RULES, TextRule, decode_json_ascii, decode_percent_ascii,
    is_authorization_header, split_auth_scheme, trim_ascii_spaces,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MarkerFormat {
    pub(crate) prefix: Vec<u8>,
    pub(crate) suffix: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RedactSpan {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) priority: usize,
    pub(crate) format: Option<MarkerFormat>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Binary-search check: whether `[start, end)` is completely contained within any sorted disjoint
/// PEM block in `pem_blocks`.
pub(crate) fn pem_block_containing(pem_blocks: &[ByteRange], start: usize, end: usize) -> bool {
    if pem_blocks.is_empty() {
        return false;
    }
    let idx = pem_blocks.partition_point(|block| block.end <= start);
    pem_blocks
        .get(idx)
        .is_some_and(|block| block.start <= start && end <= block.end)
}

/// Partitions `[0, text_len)` into sorted non-empty segments outside `pem_blocks`.
pub(crate) fn non_pem_segments(text_len: usize, pem_blocks: &[ByteRange]) -> Vec<ByteRange> {
    if pem_blocks.is_empty() {
        return if text_len == 0 {
            Vec::new()
        } else {
            vec![ByteRange {
                start: 0,
                end: text_len,
            }]
        };
    }
    let mut segments = Vec::with_capacity(pem_blocks.len() + 1);
    let mut cursor = 0;
    for block in pem_blocks {
        if cursor < block.start {
            segments.push(ByteRange {
                start: cursor,
                end: block.start,
            });
        }
        cursor = cursor.max(block.end);
    }
    if cursor < text_len {
        segments.push(ByteRange {
            start: cursor,
            end: text_len,
        });
    }
    segments
}

/// Sorts candidate spans by `(start ASC, priority ASC, end DESC)` and union-merges overlapping
/// spans in a single linear pass. Adjacent non-overlapping spans (`next.start == last.end`) remain
/// separate so back-to-back secrets emit distinct markers.
pub(crate) fn merge_spans(mut spans: Vec<RedactSpan>) -> Vec<RedactSpan> {
    if spans.len() <= 1 {
        return spans;
    }
    spans.sort_unstable_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then_with(|| a.priority.cmp(&b.priority))
            .then_with(|| b.end.cmp(&a.end))
    });
    let mut merged: Vec<RedactSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(last) = merged.last_mut() {
            if last.start < last.end && span.start < last.end {
                if span.end > last.end {
                    last.end = span.end;
                }
                if last.format.is_none() && span.start == last.start {
                    last.format = span.format;
                }
                continue;
            }
            if last.start == last.end && span.start == last.start {
                last.end = span.end;
                if last.format.is_none() {
                    last.format = span.format;
                }
                continue;
            }
        }
        merged.push(span);
    }
    merged
}

#[derive(Clone, Copy)]
struct ScanOptions<'a> {
    replacement: &'a [u8],
    preserve_auth_scheme: bool,
}

fn build_credential_span(
    slice: &[u8],
    base_offset: usize,
    compiled: &CompiledRule,
    caps: &regex::bytes::Captures<'_>,
    priority: usize,
    opts: ScanOptions<'_>,
) -> Option<RedactSpan> {
    let (id, keep, redact_group, separator, wrap, auth_header) = match &compiled.rule {
        TextRule::Regex {
            id,
            keep,
            redact_group,
            separator,
            wrap,
            ..
        } => (
            id.as_str(),
            keep,
            *redact_group,
            separator.as_bytes(),
            wrap.as_bytes(),
            opts.preserve_auth_scheme && id == "header-line",
        ),
        TextRule::Named { id, keep, wrap, .. } => {
            (id.as_str(), keep, None, &b""[..], wrap.as_bytes(), false)
        }
        TextRule::Luhn { .. } => return None,
    };

    let whole = caps.get(0)?;
    let whole_end = whole.end();
    if compiled
        .not_followed_by
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(&slice[whole_end..]))
    {
        return None;
    }
    if compiled
        .followed_by
        .as_ref()
        .is_some_and(|pattern| !pattern.is_match(&slice[whole_end..]))
    {
        return None;
    }
    if let TextRule::Named {
        name_group,
        decode_name,
        ..
    } = &compiled.rule
    {
        let raw = caps.get(*name_group).map_or(&b""[..], |m| m.as_bytes());
        let name = match decode_name.as_deref() {
            Some("percent-ascii") => decode_percent_ascii(raw),
            Some("json-ascii") => decode_json_ascii(raw),
            _ => raw.to_vec(),
        };
        if !RULES.secret_name.is_match(&name) {
            return None;
        }
    }

    // The keep captures cover the contiguous prefix of the match.
    let start = whole.start()
        + keep
            .iter()
            .filter_map(|&g| caps.get(g))
            .map(|m| m.len())
            .sum::<usize>();
    let end = match redact_group {
        Some(group) => start + caps.get(group)?.len(),
        None => whole_end,
    };
    let value = &slice[start..end];
    if matches!(id, "query-secret-param" | "secret-assignment")
        && (value == opts.replacement || value.eq_ignore_ascii_case(b"%5BREDACTED%5D"))
    {
        return None;
    }
    if matches!(
        id,
        "url-userinfo"
            | "secret-assignment-json-escaped-double"
            | "secret-assignment-json-escaped-unclosed"
            | "secret-assignment-quoted-double"
            | "secret-assignment-unclosed-double"
            | "secret-assignment-quoted-single"
            | "secret-assignment-unclosed-single"
    ) && value == opts.replacement
    {
        return None;
    }

    let mut prefix = separator.to_vec();
    if auth_header
        && caps
            .get(2)
            .is_some_and(|header| is_authorization_header(header.as_bytes()))
    {
        let trimmed = trim_ascii_spaces(value);
        if trimmed.is_empty() {
            return None;
        }
        if let Some((scheme, rest)) = split_auth_scheme(trimmed) {
            // Leave a bare scheme for the multi-line boundary scrubber.
            if rest.is_empty() {
                return None;
            }
            prefix.extend_from_slice(scheme);
            prefix.push(b' ');
        }
    }
    prefix.extend_from_slice(wrap);
    let format = if prefix.is_empty() && wrap.is_empty() {
        None
    } else {
        Some(MarkerFormat {
            prefix,
            suffix: wrap.to_vec(),
        })
    };
    Some(RedactSpan {
        start: base_offset + start,
        end: base_offset + end,
        priority,
        format,
    })
}

fn collect_credential_spans_in_slice(
    slice: &[u8],
    base_offset: usize,
    compiled: &CompiledRule,
    priority: usize,
    opts: ScanOptions<'_>,
    pem_blocks: &[ByteRange],
    out: &mut Vec<RedactSpan>,
) {
    let has_redact_group = matches!(
        compiled.rule,
        TextRule::Regex {
            redact_group: Some(_),
            ..
        }
    );
    if !has_redact_group {
        for caps in compiled.regex.captures_iter(slice) {
            if let Some(span) =
                build_credential_span(slice, base_offset, compiled, &caps, priority, opts)
            {
                if !pem_blocks.is_empty() && pem_block_containing(pem_blocks, span.start, span.end)
                {
                    continue;
                }
                out.push(span);
            }
        }
        return;
    }
    let mut search = 0;
    while search < slice.len() {
        let Some(caps) = compiled.regex.captures_at(slice, search) else {
            break;
        };
        let Some(whole) = caps.get(0) else {
            break;
        };
        let mut next_search = whole.end();
        if let Some(span) =
            build_credential_span(slice, base_offset, compiled, &caps, priority, opts)
        {
            let local_end = span.end - base_offset;
            if local_end > whole.start() && local_end < next_search {
                // Resume before trailing delimiter (e.g. `@` in url-userinfo) so chained URLs
                // keep their left boundary on pass 1.
                next_search = local_end;
            }
            if pem_blocks.is_empty() || !pem_block_containing(pem_blocks, span.start, span.end) {
                out.push(span);
            }
        }
        search = next_search.max(whole.start() + 1);
    }
}

fn collect_boundary_start_span(
    tail: &[u8],
    base_offset: usize,
    compiled: &CompiledRule,
    priority: usize,
    opts: ScanOptions<'_>,
    out: &mut Vec<RedactSpan>,
) {
    let Some(anchored) = compiled.anchored_regex.as_ref() else {
        return;
    };
    let Some(caps) = anchored.captures(tail) else {
        return;
    };
    if let Some(span) = build_credential_span(tail, base_offset, compiled, &caps, priority, opts) {
        out.push(span);
    }
}

pub(crate) fn write_marker(out: &mut Vec<u8>, replacement: &[u8], format: Option<&MarkerFormat>) {
    if let Some(format) = format {
        out.extend_from_slice(&format.prefix);
    }
    out.extend_from_slice(replacement);
    if let Some(format) = format {
        out.extend_from_slice(&format.suffix);
    }
}

fn render_spans(
    snapshot: &[u8],
    spans: &[RedactSpan],
    prior_protected: &[ByteRange],
    replacement: &[u8],
) -> (Vec<u8>, Vec<ByteRange>, Vec<ByteRange>) {
    let mut out = Vec::with_capacity(snapshot.len());
    let mut new_markers = Vec::with_capacity(spans.len());
    let mut all_protected = Vec::with_capacity(prior_protected.len() + spans.len());
    let mut emitted = 0;
    let mut prot_idx = 0;
    for span in spans {
        while let Some(&prot) = prior_protected.get(prot_idx)
            && prot.end <= span.start
        {
            let start = out.len() + (prot.start - emitted);
            let end = out.len() + (prot.end - emitted);
            all_protected.push(ByteRange { start, end });
            prot_idx += 1;
        }
        out.extend_from_slice(&snapshot[emitted..span.start]);
        let marker_start = out.len();
        write_marker(&mut out, replacement, span.format.as_ref());
        let range = ByteRange {
            start: marker_start,
            end: out.len(),
        };
        new_markers.push(range);
        all_protected.push(range);
        emitted = span.end;
    }
    while let Some(&prot) = prior_protected.get(prot_idx) {
        let start = out.len() + (prot.start - emitted);
        let end = out.len() + (prot.end - emitted);
        all_protected.push(ByteRange { start, end });
        prot_idx += 1;
    }
    out.extend_from_slice(&snapshot[emitted..]);
    (out, new_markers, all_protected)
}

fn next_protected_start_after(protected: &[ByteRange], offset: usize, text_len: usize) -> usize {
    let idx = protected.partition_point(|range| range.start < offset);
    protected.get(idx).map_or(text_len, |range| range.start)
}

/// Single-snapshot redaction engine:
/// 1. Collects and union-merges sorted PEM block boundaries from the immutable snapshot.
/// 2. Segments non-PEM regions via binary-search-friendly sorted boundaries.
/// 3. Collects all credential & card candidate spans against the immutable snapshot.
/// 4. Union-merges overlapping spans in O(M log M) and renders in one pass.
/// 5. Checks post-render exposed card boundaries (excluding rendered marker intervals).
pub(crate) fn redact_snapshot(
    snapshot: &[u8],
    first: &[CompiledRule],
    base: &[CompiledRule],
    replacement: &[u8],
    preserve_auth_scheme: bool,
) -> Vec<u8> {
    if snapshot.is_empty() {
        return Vec::new();
    }
    let opts = ScanOptions {
        replacement,
        preserve_auth_scheme,
    };
    let all_rules: Vec<(usize, &CompiledRule)> = first.iter().chain(base).enumerate().collect();

    // 1. Collect PEM spans first and merge them into sorted disjoint boundaries.
    let mut pem_candidates = Vec::new();
    for &(priority, compiled) in &all_rules {
        if compiled.rule.is_pem() {
            collect_credential_spans_in_slice(
                snapshot,
                0,
                compiled,
                priority,
                opts,
                &[],
                &mut pem_candidates,
            );
        }
    }
    let merged_pems = merge_spans(pem_candidates);
    let pem_blocks: Vec<ByteRange> = merged_pems
        .iter()
        .filter(|span| span.start < span.end)
        .map(|span| ByteRange {
            start: span.start,
            end: span.end,
        })
        .collect();
    let segments = non_pem_segments(snapshot.len(), &pem_blocks);

    // 2. Collect all candidate spans against the immutable snapshot.
    let mut candidates = merged_pems;
    for &(priority, compiled) in &all_rules {
        if compiled.rule.is_pem() {
            continue;
        }
        if matches!(compiled.rule, TextRule::Luhn { .. }) {
            for seg in &segments {
                collect_card_spans_in_slice(
                    &snapshot[seg.start..seg.end],
                    seg.start,
                    compiled,
                    priority,
                    &mut candidates,
                );
            }
            continue;
        }
        if compiled.rule.is_structural() {
            collect_credential_spans_in_slice(
                snapshot,
                0,
                compiled,
                priority,
                opts,
                &pem_blocks,
                &mut candidates,
            );
            if !pem_blocks.is_empty() && compiled.rule.needs_pem_boundary_start_check() {
                for seg in &segments {
                    if seg.start > 0 {
                        collect_boundary_start_span(
                            &snapshot[seg.start..seg.end],
                            seg.start,
                            compiled,
                            priority,
                            opts,
                            &mut candidates,
                        );
                    }
                }
            }
        } else {
            for seg in &segments {
                collect_credential_spans_in_slice(
                    &snapshot[seg.start..seg.end],
                    seg.start,
                    compiled,
                    priority,
                    opts,
                    &[],
                    &mut candidates,
                );
            }
        }
    }

    // 3. Union-merge overlapping spans and render once.
    let merged = merge_spans(candidates);
    if merged.is_empty() {
        return snapshot.to_vec();
    }
    let (mut out, mut new_markers, mut protected) =
        render_spans(snapshot, &merged, &[], replacement);

    // 4. A credential replacement can expose an immediately adjacent boundary (e.g. an AWS key
    // glued to a card number or prefix-bounded token). Check only the bounded gap right after
    // each newly rendered marker using anchored O(1) rules; preserve all prior-round protected
    // markers so rendered replacements are never re-scanned across rounds.
    const MAX_EXPOSED_ROUNDS: usize = 4;
    for _ in 0..MAX_EXPOSED_ROUNDS {
        let mut exposed = Vec::new();
        for marker in &new_markers {
            let gap_start = marker.end;
            let gap_end = next_protected_start_after(&protected, gap_start, out.len());
            if gap_start >= gap_end {
                continue;
            }
            let first_byte = out[gap_start];
            if !(first_byte.is_ascii_alphanumeric() || matches!(first_byte, b'-' | b'_')) {
                continue;
            }
            let gap = &out[gap_start..gap_end];
            for &(priority, compiled) in &all_rules {
                if !compiled.rule.can_match_exposed_boundary() {
                    continue;
                }
                if matches!(compiled.rule, TextRule::Luhn { .. }) {
                    collect_exposed_card_at_start(gap, gap_start, compiled, priority, &mut exposed);
                } else {
                    collect_boundary_start_span(
                        gap,
                        gap_start,
                        compiled,
                        priority,
                        opts,
                        &mut exposed,
                    );
                }
            }
        }
        let merged_exposed = merge_spans(exposed);
        if merged_exposed.is_empty() {
            break;
        }
        let (next_out, next_new_markers, next_protected) =
            render_spans(&out, &merged_exposed, &protected, replacement);
        out = next_out;
        new_markers = next_new_markers;
        protected = next_protected;
    }
    out
}
