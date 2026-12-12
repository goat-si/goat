//! Packing the ranked order into the token budget and rendering it.
//!
//! The rendered size grows with every item added, so the largest prefix of the ranked order that
//! fits is found by binary search; the returned text's estimate never exceeds the budget.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::extract::FileTags;
use crate::rank::Item;

/// The deterministic token estimate of `text`: one token per four characters, rounded up.
pub fn estimate_tokens(text: &str) -> u32 {
    u32::try_from(text.chars().count().div_ceil(4)).unwrap_or(u32::MAX)
}

/// One mapped file as the renderer sees it.
pub(crate) struct RenderFile<'a> {
    pub(crate) rel: &'a str,
    pub(crate) tags: &'a FileTags,
}

/// The packed map.
pub(crate) struct Packed {
    pub(crate) text: String,
    pub(crate) tokens: u32,
    pub(crate) files: u32,
    pub(crate) symbols: u32,
    pub(crate) truncated: bool,
}

/// The largest prefix of `items` (after `max_files`) whose rendering fits `budget` tokens.
pub(crate) fn pack(
    files: &[RenderFile<'_>],
    items: &[Item],
    budget: u32,
    max_files: Option<u32>,
) -> Packed {
    let mut kept = Vec::with_capacity(items.len());
    let mut seen: HashSet<usize> = HashSet::new();
    let limit = max_files.map_or(usize::MAX, |m| m as usize);
    for item in items {
        if !seen.contains(&item.file) {
            if seen.len() >= limit {
                continue;
            }
            seen.insert(item.file);
        }
        kept.push(*item);
    }
    let dropped = kept.len() < items.len();
    // Each item renders at least one line of four characters or more, so no more than `budget` fit.
    let (mut lo, mut hi) = (0usize, kept.len().min(budget as usize));
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if estimate_tokens(&render(files, &kept[..mid]).0) <= budget {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let (text, files_shown, symbols) = render(files, &kept[..lo]);
    Packed {
        tokens: estimate_tokens(&text),
        text,
        files: files_shown,
        symbols,
        truncated: dropped || lo < kept.len(),
    }
}

/// The outline of `items`: files in order of their first item, each file's chosen definitions and
/// their containers in line order, members indented under containers.
fn render(files: &[RenderFile<'_>], items: &[Item]) -> (String, u32, u32) {
    let mut order: Vec<usize> = Vec::new();
    let mut chosen: HashMap<usize, BTreeSet<(u32, usize)>> = HashMap::new();
    for item in items {
        let set = chosen.entry(item.file).or_insert_with(|| {
            order.push(item.file);
            BTreeSet::new()
        });
        let defs = &files[item.file].tags.defs;
        let mut next = item.def;
        while let Some(k) = next {
            let Some(def) = defs.get(k) else {
                break;
            };
            if !set.insert((def.line, k)) {
                break;
            }
            next = def.parent.map(|p| p as usize);
        }
    }
    let mut out = String::new();
    let mut symbols = 0u32;
    for file in &order {
        let view = &files[*file];
        out.push_str(view.rel);
        out.push_str(":\n");
        for (_, k) in &chosen[file] {
            let def = &view.tags.defs[*k];
            let mut depth = 1;
            let mut parent = def.parent;
            while let Some(p) = parent {
                depth += 1;
                parent = view.tags.defs.get(p as usize).and_then(|d| d.parent);
            }
            for _ in 0..depth {
                out.push_str("  ");
            }
            if def.end_line > def.line {
                out.push_str(&format!("{}-{} ", def.line, def.end_line));
            } else {
                out.push_str(&format!("{} ", def.line));
            }
            out.push_str(&def.signature);
            out.push('\n');
            symbols += 1;
        }
    }
    let len = out.trim_end().len();
    out.truncate(len);
    (out, u32::try_from(order.len()).unwrap_or(u32::MAX), symbols)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Def, DefKind};

    fn def(name: &str, line: u32, parent: Option<u32>) -> Def {
        Def {
            name: name.into(),
            kind: DefKind::Function,
            line,
            end_line: line + 2,
            signature: format!("fn {name}()"),
            parent,
            graph: true,
        }
    }

    #[test]
    fn estimate_is_a_quarter_of_the_characters_rounded_up() {
        assert_eq!(estimate_tokens(""), 0);
        assert_eq!(estimate_tokens("abcd"), 1);
        assert_eq!(estimate_tokens("abcde"), 2);
        assert_eq!(estimate_tokens("éééé"), 1);
    }

    #[test]
    fn members_pull_in_their_container_and_the_budget_holds() {
        let tags = FileTags {
            defs: vec![
                def("Outer", 1, None),
                def("inner", 2, Some(0)),
                def("other", 9, None),
            ],
            ..FileTags::default()
        };
        let files = [RenderFile {
            rel: "a.rs",
            tags: &tags,
        }];
        let items = [
            Item {
                file: 0,
                def: Some(1),
            },
            Item {
                file: 0,
                def: Some(2),
            },
        ];
        let all = pack(&files, &items, 8192, None);
        assert_eq!(
            all.text,
            "a.rs:\n  1-3 fn Outer()\n    2-4 fn inner()\n  9-11 fn other()"
        );
        assert_eq!((all.files, all.symbols, all.truncated), (1, 3, false));
        let small = pack(&files, &items, 11, None);
        assert!(small.tokens <= 11 && small.truncated);
        assert_eq!(small.text, "a.rs:\n  1-3 fn Outer()\n    2-4 fn inner()");
        let none = pack(&files, &items, 1, None);
        assert_eq!((none.text.as_str(), none.tokens), ("", 0));
    }
}
