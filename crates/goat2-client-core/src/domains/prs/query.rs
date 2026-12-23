// Parity-Pair: packages/goat2-client/src/shared/pullRequestQuery.ts
//! The pull request list's search grammar.
//!
//! Ported from `packages/goat2-client/src/shared/pullRequestQuery.ts` (qualifiers, menu filters),
//! `packages/contracts/src/pullRequestAuthorFilter.ts` (`author:me`) and
//! `apps/web/src/forge/pullRequestSearch.logic.ts` (`repo:` / `org:` scopes). Lengths count UTF-16
//! units as they do there; a cut never splits a character.

use std::ops::Range;

const MAX_QUALIFIER_VALUES: usize = 10;
const MAX_QUALIFIER_LENGTH: usize = 200;
const MAX_TEXT_LENGTH: usize = 200;
const MAX_REPOSITORIES: usize = 25;
const MAX_ORGANIZATIONS: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrDraftFilter {
    Only,
    Hide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrReviewFilter {
    Approved,
    ChangesRequested,
    ReviewRequired,
    /// `review:none`.
    NoReviews,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrChecksFilter {
    Passing,
    Failing,
}

/// The filters a query or the Filters menu carries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrListFilters {
    pub draft: Option<PrDraftFilter>,
    pub review: Option<PrReviewFilter>,
    pub checks: Option<PrChecksFilter>,
    /// A pull request matches when it has at least one label of every group.
    pub labels: Vec<Vec<String>>,
    pub excluded_labels: Vec<String>,
    pub author: Option<String>,
}

/// A typed query split into free text and filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedPrQuery {
    pub text: String,
    pub filters: PrListFilters,
}

/// The query and stored menu filters after a menu choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrFilterChange {
    pub query: String,
    pub filters: PrListFilters,
}

/// A cross-repository search box split into its scopes and free text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedPrSearchText {
    pub query: Option<String>,
    pub repositories: Vec<String>,
    pub organizations: Vec<String>,
}

/// JavaScript's `\s`: Unicode white space plus the byte order mark, without NEL.
fn is_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// The first `max` UTF-16 units of `text`, without half a surrogate pair.
fn cut(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

/// Runs of characters that are not separators, where a closed quote may hold any character. An
/// unclosed quote ends the run and is skipped (`/(?:[^\s"]|"[^"]*")+/g`).
fn quoted_runs(text: &str, separator: impl Fn(char) -> bool) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let mut start = None;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let next = at + c.len_utf8();
        let closing = (c == '"')
            .then(|| text[next..].find('"').map(|offset| next + offset + 1))
            .flatten();
        if closing.is_none() && (c == '"' || separator(c)) {
            runs.extend(start.take().map(|from| from..at));
            at = next;
        } else {
            start.get_or_insert(at);
            at = closing.unwrap_or(next);
        }
    }
    runs.extend(start.map(|from| from..text.len()));
    runs
}

fn query_tokens(query: &str) -> Vec<Range<usize>> {
    quoted_runs(query, is_space)
}

fn unquoted(raw: &str) -> String {
    trim(&raw.replace('"', "")).to_owned()
}

fn split_list(raw: &str) -> Vec<String> {
    quoted_runs(raw, |c| c == ',')
        .into_iter()
        .map(|part| unquoted(&raw[part]))
        .filter(|part| !part.is_empty())
        .collect()
}

fn bounded_names(names: Vec<String>) -> Vec<String> {
    names
        .iter()
        .take(MAX_QUALIFIER_VALUES)
        .map(|name| trim(cut(name, MAX_QUALIFIER_LENGTH)).to_owned())
        .filter(|name| !name.is_empty())
        .collect()
}

struct Qualifier<'a> {
    negated: bool,
    key: &'a str,
    raw: &'a str,
}

/// `-?key:value` where the key starts with a letter and the value stays on one line.
fn qualifier(token: &str) -> Option<Qualifier<'_>> {
    let (negated, rest) = match token.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, token),
    };
    let (key, raw) = rest.split_once(':')?;
    let named = key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    let one_line = !raw.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
    (named && one_line).then_some(Qualifier { negated, key, raw })
}

/// `me` and `@me` both name the viewer; logins are case-insensitive.
fn author_key(login: &str) -> String {
    let key = login.to_lowercase();
    if key == "@me" { "me".to_owned() } else { key }
}

#[derive(Default)]
struct QueryReader {
    filters: PrListFilters,
    /// Two different logins were named: GitHub ORs them, the list carries one.
    author_conflict: bool,
}

impl QueryReader {
    fn add_labels(&mut self, negated: bool, names: Vec<String>) -> bool {
        if names.is_empty() {
            return false;
        }
        if negated {
            self.filters.excluded_labels.extend(names);
        } else {
            self.filters.labels.push(names);
        }
        true
    }

    fn add_author(&mut self, value: &str) {
        let login = trim(cut(value, MAX_QUALIFIER_LENGTH)).to_owned();
        match &self.filters.author {
            _ if self.author_conflict => {}
            None => self.filters.author = Some(login),
            Some(author) if author_key(author) == author_key(&login) => {}
            Some(_) => {
                self.author_conflict = true;
                self.filters.author = None;
            }
        }
    }

    /// Whether `token` is a filter; a token that is not one stays in the free text.
    fn consume(&mut self, token: &str) -> bool {
        let Some(Qualifier { negated, key, raw }) = qualifier(token) else {
            return false;
        };
        let value = unquoted(raw);
        if value.is_empty() {
            return false;
        }
        let lower = value.to_lowercase();
        match key.to_ascii_lowercase().as_str() {
            "label" => self.add_labels(negated, bounded_names(split_list(raw))),
            "author" if negated => false,
            "author" => {
                self.add_author(&value);
                true
            }
            "draft" => {
                let only = match lower.as_str() {
                    "true" => !negated,
                    "false" => negated,
                    _ => return false,
                };
                self.filters.draft = Some(if only {
                    PrDraftFilter::Only
                } else {
                    PrDraftFilter::Hide
                });
                true
            }
            "review" => {
                let review = match lower.as_str() {
                    _ if negated => return false,
                    "approved" => PrReviewFilter::Approved,
                    "changes_requested" | "changes-requested" => PrReviewFilter::ChangesRequested,
                    "required" | "review-required" => PrReviewFilter::ReviewRequired,
                    "none" => PrReviewFilter::NoReviews,
                    _ => return false,
                };
                self.filters.review = Some(review);
                true
            }
            "status" | "checks" => {
                let checks = match lower.as_str() {
                    _ if negated => return false,
                    "success" | "passing" => PrChecksFilter::Passing,
                    "failure" | "failing" => PrChecksFilter::Failing,
                    _ => return false,
                };
                self.filters.checks = Some(checks);
                true
            }
            // GitHub's own search qualifiers, not labels: the list sets scope and order itself.
            "is" | "archived" | "state" | "repo" | "org" | "user" | "sort" => true,
            "type" if !negated && lower == "pr" => true,
            // A pasted link stays text.
            _ if value.starts_with('/') => false,
            // Any other key is almost always a namespaced label such as `size:XL`.
            _ => {
                let namespace = format!("{key}:");
                let names = split_list(&format!("{namespace}{raw}"))
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| {
                        if index == 0 || name.contains(':') {
                            name
                        } else {
                            format!("{namespace}{name}")
                        }
                    })
                    .enumerate()
                    .filter(|(index, name)| *index > 0 || *name != namespace)
                    .map(|(_, name)| name)
                    .collect();
                self.add_labels(negated, bounded_names(names))
            }
        }
    }
}

/// Split a typed query into free text and the filters its qualifiers name.
pub fn parse_pull_request_query(raw: &str) -> ParsedPrQuery {
    let mut reader = QueryReader::default();
    let mut words = Vec::new();
    for token in query_tokens(raw) {
        let token = &raw[token];
        if !reader.consume(token) {
            words.push(token);
        }
    }
    let mut filters = reader.filters;
    filters.labels.truncate(MAX_QUALIFIER_VALUES);
    filters.excluded_labels.truncate(MAX_QUALIFIER_VALUES);
    ParsedPrQuery {
        text: trim(cut(&words.join(" "), MAX_TEXT_LENGTH)).to_owned(),
        filters,
    }
}

/// What the Filters menu shows: a typed draft, review or checks qualifier replaces its own value.
pub fn pull_request_menu_filters(typed: &PrListFilters, menu: &PrListFilters) -> PrListFilters {
    PrListFilters {
        draft: typed.draft.or(menu.draft),
        review: typed.review.or(menu.review),
        checks: typed.checks.or(menu.checks),
        ..menu.clone()
    }
}

/// Apply a menu choice. A typed qualifier the choice replaces leaves the query, where it would keep
/// outranking the menu.
pub fn apply_pull_request_filter_change(
    query: &str,
    menu: &PrListFilters,
    next: &PrListFilters,
) -> PrFilterChange {
    let typed = parse_pull_request_query(query).filters;
    let shown = pull_request_menu_filters(&typed, menu);
    let draft_changed = next.draft != shown.draft;
    let review_changed = next.review != shown.review;
    let checks_changed = next.checks != shown.checks;
    let replaces = |filters: &PrListFilters| {
        (draft_changed && filters.draft.is_some())
            || (review_changed && filters.review.is_some())
            || (checks_changed && filters.checks.is_some())
    };
    let query = if replaces(&typed) {
        // Cut by source span so text the tokenizer skips, like an unclosed quote, stays as typed.
        let mut rest = query.to_owned();
        for token in query_tokens(query).into_iter().rev() {
            if replaces(&parse_pull_request_query(&query[token.clone()]).filters) {
                let tail = rest.split_off(token.end);
                rest.truncate(token.start);
                rest.push_str(tail.trim_start_matches(is_space));
            }
        }
        trim(&rest).to_owned()
    } else {
        query.to_owned()
    };
    PrFilterChange {
        query,
        filters: PrListFilters {
            draft: if draft_changed {
                next.draft
            } else {
                menu.draft
            },
            review: if review_changed {
                next.review
            } else {
                menu.review
            },
            checks: if checks_changed {
                next.checks
            } else {
                menu.checks
            },
            ..next.clone()
        },
    }
}

/// The login an author filter names: `me` and `@me` are the signed-in viewer when known.
pub fn resolve_pull_request_author(author: &str, viewer: Option<&str>) -> String {
    let author = trim(author);
    match viewer {
        Some(viewer) if author_key(author) == "me" && !trim(viewer).is_empty() => viewer.to_owned(),
        _ => author.to_owned(),
    }
}

fn is_repository(value: &str) -> bool {
    let part = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    value
        .split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

fn is_organization(value: &str) -> bool {
    value.len() <= 39
        && value.starts_with(|c: char| c.is_ascii_alphanumeric())
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn push_unique(list: &mut Vec<String>, value: &str, max: usize) {
    if list.len() < max && !list.iter().any(|known| known.eq_ignore_ascii_case(value)) {
        list.push(value.to_owned());
    }
}

/// Split a cross-repository search into `repo:owner/name`, `org:login` (or `owner:login`) and free
/// text. A scope that is not a valid repository or login stays text.
pub fn parse_pull_request_search_text(raw: &str) -> ParsedPrSearchText {
    let mut parsed = ParsedPrSearchText::default();
    let mut words = Vec::new();
    for word in raw.split(is_space).filter(|word| !word.is_empty()) {
        let (key, value) = word.split_once(':').unwrap_or(("", word));
        match key.to_ascii_lowercase().as_str() {
            "repo" if is_repository(value) => {
                push_unique(&mut parsed.repositories, value, MAX_REPOSITORIES);
            }
            "org" | "owner" if is_organization(value) => {
                push_unique(&mut parsed.organizations, value, MAX_ORGANIZATIONS);
            }
            _ => words.push(word),
        }
    }
    let query = trim(cut(&words.join(" "), MAX_TEXT_LENGTH)).to_owned();
    parsed.query = (!query.is_empty()).then_some(query);
    parsed
}
