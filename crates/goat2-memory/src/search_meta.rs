//! Frontmatter metadata lane for `memory.search`: a page's `title`, `aliases` and `tags` are
//! never chunked or embedded, so a query by a page's human name or alias would otherwise only
//! find body text. [parse_page_meta] reads them and [match_page_meta] grades a query against them;
//! `run_hybrid_search_v2` turns the grade into an extra ranked lane plus a score multiplier.

use unicode_normalization::UnicodeNormalization;

use std::collections::BTreeMap;

use goat2_contracts::MemoryFileKind;

/// Names and tags declared in a page's YAML frontmatter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageMeta {
    /// Normalized `title` and `aliases` values.
    pub names: Vec<String>,
    /// Normalized `tags` values.
    pub tags: Vec<String>,
    /// True for a part or history page (`parent:` set): it shares its parent's name, so it gets a
    /// smaller boost than the page itself.
    pub is_member: bool,
}

/// How well a query matches a page's metadata (ordered weakest to strongest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MetaMatch {
    /// One query token matches a token of a title or alias.
    NameToken,
    /// A query token equals a tag.
    Tag,
    /// Every query token matches a token of one title or alias.
    AllTokensInName,
    /// The whole query is a title or alias.
    ExactName,
}

impl MetaMatch {
    /// Score multiplier for a matched page; part/history pages get half the extra boost.
    pub fn boost(self, is_member: bool) -> f32 {
        let full = match self {
            Self::ExactName => 3.0,
            Self::AllTokensInName => 2.0,
            Self::Tag => 1.5,
            Self::NameToken => 1.3,
        };
        if is_member {
            1.0 + (full - 1.0) / 2.0
        } else {
            full
        }
    }
}

/// NFC, lowercase, non-alphanumeric separators (spaces, hyphens, underscores, parentheses,
/// slashes, punctuation) collapsed to single spaces so parenthesized/punctuated titles like
/// `Minjun Park (박민준)` tokenize cleanly into `["minjun", "park", "박민준"]`.
pub fn normalize_meta_text(s: &str) -> String {
    let lower = s.nfc().collect::<String>().to_lowercase();
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn unquote(s: &str) -> &str {
    let t = s.trim();
    let t = t
        .strip_prefix('"')
        .and_then(|x| x.strip_suffix('"'))
        .unwrap_or(t);
    t.strip_prefix('\'')
        .and_then(|x| x.strip_suffix('\''))
        .unwrap_or(t)
        .trim()
}

fn push_values(raw: &str, out: &mut Vec<String>) {
    let raw = raw.trim();
    let inner = raw
        .strip_prefix('[')
        .and_then(|x| x.strip_suffix(']'))
        .unwrap_or(raw);
    for part in inner.split(',') {
        let v = normalize_meta_text(unquote(part));
        if !v.is_empty() && !out.contains(&v) {
            out.push(v);
        }
    }
}

/// Reads `title`, `aliases`/`alias` and `tags`/`tag` from leading YAML frontmatter. Values may be
/// scalars, comma lists, `[a, b]` flow lists or `- item` block lists. `None` without
/// frontmatter or when it declares none of them.
pub fn parse_page_meta(content: &str) -> Option<PageMeta> {
    let mut lines = content.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut meta = PageMeta::default();
    let mut list_key: Option<&'static str> = None;
    let mut closed = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            closed = true;
            break;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| (trimmed == "-").then_some(""))
            && list_key.is_some()
        {
            match list_key {
                Some("names") => push_values(item, &mut meta.names),
                Some("tags") => push_values(item, &mut meta.tags),
                _ => {}
            }
            continue;
        }
        list_key = None;
        let Some((k, v)) = trimmed.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let target = match key.as_str() {
            "title" => {
                let v = normalize_meta_text(unquote(v));
                if !v.is_empty() && !meta.names.contains(&v) {
                    meta.names.push(v);
                }
                continue;
            }
            "parent" => {
                meta.is_member = !v.trim().is_empty();
                continue;
            }
            "aliases" | "alias" => "names",
            "tags" | "tag" => "tags",
            _ => continue,
        };
        if v.trim().is_empty() {
            list_key = Some(target);
        } else if target == "names" {
            push_values(v, &mut meta.names);
        } else {
            push_values(v, &mut meta.tags);
        }
    }
    (closed && (!meta.names.is_empty() || !meta.tags.is_empty())).then_some(meta)
}

fn token_matches(name_token: &str, query_token: &str) -> bool {
    name_token == query_token
        || (query_token.chars().count() >= 2 && name_token.starts_with(query_token))
}

/// Grades `meta` against a query: `query_norm` is [normalize_meta_text] of the raw query and
/// `tokens` its substantive (stopword-free, lowercase) tokens.
pub fn match_page_meta(meta: &PageMeta, query_norm: &str, tokens: &[String]) -> Option<MetaMatch> {
    if tokens.is_empty() {
        return None;
    }
    let tokens: Vec<String> = tokens.iter().map(|t| normalize_meta_text(t)).collect();
    let mut best: Option<MetaMatch> = None;
    let mut raise = |m: MetaMatch| {
        if best.is_none_or(|b| m > b) {
            best = Some(m);
        }
    };
    for name in &meta.names {
        if !query_norm.is_empty() && name == query_norm {
            raise(MetaMatch::ExactName);
            continue;
        }
        let name_tokens: Vec<&str> = name.split(' ').collect();
        let hits = tokens
            .iter()
            .filter(|t| name_tokens.iter().any(|n| token_matches(n, t)))
            .count();
        if hits == tokens.len() {
            raise(MetaMatch::AllTokensInName);
        } else if hits > 0 {
            raise(MetaMatch::NameToken);
        }
    }
    if tokens.iter().any(|t| meta.tags.iter().any(|tag| tag == t)) {
        raise(MetaMatch::Tag);
    }
    best
}

/// The metadata lane of one search: matched pages ranked strongest first (with the chunk that
/// represents each page) and the multiplier for every chunk of a matched page.
#[derive(Debug, Default)]
pub struct MetaLane {
    /// `(grade, representative chunk index)`, strongest grade first, then path order.
    pub ranked: Vec<(MetaMatch, usize)>,
    pub boost_by_path: BTreeMap<String, f32>,
}

impl MetaLane {
    /// `docs` yields `(path, kind, content, representative chunk)` for every scanned, eligible
    /// page; episodic shards and views are skipped (their frontmatter is generated).
    pub fn build<'a>(
        docs: impl Iterator<Item = (&'a str, MemoryFileKind, &'a str, Option<usize>)>,
        query_norm: &str,
        tokens: &[String],
    ) -> Self {
        let mut lane = Self::default();
        if tokens.is_empty() {
            return lane;
        }
        let mut ranked: Vec<(MetaMatch, &str, usize)> = Vec::new();
        for (path, kind, content, representative) in docs {
            if kind == MemoryFileKind::Episodic {
                continue;
            }
            let Some(meta) = parse_page_meta(content) else {
                continue;
            };
            let Some(grade) = match_page_meta(&meta, query_norm, tokens) else {
                continue;
            };
            lane.boost_by_path
                .insert(path.to_owned(), grade.boost(meta.is_member));
            if let Some(cidx) = representative {
                ranked.push((grade, path, cidx));
            }
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        lane.ranked = ranked.into_iter().map(|(g, _, c)| (g, c)).collect();
        lane
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_scalar_flow_and_block_lists() {
        let doc = "---\nid: 01ABC\ntitle: \"Lidge Portal\"\naliases: [lidge, 'LP']\ntags:\n  - infra\n  - Deploy_Tools\n---\n\n## Current\n- x\n";
        let m = parse_page_meta(doc).unwrap();
        assert_eq!(m.names, ["lidge portal", "lidge", "lp"]);
        assert_eq!(m.tags, ["infra", "deploy tools"]);
        assert!(!m.is_member);
        let part = "---\ntitle: Lidge Portal (part 2)\nparent: projects/lidge.md\n---\n";
        assert!(parse_page_meta(part).unwrap().is_member);
        assert!(parse_page_meta("## Current\n- title: no frontmatter\n").is_none());
        assert!(parse_page_meta("---\ntitle: unterminated\n").is_none());
        assert!(parse_page_meta("---\nid: 1\n---\n").is_none());
        let ko = parse_page_meta("---\ntitle: 배포 가이드\naliases: 고트 배포\n---\n").unwrap();
        assert_eq!(ko.names, ["배포 가이드", "고트 배포"]);
    }

    #[test]
    fn grades_exact_all_tag_and_token_matches() {
        let m =
            parse_page_meta("---\ntitle: Lidge Portal\naliases: lp-console\ntags: [infra]\n---\n")
                .unwrap();
        let g = |q: &str, t: &[&str]| match_page_meta(&m, &normalize_meta_text(q), &toks(t));
        assert_eq!(
            g("Lidge portal", &["lidge", "portal"]),
            Some(MetaMatch::ExactName)
        );
        assert_eq!(g("lp console", &["console"]), Some(MetaMatch::ExactName));
        assert_eq!(
            g("console docs for lp", &["console"]),
            Some(MetaMatch::AllTokensInName)
        );
        assert_eq!(
            g("portal outage", &["portal", "outage"]),
            Some(MetaMatch::NameToken)
        );
        assert_eq!(
            g("infra budget", &["infra", "budget"]),
            Some(MetaMatch::Tag)
        );
        assert_eq!(g("unrelated", &["unrelated"]), None);
        assert_eq!(g("", &[]), None);
        assert!(MetaMatch::ExactName.boost(false) > MetaMatch::ExactName.boost(true));
        assert!(MetaMatch::ExactName.boost(true) > 1.0);
    }

    #[test]
    fn parenthesized_korean_frontmatter_title_matches_meta_and_hybrid_search() {
        let doc = "---\nid: 01JMETA000000000000000001\nkind: person\ntitle: Minjun Park (박민준)\n---\n\n## Current\n- Senior advisor on hardware architecture.\n";
        let m = parse_page_meta(doc).expect("meta");
        assert_eq!(m.names, ["minjun park 박민준"]);
        assert_eq!(
            match_page_meta(&m, &normalize_meta_text("박민준"), &toks(&["박민준"])),
            Some(MetaMatch::AllTokensInName)
        );
        assert_eq!(
            match_page_meta(&m, &normalize_meta_text("Minjun"), &toks(&["minjun"])),
            Some(MetaMatch::AllTokensInName)
        );

        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::MemoryStore::open(dir.path(), "dev-1").unwrap();
        store
            .write_file(crate::EditRequest {
                path: "entities/minjun-park.md".into(),
                content: doc.into(),
                base_revision: None,
                require_base_if_exists: false,
                allow_shrink: false,
                actor: "test".into(),
                source: None,
            })
            .unwrap();
        let res = store
            .search_v2(
                crate::search::HybridSearchV2Request {
                    query: "박민준".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert!(
            res.hits.iter().any(|h| h.path == "entities/minjun-park.md"),
            "frontmatter-only Korean name in parentheses must match hybrid search: {:?}",
            res.hits
        );
    }
}
