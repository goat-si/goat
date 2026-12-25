//! The library queries (`docs/design/artifacts-library.md`): filtered, sorted pages and facet counts
//! over 100,000 artifacts. Every page names its index, so a plan never falls back to a sort.

use std::collections::HashMap;

use goat2_contracts::{
    ARTIFACT_LIBRARY_DEFAULT_LIMIT, ARTIFACT_LIBRARY_MAX_LIMIT, ArtifactFacetCount,
    ArtifactFacetsValue, ArtifactPurpose, ArtifactQueryValue, ArtifactSearchIn, ArtifactSort,
    ArtifactSourceKind, ArtifactView,
};
use rusqlite::types::Value as Arg;

use super::schema_v5::title_key;
use super::{search, *};

/// Longest search text, in characters.
const MAX_QUERY_CHARS: usize = 200;
/// Longest cursor: a title key of 200 characters can grow 18 times under NFKC, written as hex.
const MAX_CURSOR_BYTES: usize = 32 * 1024;
const MAX_PROJECT_FACETS: usize = 50;
const CURSOR_PREFIX: &str = "q1.";

/// What a page or a facet count is limited to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryFilter {
    pub view: ArtifactView,
    pub query: Option<String>,
    pub search_in: ArtifactSearchIn,
    pub kind: Option<ArtifactKind>,
    pub purpose: Option<ArtifactPurpose>,
    pub project_id: Option<String>,
    pub thread_id: Option<ThreadId>,
    pub source_kind: Option<ArtifactSourceKind>,
}

impl Default for LibraryFilter {
    fn default() -> Self {
        Self {
            view: ArtifactView::All,
            query: None,
            search_in: ArtifactSearchIn::Title,
            kind: None,
            purpose: None,
            project_id: None,
            thread_id: None,
            source_kind: None,
        }
    }
}

/// One page of the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryQuery {
    pub filter: LibraryFilter,
    pub sort: ArtifactSort,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// SQL conditions and their arguments, in order.
#[derive(Default)]
struct Conditions {
    sql: Vec<&'static str>,
    args: Vec<Arg>,
}

impl Conditions {
    fn text(&mut self, sql: &'static str, value: impl Into<String>) {
        self.sql.push(sql);
        self.args.push(Arg::Text(value.into()));
    }
}

fn invalid(detail: &'static str) -> ArtifactStoreError {
    err(Code::InvalidRequest, detail)
}

/// The words a search asks for, in the form of `title_key`; empty when nothing is searched.
fn words(filter: &LibraryFilter) -> Vec<String> {
    let key = filter.query.as_deref().map(title_key).unwrap_or_default();
    let mut words: Vec<String> = key.split_whitespace().map(str::to_owned).collect();
    words.sort_unstable();
    words.dedup();
    words
}

fn check(filter: &LibraryFilter) -> Result<(), ArtifactStoreError> {
    let known = filter.view.is_known()
        && filter.search_in.is_known()
        && filter.kind.as_ref().is_none_or(ArtifactKind::is_known)
        && filter
            .purpose
            .as_ref()
            .is_none_or(ArtifactPurpose::is_known)
        && filter
            .source_kind
            .as_ref()
            .is_none_or(ArtifactSourceKind::is_known)
        && filter.project_id.as_deref().is_none_or(valid_scope)
        && filter
            .thread_id
            .as_ref()
            .is_none_or(|t| valid_scope(t.as_str()))
        && filter
            .query
            .as_ref()
            .is_none_or(|q| q.chars().count() <= MAX_QUERY_CHARS);
    if known {
        Ok(())
    } else {
        Err(invalid("invalid artifact library filter"))
    }
}

fn view_condition(view: &ArtifactView) -> &'static str {
    match view {
        ArtifactView::Starred => "starred = 1 AND archived_at_ms IS NULL",
        ArtifactView::Opened => "last_opened_at_ms IS NOT NULL AND archived_at_ms IS NULL",
        ArtifactView::Archived => "archived_at_ms IS NOT NULL",
        _ => "archived_at_ms IS NULL",
    }
}

/// The conditions no facet bucket leaves out: the search, the thread and the source.
fn shared_conditions(filter: &LibraryFilter, words: &[String]) -> Conditions {
    let mut out = Conditions::default();
    if let Some(thread) = &filter.thread_id {
        out.text("thread_id = ?", thread.as_str());
    }
    if let Some(source) = &filter.source_kind {
        out.text("source_kind = ?", source.as_str());
    }
    if filter.search_in == ArtifactSearchIn::Title {
        for word in words {
            out.text("instr(title_key, ?) > 0", word.as_str());
        }
    } else if !words.is_empty() {
        match search::match_expression(words) {
            Some(expression) => out.text(search::MATCHES, expression),
            None => out.sql.push("FALSE"),
        }
    }
    out
}

/// The index of a page: it gives the asked order, and carries the filters or is narrowed by one.
fn page_index(filter: &LibraryFilter, sort: &ArtifactSort, searched: bool) -> &'static str {
    match (sort, &filter.view) {
        (ArtifactSort::Title, _) => "lib_title",
        (ArtifactSort::Created, _) => "lib_created",
        (_, ArtifactView::Opened) => "lib_opened",
        (_, ArtifactView::Archived) => "lib_archived",
        _ if filter.thread_id.is_some() => "lib_thread",
        (_, ArtifactView::Starred) => "lib_starred",
        _ if filter.project_id.is_some() => "lib_project",
        _ if searched || filter.source_kind.is_some() => "lib_updated",
        _ => match (&filter.kind, &filter.purpose) {
            (Some(_), None) => "lib_kind",
            (None, Some(_)) => "lib_purpose",
            _ => "lib_updated",
        },
    }
}

/// The column a page is ordered by. `updated` is the view's own recency: when an artifact was
/// opened or archived in those views, when it changed in the others.
fn sort_column(filter: &LibraryFilter, sort: &ArtifactSort) -> &'static str {
    match (sort, &filter.view) {
        (ArtifactSort::Title, _) => "title_key",
        (ArtifactSort::Created, _) => "created_at_ms",
        (_, ArtifactView::Opened) => "last_opened_at_ms",
        (_, ArtifactView::Archived) => "archived_at_ms",
        _ => "updated_at_ms",
    }
}

/// 16 hex digits over everything that decides which rows a cursor walks, and in which order.
fn filter_hash(filter: &LibraryFilter, sort: &ArtifactSort, words: &[String]) -> String {
    let canonical = serde_json::json!([
        filter.view.as_str(),
        words,
        filter.search_in.as_str(),
        filter.kind.as_ref().map(ArtifactKind::as_str),
        filter.purpose.as_ref().map(ArtifactPurpose::as_str),
        filter.project_id,
        filter.thread_id.as_ref().map(ThreadId::as_str),
        filter.source_kind.as_ref().map(ArtifactSourceKind::as_str),
        sort.as_str(),
    ]);
    let mut hash = sha256_hex(canonical.to_string().as_bytes());
    hash.truncate(16);
    hash
}

fn encode_position(hash: &str, id: &str, value: &Arg) -> String {
    let value = match value {
        Arg::Integer(ms) => ms.to_string(),
        Arg::Text(text) => text.bytes().map(|b| format!("{b:02x}")).collect(),
        _ => String::new(),
    };
    format!("{CURSOR_PREFIX}{hash}.{id}.{value}")
}

fn decode_position(
    cursor: &str,
    hash: &str,
    by_title: bool,
) -> Result<(Arg, ArtifactId), ArtifactStoreError> {
    let bad = || invalid("invalid artifact library cursor");
    if cursor.len() > MAX_CURSOR_BYTES {
        return Err(bad());
    }
    let rest = cursor.strip_prefix(CURSOR_PREFIX).ok_or_else(bad)?;
    let (found, rest) = rest.split_once('.').ok_or_else(bad)?;
    if found != hash {
        return Err(invalid("the cursor belongs to another filter or sort"));
    }
    let (id, value) = rest.split_once('.').ok_or_else(bad)?;
    let id = ArtifactId::new(id);
    if !id.is_well_formed() {
        return Err(bad());
    }
    let value = if by_title {
        let bytes = unhex(value).ok_or_else(bad)?;
        Arg::Text(String::from_utf8(bytes).map_err(|_| bad())?)
    } else {
        if !value.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        Arg::Integer(value.parse().map_err(|_| bad())?)
    };
    Ok((value, id))
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .chunks_exact(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect()
}

/// The SQL of one page (one row more than `limit` tells whether another page follows).
pub(super) fn page_sql(
    query: &LibraryQuery,
    limit: u32,
) -> Result<(String, Vec<Arg>, String), ArtifactStoreError> {
    let filter = &query.filter;
    let words = words(filter);
    let hash = filter_hash(filter, &query.sort, &words);
    let mut conditions = shared_conditions(filter, &words);
    if let Some(kind) = &filter.kind {
        conditions.text("kind = ?", kind.as_str());
    }
    if let Some(purpose) = &filter.purpose {
        conditions.text("purpose = ?", purpose.as_str());
    }
    if let Some(project) = &filter.project_id {
        conditions.text("project_id = ?", project);
    }
    let by_title = query.sort == ArtifactSort::Title;
    let column = sort_column(filter, &query.sort);
    let (order, after) = if by_title {
        ("ASC", ">")
    } else {
        ("DESC", "<")
    };
    let mut text = format!(
        "SELECT {ARTIFACT_COLUMNS}, {column} FROM artifacts INDEXED BY {} WHERE {}",
        page_index(filter, &query.sort, !words.is_empty()),
        view_condition(&filter.view),
    );
    for condition in &conditions.sql {
        text.push_str(" AND ");
        text.push_str(condition);
    }
    let mut args = conditions.args;
    if let Some(cursor) = query.cursor.as_deref() {
        let (value, id) = decode_position(cursor, &hash, by_title)?;
        text.push_str(&format!(" AND ({column}, artifact_id) {after} (?, ?)"));
        args.push(value);
        args.push(Arg::Text(id.as_str().to_owned()));
    }
    text.push_str(&format!(
        " ORDER BY {column} {order}, artifact_id {order} LIMIT ?"
    ));
    args.push(Arg::Integer(i64::from(limit) + 1));
    Ok((text, args, hash))
}

/// The store revision, and whether this content search may miss artifacts not indexed yet.
fn state(conn: &Connection, filter: &LibraryFilter) -> Result<(u64, bool), ArtifactStoreError> {
    let (revision, behind): (i64, bool) = conn
        .prepare_cached("SELECT revision, search_docs < artifacts FROM store_totals")
        .and_then(|mut stmt| stmt.query_row([], |r| Ok((r.get(0)?, r.get(1)?))))
        .map_err(sql)?;
    let content = filter.search_in == ArtifactSearchIn::Content && !words(filter).is_empty();
    Ok((to_u64(revision), content && behind))
}

impl ArtifactStore {
    /// One page of the library and the store revision it was read at.
    pub fn query(&self, query: &LibraryQuery) -> Result<ArtifactQueryValue, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        let limit = query.limit.unwrap_or(ARTIFACT_LIBRARY_DEFAULT_LIMIT);
        check(&query.filter)?;
        if limit == 0 || limit > ARTIFACT_LIBRARY_MAX_LIMIT || !query.sort.is_known() {
            return Err(invalid("invalid artifact library query"));
        }
        let (text, args, hash) = page_sql(query, limit)?;
        let mut conn = self.reader()?;
        let tx = conn.transaction().map_err(sql)?;
        let mut rows: Vec<((ArtifactRecord, String), Arg)> = {
            let mut stmt = tx.prepare_cached(&text).map_err(sql)?;
            stmt.query_map(rusqlite::params_from_iter(args), |r| {
                Ok((row_to_artifact(r)?, r.get(ARTIFACT_COLUMN_COUNT)?))
            })
            .map_err(sql)?
            .collect::<Result<_, _>>()
            .map_err(sql)?
        };
        let (revision, indexing) = state(&tx, &query.filter)?;
        tx.finish().map_err(sql)?;
        let more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let next_cursor = rows
            .last()
            .filter(|_| more)
            .map(|((record, _), value)| encode_position(&hash, record.artifact_id.as_str(), value));
        let items = rows
            .into_iter()
            .map(|(row, _)| with_capabilities(row))
            .collect::<Result<_, _>>()?;
        Ok(ArtifactQueryValue {
            items,
            next_cursor,
            revision,
            indexing,
        })
    }

    /// How many artifacts each value of each filter would show. A bucket leaves its own filter out,
    /// so a person can switch to another value. One index scan counts all of them.
    pub fn facets(
        &self,
        filter: &LibraryFilter,
    ) -> Result<ArtifactFacetsValue, ArtifactStoreError> {
        let _permit = self.inner.reads.try_acquire()?;
        check(filter)?;
        let conditions = shared_conditions(filter, &words(filter));
        let mut text = String::from(
            "SELECT kind, purpose, project_id, starred, last_opened_at_ms IS NOT NULL, archived_at_ms IS NOT NULL FROM artifacts INDEXED BY lib_created",
        );
        for (n, condition) in conditions.sql.iter().enumerate() {
            text.push_str(if n == 0 { " WHERE " } else { " AND " });
            text.push_str(condition);
        }
        let mut conn = self.reader()?;
        let tx = conn.transaction().map_err(sql)?;
        let mut counts = Counts::default();
        {
            let mut stmt = tx.prepare_cached(&text).map_err(sql)?;
            let mut rows = stmt
                .query(rusqlite::params_from_iter(conditions.args))
                .map_err(sql)?;
            while let Some(row) = rows.next().map_err(sql)? {
                counts.add(filter, row).map_err(sql)?;
            }
        }
        let (revision, indexing) = state(&tx, filter)?;
        tx.finish().map_err(sql)?;
        Ok(counts.finish(revision, indexing))
    }
}

#[derive(Default)]
struct Counts {
    total: u64,
    views: [u64; 4],
    kinds: HashMap<String, u64>,
    purposes: HashMap<String, u64>,
    projects: HashMap<String, u64>,
}

const VIEWS: [ArtifactView; 4] = [
    ArtifactView::All,
    ArtifactView::Opened,
    ArtifactView::Starred,
    ArtifactView::Archived,
];

fn count(map: &mut HashMap<String, u64>, value: &str) {
    match map.get_mut(value) {
        Some(n) => *n += 1,
        None => {
            map.insert(value.to_owned(), 1);
        }
    }
}

/// Highest count first, then by value.
fn sorted(map: HashMap<String, u64>) -> Vec<ArtifactFacetCount> {
    let mut out: Vec<ArtifactFacetCount> = map
        .into_iter()
        .map(|(value, count)| ArtifactFacetCount { value, count })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.value.cmp(&b.value)));
    out
}

impl Counts {
    fn add(&mut self, filter: &LibraryFilter, row: &rusqlite::Row<'_>) -> rusqlite::Result<()> {
        let kind = row.get_ref(0)?.as_str()?;
        let purpose = row.get_ref(1)?.as_str()?;
        let project = row.get_ref(2)?.as_str_or_null()?;
        let (starred, opened, archived): (bool, bool, bool) =
            (row.get(3)?, row.get(4)?, row.get(5)?);
        let shows = |view: &ArtifactView| match view {
            ArtifactView::Archived => archived,
            ArtifactView::Starred => starred && !archived,
            ArtifactView::Opened => opened && !archived,
            _ => !archived,
        };
        let in_view = shows(&filter.view);
        let in_kind = filter.kind.as_ref().is_none_or(|k| k.as_str() == kind);
        let in_purpose = filter
            .purpose
            .as_ref()
            .is_none_or(|p| p.as_str() == purpose);
        let in_project = filter
            .project_id
            .as_deref()
            .is_none_or(|p| project == Some(p));
        if in_kind && in_purpose && in_project {
            for (n, view) in VIEWS.iter().enumerate() {
                self.views[n] += u64::from(shows(view));
            }
            self.total += u64::from(in_view);
        }
        if in_view && in_purpose && in_project {
            count(&mut self.kinds, kind);
        }
        if in_view && in_kind && in_project {
            count(&mut self.purposes, purpose);
        }
        if let Some(project) = project
            && in_view
            && in_kind
            && in_purpose
        {
            count(&mut self.projects, project);
        }
        Ok(())
    }

    fn finish(self, revision: u64, indexing: bool) -> ArtifactFacetsValue {
        let mut by_project = sorted(self.projects);
        by_project.truncate(MAX_PROJECT_FACETS);
        ArtifactFacetsValue {
            total: self.total,
            by_view: VIEWS
                .iter()
                .zip(self.views)
                .map(|(view, count)| ArtifactFacetCount {
                    value: view.as_str().to_owned(),
                    count,
                })
                .collect(),
            by_kind: sorted(self.kinds),
            by_purpose: sorted(self.purposes),
            by_project,
            revision,
            indexing,
        }
    }
}
