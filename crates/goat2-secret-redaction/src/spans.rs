#[derive(Clone)]
pub(super) struct MarkerFormat {
    pub(super) prefix: Vec<u8>,
    pub(super) suffix: Vec<u8>,
}

pub(super) struct CardSpan {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) format: Option<MarkerFormat>,
}

pub(super) struct CredentialEdit {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) output_start: usize,
    pub(super) output_end: usize,
    pub(super) format: MarkerFormat,
}

fn merge_card_span(spans: &mut Vec<CardSpan>, span: CardSpan) {
    if let Some(last) = spans.last_mut()
        && span.start < last.end
    {
        last.end = last.end.max(span.end);
        if last.format.is_none() {
            last.format = span.format;
        }
    } else {
        spans.push(span);
    }
}

// Each edit replaces a single interval. Map card ranges through those edits, folding
// partial intersections into the credential's marker and dropping fully covered cards.
pub(super) fn project_cards(cards: Vec<CardSpan>, edits: &[CredentialEdit]) -> Vec<CardSpan> {
    let mut projected = Vec::new();
    let mut i = 0;
    let (mut previous_end, mut previous_output_end) = (0, 0);
    for card in cards {
        while let Some(edit) = edits.get(i).filter(|edit| edit.end <= card.start) {
            previous_end = edit.end;
            previous_output_end = edit.output_end;
            i += 1;
        }
        let shift = |offset| previous_output_end + (offset - previous_end);
        let Some(first) = edits.get(i).filter(|edit| edit.start < card.end) else {
            merge_card_span(
                &mut projected,
                CardSpan {
                    start: shift(card.start),
                    end: shift(card.end),
                    ..card
                },
            );
            continue;
        };
        if first.start <= card.start && first.end >= card.end {
            continue;
        }

        let mut last = first;
        for edit in edits[i + 1..]
            .iter()
            .take_while(|edit| edit.start < card.end)
        {
            last = edit;
        }
        // Leave i on the first intersecting edit. The next card may also intersect it.
        // The next iteration advances past all edits that end before that card.
        let (start, format) = if first.start <= card.start {
            (first.output_start, first.format.clone())
        } else {
            (
                shift(card.start),
                card.format.unwrap_or_else(|| first.format.clone()),
            )
        };
        merge_card_span(
            &mut projected,
            CardSpan {
                start,
                end: last.output_end + card.end.saturating_sub(last.end),
                format: Some(format),
            },
        );
    }
    projected
}

// Each scanner emits spans in order, so a merge is linear.
pub(super) fn merge_card_lists(left: Vec<CardSpan>, right: Vec<CardSpan>) -> Vec<CardSpan> {
    let mut left = left.into_iter().peekable();
    let mut spans = Vec::new();
    for span in right {
        while left.peek().is_some_and(|next| next.start <= span.start) {
            merge_card_span(&mut spans, left.next().expect("peeked span"));
        }
        merge_card_span(&mut spans, span);
    }
    for span in left {
        merge_card_span(&mut spans, span);
    }
    spans
}

pub(super) fn write_marker(out: &mut Vec<u8>, replacement: &[u8], format: Option<&MarkerFormat>) {
    if let Some(format) = format {
        out.extend_from_slice(&format.prefix);
    }
    out.extend_from_slice(replacement);
    if let Some(format) = format {
        out.extend_from_slice(&format.suffix);
    }
}

pub(super) fn render_cards(text: &[u8], cards: Vec<CardSpan>, replacement: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut emitted = 0;
    for CardSpan { start, end, format } in cards {
        out.extend_from_slice(&text[emitted..start]);
        write_marker(&mut out, replacement, format.as_ref());
        emitted = end;
    }
    out.extend_from_slice(&text[emitted..]);
    out
}
