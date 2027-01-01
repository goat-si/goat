//! Masks secrets a page breaks into pieces, which a read puts next to each other again.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use serde_json::{Value, json};

use crate::direct_cdp::sensitive_redaction::normalize_for_secret_match;

use super::{
    DynamicSecretRedactor, DynamicSecrets, ObserveLimits, ROLES, clamp, clean, column_of,
    field_kind, is_apart, one_spaced, share,
};

/// The places [clean] hides in a text. What it kept is found again in order, and where that is not certain, more counts
/// as hidden.
fn hidden_in(text: &str, redactor: Option<&DynamicSecretRedactor>) -> Vec<Range<usize>> {
    const MASK: &str = "[REDACTED]";
    let marked = |text: &str| {
        let cleaned = clean(text, redactor, false).replace("%5BREDACTED%5D", MASK);
        cleaned.replace("data:,…", MASK)
    };
    let cleaned = marked(text);
    // The rule for addresses takes a password, a fragment or a part before "/.." out and leaves no mark.
    let kept_all = |new: &str, old: &str| {
        let mut parts = ["@", "#", "..", "%2e", "%2E"].into_iter();
        parts.all(|part| new.matches(part).count() >= old.matches(part).count())
    };
    let harmless = |new: &str, old: &str| !new.contains(MASK) && kept_all(new, old);
    if harmless(&cleaned, text) {
        return Vec::new();
    }
    // It also spells harmless addresses anew, which must not look like something hidden. Each is put back once.
    let (mut spelled, mut rest) = (String::new(), cleaned.as_str());
    for old in text
        .split_whitespace()
        .filter(|word| word.contains("://"))
        .take(100)
    {
        let new = marked(old);
        if harmless(&new, old)
            && let Some((before, after)) = rest.split_once(new.as_str())
        {
            spelled += &[before, old].concat();
            rest = after;
        }
    }
    let cleaned = spelled + rest;
    let kept: Vec<&str> = cleaned.split(MASK).collect();
    let (first, last) = (kept[0], kept[kept.len() - 1]);
    // Each part costs a search through the text, so a text with very many is hidden from there on.
    let middle = kept.iter().take(kept.len() - 1).skip(1).take(100);
    let same = |(a, b): &(char, char)| a == b;
    let size = |(c, _): (char, char)| c.len_utf8();
    let start = text.chars().zip(first.chars()).take_while(same);
    let mut at: usize = start.map(size).sum();
    let end = text[at..].chars().rev().zip(last.chars().rev());
    let end = text.len() - end.take_while(same).map(size).sum::<usize>();
    let mut hidden = Vec::new();
    for part in middle.filter(|part| !part.is_empty()) {
        let rest = &text[at..end];
        if let Some(found) = rest.find(part)
            && rest.rfind(part) == Some(found)
        {
            hidden.push(at..at + found);
            at += found + part.len();
        }
    }
    hidden.push(at..end);
    hidden
}

/// Texts put together, and for each byte the text and the place it comes from. Way 0 keeps the texts as they are. Rules
/// end a value at a line break or a tab, so the others make one line: 1 without space between, 2 with, 3 as shown,
/// 4 with only the space the page has, 5 the same without space at a new line, and from 6 on with space at that one of
/// the new lines.
/// Each text comes with the gap before it: 1 for space the page has, 2 for space only the read shows, 3 for a new
/// line, 4 for a new line after space, 0 for none.
fn put_together(texts: &[(&str, u64)], way: usize) -> (String, Vec<(usize, usize)>) {
    let (mut whole, mut from) = (String::new(), Vec::new());
    let mut lines = 0;
    for (n, (text, gap)) in texts.iter().enumerate() {
        let line = n > 0 && (*gap > 2 || way > 4 && *gap == 2);
        lines += usize::from(line);
        while line && way > 4 && whole.ends_with(' ') {
            whole.pop();
            from.pop();
        }
        let apart = match way {
            0 | 1 => false,
            2 => true,
            3 => *gap > 0,
            4 => matches!(gap, 1 | 4),
            _ => *gap == 1 || line && way == 5 + lines,
        };
        if n > 0 && apart {
            whole.push(' ');
            from.push((usize::MAX, 0));
        }
        let (start, end) = (text.len() - text.trim_start().len(), text.trim_end().len());
        for (at, c) in text.char_indices() {
            let trimmed = matches!(way, 1 | 2) && at >= end;
            let first = matches!(way, 1 | 2) || way > 4 && line;
            if trimmed || first && at < start {
                continue;
            }
            if way == 0 || !c.is_whitespace() {
                whole.push(c);
            } else if !whole.ends_with(' ') {
                whole.push(' ');
            }
            from.resize(whole.len(), (n, at));
        }
    }
    (whole, from)
}

/// Where to search texts that were put together: from the start, and from where a text goes on in the middle of a word or
/// begins with the name of a header, to the end of the word or line. Rules find both only where one starts.
fn searches(whole: &str, from: &[(usize, usize)]) -> Vec<Range<usize>> {
    const HEADERS: [&str; 4] = ["cookie", "set-cookie", "authorization", "proxy-"];
    let in_word = |c: char| c.is_alphanumeric() || "_*.-".contains(c);
    // What follows "data:" belongs to one address, and some rules want no quote before a name.
    let goes_on = |c: char| in_word(c) || ":;,\"'".contains(c);
    let starts = (1..whole.len()).filter_map(|at| {
        if from[at].0 == from[at - 1].0 || from[at].0 == usize::MAX {
            return None;
        }
        let after = &whole[at..whole.floor_char_boundary(at + 65_536)];
        let line = after.trim_start();
        let is_name = |name: &str| {
            line.get(..name.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
        };
        let end = if HEADERS.into_iter().any(is_name) {
            line.find(['\r', '\n'])
                .map(|end| end + after.len() - line.len())
        } else if whole[..at].ends_with(goes_on) && after.starts_with(in_word) {
            // "Bearer x" and "key = x" are one secret.
            after
                .match_indices(char::is_whitespace)
                .nth(2)
                .map(|space| space.0)
        } else {
            return None;
        };
        let end = end.unwrap_or(after.len()).max(512);
        Some(at..whole.floor_char_boundary(at + end))
    });
    // Some rules want no letter or digit after a secret, which the next text can begin with. They are for card numbers and
    // for keys of a known length.
    let ends = (13..whole.len()).filter(|at| {
        from[*at].0 != from[*at - 1].0
            && whole[..*at].ends_with(char::is_alphanumeric)
            && whole[*at..].starts_with(char::is_alphanumeric)
    });
    let ending = ends.flat_map(|at| {
        let before = &whole[whole.floor_char_boundary(at.saturating_sub(64))..at];
        let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
        let other = |c: char| !(c.is_ascii_digit() || " -".contains(c));
        let digits = before.rsplit(other).next().unwrap_or("");
        let (word, digits) = (at - word.len(), at - digits.len());
        let starts = word.min(digits)..at - 12;
        let starts = starts
            .filter(move |n| *n == word || *n == digits || *n > 0 && from[*n].0 != from[*n - 1].0);
        starts.map(move |start| start..at)
    });
    let whole = std::iter::once(0..whole.len());
    whole.chain(starts).chain(ending).collect()
}

/// Where names end that stand in a row after "Basic", as those of plans and tabs do. Read without the space between them
/// they look like credentials: "Basic StandardPremium".
fn names_after_basic(
    whole: &str,
    start: usize,
    from: &[(usize, usize)],
    texts: &[(&str, u64)],
) -> Option<usize> {
    let before = whole[..start].trim_end();
    let word = before.get(before.len().checked_sub(5)?..)?;
    let value = |b: &u8| b.is_ascii_alphanumeric() || b"_.~+/=-".contains(b);
    let size = whole[start..].bytes().take_while(|b| value(b)).count();
    let pieces = from[start..start + size].chunk_by(|a, b| a.0 == b.0);
    let mut end = start;
    let mut count = 0;
    let all = pieces.into_iter().all(|piece| {
        let name = &whole[end..end + piece.len()];
        end += piece.len();
        count += 1;
        (count == 1 || texts[piece[0].0].1 > 1) && is_name(name)
    });
    (word.eq_ignore_ascii_case("basic") && all && count > 1).then_some(end)
}

/// Whether a text is a word as names have it: "Premium", "advanced", "FAQ", "Pro+". Pieces of credentials hardly ever are.
fn is_name(text: &str) -> bool {
    let word = text.strip_suffix('+').unwrap_or(text);
    let small = |word: &str| word.bytes().all(|b| b.is_ascii_lowercase());
    let big = |word: &str| word.len() < 6 && word.bytes().all(|b| b.is_ascii_uppercase());
    text.len() > 2
        && word.starts_with(|c: char| c.is_ascii_alphabetic())
        && (small(&word[1..]) || big(word))
}

/// Whether texts count up, as the days of a month and the links to more pages do. The digits of a card never do.
fn counts_up(texts: &[(&str, u64)]) -> bool {
    let numbers = texts.iter().map(|text| text.0.trim().parse().ok());
    let numbers: Option<Vec<u32>> = numbers.collect();
    let next = |n: &[u32]| n[0].checked_add(1) == Some(n[1]) || n[0] >= 28 && n[1] == 1;
    // Fewer digits make no card, and what else hides them is right.
    let digits: usize = texts.iter().map(|text| text.0.trim().len()).sum();
    texts.len() > 1 && digits >= 13 && numbers.is_some_and(|all| all.windows(2).all(next))
}

/// The texts of a read by their place in raw, masked. A page may break a card number or a key with a link, a line
/// break or a box, and a read puts the pieces next to each other again. So whatever a read puts together, and what
/// stands right inside one element, is searched as a whole too, and masked in each of its pieces.
pub(super) fn masked_texts(
    raw: &Value,
    redactor: Option<&DynamicSecretRedactor>,
) -> (HashMap<usize, String>, bool) {
    let items = raw["elements"].as_array().map_or(&[][..], Vec::as_slice);
    let words = |at: usize| {
        let text = items[at]["text"].as_str().or(items[at]["name"].as_str());
        text.unwrap_or("")
    };
    // Bounds the work a hostile page can ask for: what is not searched any more is hidden.
    let mut left = 8_000_000_usize;
    let mut together: HashMap<_, Vec<usize>> = HashMap::new();
    for (at, item) in items.iter().enumerate() {
        let flow = &item["flow"];
        if !flow.is_object() || item["sensitive"] == true || words(at).is_empty() {
            continue;
        }
        together.insert(("", None, at as u64, None), vec![at]);
        let parts = ["block", "box", "pre", "row", "own"].into_iter();
        let parts = parts.filter_map(|part| Some((part, flow[part].as_u64()?)));
        let inside = flow["inside"].as_array().into_iter().flatten();
        let inside = inside.filter_map(|id| Some(("inside", id.as_u64()?)));
        for (part, id) in parts.chain(inside) {
            let cell = (part == "row").then(|| column_of(item));
            let place = (part, item["frameId"].as_str(), id, cell);
            together.entry(place).or_default().push(at);
        }
    }
    let mut hidden: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
    for places in together.into_values().collect::<BTreeSet<_>>() {
        let mut before = &Value::Null;
        let text = |at: &usize| {
            let item = &items[*at];
            let gap = match item["flow"]["gap"].as_u64() {
                Some(1) if !share(before, item, "block") => 4,
                Some(1) => 1,
                _ if !share(before, item, "block") => 3,
                _ if is_apart(item) || before["text"].is_null() => 2,
                _ => 0,
            };
            before = item;
            (words(*at), gap)
        };
        let texts: Vec<(&str, u64)> = places.iter().map(text).collect();
        let mut searched = HashSet::new();
        // A value can go on in the next line or box after space or without any. Around each of them both are tried.
        let lines: Vec<usize> = (1..texts.len()).filter(|n| texts[*n].1 > 1).collect();
        let around = lines.iter().enumerate().map(|(line, at)| {
            let back = line.min(3);
            let start = if back < 3 { 0 } else { lines[line - 3] };
            (start, 6 + back - usize::from(back == 3), *at)
        });
        let everywhere = [0, 3, 4, 5, 1, 2].map(|way| (0, way, usize::MAX));
        let mut searches_left: Vec<_> = everywhere.into_iter().chain(around).collect();
        searches_left.reverse();
        // How far a search around a new line goes. Where it ends inside a secret, it is made again and goes further.
        let unfinished = |text: &str, found: &[Range<usize>]| {
            let end = text.trim_end_matches(|c: char| !c.is_alphanumeric()).len();
            found.iter().any(|span| span.end >= end)
        };
        let mut reach = 256;
        while let Some((first, way, line)) = searches_left.pop() {
            let mut size = 0;
            let near = |text: &&(&str, u64)| {
                let goes_on = size < reach;
                size += text.0.split_whitespace().map(str::len).sum::<usize>() + 1;
                goes_on
            };
            let end = match texts.get(line..) {
                Some(after) => line + after.iter().take_while(near).count(),
                None => texts.len(),
            };
            let (whole, from) = put_together(&texts[first..end], way);
            let from = from
                .into_iter()
                .map(|(n, at)| (n.saturating_add(first), at));
            let from: Vec<_> = from.collect();
            if line != usize::MAX {
                let read: usize = texts[first..end].iter().map(|text| text.0.len()).sum();
                left = left.saturating_sub(whole.len().max(read / 8));
                if left == 0 {
                    for n in first..texts.len() {
                        hidden
                            .entry(places[n])
                            .or_default()
                            .push(0..texts[n].0.len());
                    }
                    break;
                }
            }
            // The same words around two new lines are two places.
            if line == usize::MAX && !searched.insert(whole.clone()) {
                continue;
            }
            let mut parts = searches(&whole, &from);
            // Where all space is taken out or put in, every text would seem to go on in a word.
            parts.truncate(if matches!(way, 1 | 2) { 1 } else { parts.len() });
            parts.retain(|part| part.start == 0 || from[part.start].0 < line);
            let mut spans = Vec::new();
            for (n, part) in parts.into_iter().enumerate() {
                // Every rule shows in the first bytes, but for tokens in parts and for addresses with a password.
                let near = whole.floor_char_boundary(part.end.min(part.start + 512));
                let near = &whole[part.start..if n > 0 { near } else { part.end }];
                left = left.saturating_sub(if n > 0 { near.len() } else { 0 });
                let mut found = hidden_in(near, redactor);
                if near.len() < part.len()
                    && (unfinished(near, &found)
                        || near.contains("eyJ")
                        || near.contains("g2s1.")
                        || near.contains("://"))
                {
                    left = left.saturating_sub(part.len());
                    found = hidden_in(&whole[part.clone()], redactor);
                }
                if n > 0 && left == 0 {
                    // A search that was still to come may start a little earlier.
                    let start = whole.floor_char_boundary(part.start.saturating_sub(64));
                    spans.push(start..whole.len());
                    break;
                }
                let found = found.into_iter();
                spans.extend(found.map(|span| part.start + span.start..part.start + span.end));
            }
            if end < texts.len() && unfinished(&whole, &spans) {
                searches_left.push((first, way, line));
                // At least one more text.
                reach = size.max(reach * 2) + 1;
                continue;
            }
            reach = 256;
            let mut known = Vec::new();
            let mut looked_at = HashMap::new();
            while let Some(span) = spans.pop() {
                let end = names_after_basic(&whole, span.start, &from, &texts);
                let Some(end) = end.filter(|_| left > 0) else {
                    known.push(span);
                    continue;
                };
                // A longer match at the same place can hide more behind the names.
                let seen = looked_at.entry(span.start).or_insert(0);
                if *seen >= span.end {
                    continue;
                }
                *seen = span.end;
                // What else is hidden there is found without the word in front, but for a known value that holds it.
                let near = whole.floor_char_boundary(span.start.saturating_sub(4096));
                let rest = span.start..whole.floor_char_boundary(span.end + 4096);
                left = left.saturating_sub(rest.end - near);
                if redactor.is_some_and(|known| known.contains(&whole[near..rest.end])) {
                    known.push(span.clone());
                }
                let found = hidden_in(&whole[rest], redactor).into_iter();
                let found = found.map(|part| span.start + part.start..span.start + part.end);
                let (inside, later): (Vec<_>, Vec<_>) = found.partition(|part| part.start < end);
                spans.extend(later);
                known.extend(inside);
            }
            for span in known {
                let bytes = from[span].iter().filter(|(n, _)| *n != usize::MAX);
                let bytes: Vec<_> = bytes.collect();
                let ends = bytes.first().zip(bytes.last());
                if ends.is_none_or(|(first, last)| counts_up(&texts[first.0..=last.0])) {
                    continue;
                }
                for piece in bytes.chunk_by(|a, b| a.0 == b.0) {
                    let (n, last) = *piece[piece.len() - 1];
                    let end = last + texts[n].0[last..].chars().next().map_or(0, char::len_utf8);
                    hidden.entry(places[n]).or_default().push(piece[0].1..end);
                }
            }
        }
    }
    let read = (0..items.len()).filter(|at| items[*at]["flow"].is_object());
    let masked = |at: usize| {
        let mut spans = hidden.remove(&at).unwrap_or_default();
        spans.sort_by_key(|span| span.start);
        let (mut text, mut done) = (String::new(), 0);
        for span in spans.into_iter().filter(|span| !span.is_empty()) {
            if span.start >= done {
                text += &[&words(at)[done..span.start], "[REDACTED]"].concat();
            }
            done = done.max(span.end);
        }
        text += &words(at)[done..];
        let mut text = clean(&text, redactor, false);
        if items[at]["flow"]["pre"].is_null() {
            // Space that no read shows must not use up its budget.
            let mut blank = false;
            text.retain(|c| !(std::mem::replace(&mut blank, c.is_whitespace()) && blank));
        }
        (at, text)
    };
    (read.map(masked).collect(), left == 0)
}

/// Whether letters and digits look like a piece of a token: "Tr4", "xKq".
fn is_code_like(word: &str) -> bool {
    let has = |is: fn(&char) -> bool| word.chars().any(|c| is(&c));
    let inner_capital = word.chars().skip(1).any(char::is_uppercase) && has(|c| c.is_lowercase());
    word.chars().count() > 2
        && (inner_capital || has(char::is_ascii_digit) && has(|c| c.is_alphabetic()))
}

/// Whether a text from an attribute can be a part of a short secret. "in" is in too many of them to count.
fn can_be_part(text: &str, secret: &str) -> bool {
    let is_word = |text: &str| text.bytes().all(|b| b.is_ascii_lowercase());
    let is_number = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let is_code = secret.len() <= 16;
    let counts = |part: &str| {
        let size = part.chars().count();
        size > 3
            || is_code_like(part)
            || is_code && (size > 2 || is_number(part) || size > 1 && !is_word(part))
    };
    let edges = secret.char_indices().skip(1);
    let mut edges = edges.map(|(at, _)| secret.split_at(at));
    let mut words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty());
    is_code && secret.contains(text)
        || words.any(|word| counts(word) && secret.contains(word))
        || edges.any(|(start, end)| {
            counts(start) && text.ends_with(start) || counts(end) && text.starts_with(end)
        })
}

/// Whether texts from attributes can have a part of a secret. said is what the page says besides. What takes too long to
/// tell can.
fn can_have_part(texts: &[String], said: &[String], secrets: &[String]) -> bool {
    const LONG: usize = 64;
    if texts.is_empty() {
        return false;
    }
    let (long, short): (Vec<&String>, Vec<&String>) =
        secrets.iter().partition(|secret| secret.len() > LONG);
    // A word of a few letters is in any long token.
    let starts = long.iter().flat_map(|secret| secret.as_bytes().windows(3));
    let starts: HashSet<&[u8]> = starts.collect();
    let in_long = |word: &str| {
        let begins = word.as_bytes().get(..3).is_some_and(|b| starts.contains(b));
        let counts = is_code_like(word) || word.chars().count() > 4;
        begins && counts && long.iter().any(|secret| secret.contains(word))
    };
    let whole: HashSet<&str> = texts.iter().chain(said).map(String::as_str).collect();
    let sizes: BTreeSet<usize> = whole.iter().map(|text| text.len()).collect();
    let mut left = 3_000_000_usize;
    let is_built = |secret: &String| {
        let mut reached = BTreeSet::from([0]);
        while let Some(at) = reached.pop_first() {
            let rest = secret[at..].trim_start();
            if rest.is_empty() || left < sizes.len() {
                return true;
            }
            left -= sizes.len();
            let ends = sizes.iter().take_while(|size| **size <= rest.len());
            let ends =
                ends.filter(|end| rest.get(..**end).is_some_and(|part| whole.contains(part)));
            reached.extend(ends.map(|end| secret.len() - rest.len() + end));
        }
        false
    };
    texts.iter().any(|text| {
        text.split(|c: char| !c.is_alphanumeric()).any(in_long)
            || short.iter().any(|secret| can_be_part(text, secret))
    }) || secrets.iter().any(is_built)
}

/// Takes the rows out that only names were added for. A read has none.
pub(super) fn without_added(raw: &mut Value) {
    let Some(elements) = raw["elements"].as_array_mut() else {
        return;
    };
    let added = elements.iter().filter(|e| e["added"] == true);
    let id = |e: &Value, key: &str| e[key].as_u64();
    let added: HashMap<u64, Option<u64>> = added
        .filter_map(|e| Some((id(e, "backendNodeId")?, id(e, "parentBackendNodeId"))))
        .collect();
    elements.retain(|e| e["added"] != true);
    for element in elements {
        while let Some(up) = id(element, "parentBackendNodeId").and_then(|up| added.get(&up)) {
            element["parentBackendNodeId"] = json!(up);
        }
    }
}

/// Says what can be used in the rows of controls whose own texts do not. Runs on rows that are masked already. A name made
/// of the words of the page has each from the row that says it, so it tells nothing that is not delivered. A text from an
/// attribute is delivered by nothing else. None is used once a field of the tab held a secret, or when they can have a part
/// of a cookie: a single one missing would tell which.
pub(super) fn add_names(
    observation: &mut Value,
    raw: &Value,
    secrets: &DynamicSecrets,
    limits: &ObserveLimits,
    held: bool,
) {
    let redactor = DynamicSecretRedactor::strict(secrets);
    let items = raw["elements"].as_array().into_iter().flatten();
    let better = items.filter(|e| e["better"].is_object());
    let better: HashMap<u64, &Value> = better
        .filter_map(|e| Some((e["backendNodeId"].as_u64()?, &e["better"])))
        .collect();
    let same = |text: &str| normalize_for_secret_match(text).trim().to_owned();
    let Some(elements) = observation["elements"].as_array_mut() else {
        return;
    };
    let values = secrets.secret_values();
    let values = values.iter().map(|value| same(value));
    let values: Vec<String> = values.filter(|value| value.chars().count() > 3).collect();
    let given = better
        .values()
        .filter_map(|better| better["given"].as_str());
    let given: Vec<String> = given.map(same).filter(|text| !text.is_empty()).collect();
    let held = held
        || secrets
            .sensitive_values
            .iter()
            .any(|value| !value.trim().is_empty());
    let texts = elements.iter().flat_map(|e| [&e["text"], &e["name"]]);
    let texts: Vec<String> = texts.filter_map(|text| text.as_str().map(same)).collect();
    let texts: Vec<String> = texts.into_iter().filter(|text| !text.is_empty()).collect();
    let is_risky = held || can_have_part(&given, &texts, &values);
    let said = |e: &Value| {
        // The letters of a mask say nothing.
        let text = |text: &Value| text.as_str().unwrap_or("").replace("[REDACTED]", "\u{0}");
        let texts = [&e["text"], &e["name"]].map(|said| one_spaced(&text(said)));
        Some((e["backendNodeId"].as_u64()?, texts))
    };
    let rows: HashMap<u64, [String; 2]> = elements.iter().filter_map(said).collect();
    let mut named = HashMap::new();
    let mut icons = HashSet::new();
    for element in elements.iter_mut() {
        let id = element["backendNodeId"].as_u64();
        let Some(better) = id.and_then(|id| better.get(&id)) else {
            continue;
        };
        if element["omitted"].is_string() {
            continue;
        }
        if let Some(role) = better["role"].as_str().filter(|role| ROLES.contains(role)) {
            element["role"] = json!(role);
        }
        if better["role"] == "img" {
            icons.extend(id);
        }
        if let Some(field) = better["field"].as_object() {
            let kind =
                json!({"kind": field_kind(&field["kind"]), "filled": field["filled"] == true});
            element["field"] = kind;
            if let Some(checked) = field.get("checked").and_then(Value::as_bool) {
                element["field"]["checked"] = json!(checked);
            }
            let states = element["states"].as_array().cloned().unwrap_or_default();
            let more = better["states"].as_array().cloned().unwrap_or_default();
            let more = more
                .into_iter()
                .filter(|state| state == "checked" || state == "disabled");
            let states: Vec<Value> = more.chain(states).collect();
            if !states.is_empty() {
                element["states"] = json!(states);
            }
        }
        // The ids in a frame of another site are moved by the same number as that of this row.
        let moved = id.zip(better["id"].as_u64());
        let is_said = |word: &Value| {
            let text = one_spaced(word[0].as_str().unwrap_or(""));
            let row = moved.zip(word[1].as_u64());
            let row = row.and_then(|((id, local), at)| rows.get(&(id.checked_sub(local)? + at)));
            text.is_empty() || row.is_some_and(|said| said.iter().any(|said| said.contains(&text)))
        };
        // None of the page's own words is risky, unless an attribute points at them.
        if is_risky && better["given"].is_string() {
            continue;
        }
        let name = match better["words"].as_array() {
            Some(words) if words.iter().all(is_said) => {
                words.iter().filter_map(|word| word[0].as_str()).collect()
            }
            Some(_) => continue,
            None => better["given"].as_str().unwrap_or("").to_owned(),
        };
        let name = one_spaced(&name);
        let (mut room, mut cut) = (limits.max_name_chars, false);
        if !name.is_empty() && clean(&name, redactor.as_ref(), false) == name {
            element["name"] = json!(clamp(name, limits.max_name_chars, &mut room, &mut cut));
            named.extend(id.zip(element["name"].as_str().map(str::to_owned)));
            if element["text"] == element["name"]
                && let Some(element) = element.as_object_mut()
            {
                element.remove("text");
            }
        }
    }
    drop_repeated(elements, &named, &icons);
}

/// Takes the rows out whose one text is the name their parent just got, and pictures with a title that is not said.
fn drop_repeated(elements: &mut Vec<Value>, named: &HashMap<u64, String>, icons: &HashSet<u64>) {
    let parents = elements
        .iter()
        .filter_map(|e| e["parentBackendNodeId"].as_u64());
    let parents: HashSet<u64> = parents.collect();
    elements.retain(|e| {
        let id = e["backendNodeId"].as_u64();
        let name = e["parentBackendNodeId"]
            .as_u64()
            .and_then(|up| named.get(&up));
        let is_plain = matches!(e["role"].as_str(), Some("text" | "generic" | "img"))
            && e["field"].is_null()
            && e["omitted"].is_null()
            && e["states"]
                .as_array()
                .is_none_or(|all| all.iter().all(|state| state == "offscreen"));
        let mut said = [&e["text"], &e["name"]]
            .into_iter()
            .filter_map(Value::as_str);
        let first = said.next();
        let is_blank = first.is_none() && id.is_some_and(|id| icons.contains(&id));
        let repeats = name.is_some_and(|name| {
            first.is_some_and(|text| text == name) && said.all(|text| text == name)
        });
        !(is_plain && (repeats || is_blank) && id.is_none_or(|id| !parents.contains(&id)))
    });
}
