//! Flat runs from the parsed nodes: styles by difference counters, links and outermost images by
//! range, display text with UTF-8 and UTF-16 offsets, source spans through the content map.

use super::{Content, Nk, Parser, PendingRun};
use crate::links::classify_link;
use crate::model::{
    InlineRun, Link, RichText, RunKind, STYLE_CODE, STYLE_EMPHASIS, STYLE_STRIKETHROUGH,
    STYLE_STRONG,
};
use crate::span::{Span, Utf16Index};
use std::collections::HashMap;

impl Parser<'_> {
    pub(super) fn emit(self, content: &Content, utf16: &Utf16Index) -> RichText {
        let n = self.nodes.len();
        let mut diff = vec![[0i32; 3]; n + 1];
        for &(from, to, bit) in &self.styles {
            let k = match bit {
                STYLE_STRONG => 0,
                STYLE_EMPHASIS => 1,
                _ => 2,
            };
            if from < to {
                diff[from][k] += 1;
                diff[to][k] -= 1;
            }
        }
        let mut link_of: Vec<Option<usize>> = self.nodes.iter().map(|n| n.link).collect();
        for &(from, to, link) in &self.link_ranges {
            for slot in &mut link_of[from..to] {
                *slot = Some(link);
            }
        }
        // Outermost image per node; an image's run is emitted at its close node.
        let mut image_of: Vec<Option<usize>> = vec![None; n];
        let mut image_at_close: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut images = self.image_ranges.clone();
        images.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut covered_to = 0;
        for &(from, to, link) in &images {
            if from >= covered_to {
                for slot in &mut image_of[from..to] {
                    *slot = Some(link);
                }
                image_at_close.insert(to, (from, link));
                covered_to = to + 1;
            }
        }
        let mut close_of_link: HashMap<usize, usize> = HashMap::new();
        for &(_, to, link) in &self.link_ranges {
            close_of_link.insert(to, link);
        }

        let mut out = RichText::default();
        let mut remap: Vec<Option<u32>> = vec![None; self.links.len()];
        let mut link_display: Vec<Option<(u64, u64, u64, u64)>> = Vec::new();
        let mut utf16_len = 0u64;
        let mut style = [0i32; 3];
        let mut used_order: Vec<usize> = Vec::new();

        let source_span = |s: usize, e: usize| {
            utf16.span(
                content.map_start(s),
                content.map_end(e).max(content.map_start(s)),
            )
        };
        let index_of = |link: usize,
                        remap: &mut Vec<Option<u32>>,
                        used: &mut Vec<usize>,
                        disp: &mut Vec<Option<(u64, u64, u64, u64)>>|
         -> u32 {
            *remap[link].get_or_insert_with(|| {
                used.push(link);
                disp.push(None);
                (used.len() - 1) as u32
            })
        };

        for i in 0..=n {
            if i < n {
                for (k, s) in style.iter_mut().enumerate() {
                    *s += diff[i][k];
                }
            }
            let bits = (if style[0] > 0 { STYLE_STRONG } else { 0 })
                | (if style[1] > 0 { STYLE_EMPHASIS } else { 0 })
                | (if style[2] > 0 { STYLE_STRIKETHROUGH } else { 0 });
            let mut pieces: Vec<PendingRun> = Vec::new();
            if let Some(&(from, img)) = image_at_close.get(&i) {
                let alt: String = (from..i)
                    .filter(|&j| self.nodes[j].kind != Nk::Removed)
                    .map(|j| {
                        if matches!(self.nodes[j].kind, Nk::Soft | Nk::Hard) {
                            " "
                        } else {
                            self.nodes[j].text.as_str()
                        }
                    })
                    .collect();
                let draft = &self.links[img];
                let outer = if i < n { link_of[i] } else { None };
                pieces.push((
                    RunKind::Image,
                    bits,
                    outer,
                    Some(img),
                    alt,
                    draft.c_start,
                    draft.c_end,
                ));
            } else if i < n && image_of[i].is_none() {
                let node = &self.nodes[i];
                let kind = match node.kind {
                    Nk::Text => Some(RunKind::Text),
                    Nk::Code => Some(RunKind::Code),
                    Nk::Soft => Some(RunKind::SoftBreak),
                    Nk::Hard => Some(RunKind::HardBreak),
                    Nk::Removed => None,
                };
                if let Some(kind) = kind
                    && !node.text.is_empty()
                {
                    let b = if kind == RunKind::Code {
                        bits | STYLE_CODE
                    } else {
                        bits
                    };
                    pieces.push((
                        kind,
                        b,
                        link_of[i],
                        None,
                        node.text.clone(),
                        node.c_start,
                        node.c_end,
                    ));
                }
            }
            for (kind, bits, link, image, text, cs, ce) in pieces {
                let text = if text.contains('\0') {
                    text.replace('\0', "\u{FFFD}")
                } else {
                    text
                };
                let start_byte = out.text.len() as u64;
                let start_u16 = utf16_len;
                out.text.push_str(&text);
                utf16_len += text.encode_utf16().count() as u64;
                let display = Span {
                    byte_start: start_byte,
                    byte_end: out.text.len() as u64,
                    utf16_start: start_u16,
                    utf16_end: utf16_len,
                };
                let source = source_span(cs, ce);
                let link_idx =
                    link.map(|l| index_of(l, &mut remap, &mut used_order, &mut link_display));
                let image_idx =
                    image.map(|l| index_of(l, &mut remap, &mut used_order, &mut link_display));
                for idx in [link_idx, image_idx].into_iter().flatten() {
                    let d = &mut link_display[idx as usize];
                    *d = Some(match *d {
                        Some((bs, _, us, _)) => (bs, display.byte_end, us, display.utf16_end),
                        None => (
                            display.byte_start,
                            display.byte_end,
                            display.utf16_start,
                            display.utf16_end,
                        ),
                    });
                }
                if let Some(prev) = out.runs.last_mut()
                    && kind == RunKind::Text
                    && prev.kind == RunKind::Text
                    && prev.style == bits
                    && prev.link == link_idx
                    && prev.image.is_none()
                    && image_idx.is_none()
                {
                    prev.display.byte_end = display.byte_end;
                    prev.display.utf16_end = display.utf16_end;
                    prev.source.byte_end = prev.source.byte_end.max(source.byte_end);
                    prev.source.utf16_end = prev.source.utf16_end.max(source.utf16_end);
                    continue;
                }
                out.runs.push(InlineRun {
                    kind,
                    style: bits,
                    link: link_idx,
                    image: image_idx,
                    display,
                    source,
                });
            }
            // A link whose text is empty still gets an entry, empty at its position.
            if let Some(&link) = close_of_link.get(&i)
                && image_of.get(i).copied().flatten().is_none()
            {
                let idx = index_of(link, &mut remap, &mut used_order, &mut link_display);
                let d = &mut link_display[idx as usize];
                if d.is_none() {
                    *d = Some((
                        out.text.len() as u64,
                        out.text.len() as u64,
                        utf16_len,
                        utf16_len,
                    ));
                }
            }
        }
        out.links = used_order
            .iter()
            .zip(link_display)
            .map(|(&l, d)| {
                let draft = &self.links[l];
                let (bs, be, us, ue) = d.unwrap_or_default();
                Link {
                    kind: draft.kind,
                    href: draft.href.clone(),
                    title: draft.title.clone(),
                    target: classify_link(&draft.href),
                    display: Span {
                        byte_start: bs,
                        byte_end: be,
                        utf16_start: us,
                        utf16_end: ue,
                    },
                    source: source_span(draft.c_start, draft.c_end),
                }
            })
            .collect();
        out
    }
}
