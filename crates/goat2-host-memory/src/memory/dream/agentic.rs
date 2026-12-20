//! Sandboxed multi-turn Agentic Dreaming runner contract, staged memory-only tool sandbox,
//! garbage-in episodic hygiene, and cleanroom 4-phase consolidation prompts.
//!
//! Unlike the single-turn `DreamSemanticConsolidator`, an Agentic Dreaming session can inspect
//! existing pages (`memory_list`, `memory_search`, `memory_read`), compare new episodic facts
//! against existing `## Current` knowledge, move superseded facts into `## History` with explicit
//! provenance (`YYYY-MM-DD`, `thread:<id>`), condense L1 (`USER.md <= 2,000`, `MEMORY.md <= 2,500`),
//! and receive immediate feedback from GOAT 2's claim-level diff gate, secret scanner, and
//! anti-junk slug rules without ever touching live disk before Stage 3/4 transactional commit.

use std::sync::atomic::AtomicU32;

use goat2_contracts::limits::MEMORY_PAGE_MAX_BYTES;
use goat2_memory::parts::{FamilyMember, list_family_members, parse_member_path};
use goat2_memory::search::HybridSearchV2Request;
use serde_json::{Value, json};

use super::*;

#[path = "agentic_patch.rs"]
mod agentic_patch;
pub use agentic_patch::{MemoryMoveToHistory, MemoryPatchRequest, MemoryTextEdit};
use agentic_patch::{apply_memory_patch, normalize_markdown_trailing_newline, scrub_secret_lines};

/// Default maximum agent turns/steps for one Agentic Dreaming run.
pub const DREAM_AGENTIC_MAX_TURNS: u32 = 12;
/// Default maximum sandboxed memory tool calls per Agentic Dreaming run.
pub const DREAM_AGENTIC_MAX_TOOL_CALLS: u32 = 40;
/// Default maximum distinct memory files modified in one Agentic Dreaming run.
pub const DREAM_AGENTIC_MAX_FILES_MODIFIED: usize = 24;
/// Default wall-clock timeout for one Agentic Dreaming run (seconds).
pub const DREAM_AGENTIC_DEFAULT_TIMEOUT_SECS: u64 = 180;

/// Allowed top-level taxonomy folders for Dreaming topic pages.
const ALLOWED_TAXONOMY_DIRS: &[&str] = &[
    "entities",
    "playbooks",
    "work",
    "projects",
    "concepts",
    "tasks",
    "people",
    "companies",
    "sites",
    "agent",
    "machines",
];

/// Junk / sentence-fragment slugs that deterministic or hasty models must never create.
const JUNK_SLUG_STOPWORDS: &[&str] = &[
    "할-수-있",
    "할수있",
    "있는",
    "하는",
    "합니다",
    "입니다",
    "했습니다",
    "확인",
    "완료",
    "진행",
    "수정",
    "테스트",
    "작업",
    "정리",
    "요약",
    "메모",
    "노트",
    "기타",
    "임시",
    "temp",
    "tmp",
    "misc",
    "other",
    "unknown",
    "untitled",
    "general",
    "notes",
    "note",
    "todo",
];

/// Hard execution bounds enforced on every multi-turn Agentic Dreaming run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgenticDreamBounds {
    pub max_turns: u32,
    pub max_tool_calls: u32,
    pub max_files_modified: usize,
    pub timeout: Duration,
}

impl Default for AgenticDreamBounds {
    fn default() -> Self {
        Self {
            max_turns: DREAM_AGENTIC_MAX_TURNS,
            max_tool_calls: DREAM_AGENTIC_MAX_TOOL_CALLS,
            max_files_modified: DREAM_AGENTIC_MAX_FILES_MODIFIED,
            timeout: Duration::from_secs(DREAM_AGENTIC_DEFAULT_TIMEOUT_SECS),
        }
    }
}

/// Sanitized, garbage-filtered episodic entry handed to the Agentic Dreaming session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgenticEpisodicDigest {
    pub entry_id: String,
    pub observed_date: String,
    pub provenance: String,
    pub is_user: bool,
    pub scope: String,
    pub project_key: Option<String>,
    pub thread_id: Option<String>,
    pub bullets: Vec<String>,
}

/// One memory file edit staged in-memory by the Agentic Dreaming session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedAgentEdit {
    pub path: String,
    pub is_l1: bool,
    pub base_content: String,
    pub base_revision: Option<String>,
    pub base_sha256: String,
    pub new_content: String,
    pub summary: String,
}

/// Request handed to a [`DreamAgenticRunner`].
#[derive(Clone)]
pub struct AgenticDreamRequest {
    pub run_id: String,
    pub tier: DreamExecutionTier,
    pub pinned_options: Option<Vec<goat2_contracts::ProviderOptionSelection>>,
    pub today: String,
    pub bounds: AgenticDreamBounds,
    pub entries: Vec<AgenticEpisodicDigest>,
    pub user_l1_chars: usize,
    pub rules_l1_chars: usize,
    pub sandbox: Arc<DreamMemorySandbox>,
    /// True during the one-time legacy store cleanup migration (`cleanupMigrationVersion: 0 -> 1`).
    pub cleanup_migration_mode: bool,
    /// Existing pages flagged for audit during the one-time legacy cleanup migration.
    pub cleanup_flagged_pages: Vec<String>,
    /// Shared cancellation flag set by [`MemoryDreamEngine::cancel_current_dream`].
    pub cancel_flag: Arc<AtomicBool>,
    /// Notifier woken immediately when [`MemoryDreamEngine::cancel_current_dream`] is called.
    pub cancel_notify: Arc<tokio::sync::Notify>,
}

/// Telemetry and staged edits returned by a completed Agentic Dreaming session.
#[derive(Debug, Clone, Default)]
pub struct AgenticDreamOutput {
    pub staged_edits: Vec<StagedAgentEdit>,
    pub turns: u32,
    pub tool_calls: u32,
    pub duration_ms: u64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub summary: Option<String>,
}

impl AgenticDreamOutput {
    /// Formats a concise human-readable telemetry summary for UI & history logs.
    pub fn usage_summary(&self) -> String {
        let secs = (self.duration_ms as f64) / 1000.0;
        let mut parts = vec![
            format!(
                "{} {}",
                self.turns.max(1),
                if self.turns.max(1) == 1 {
                    "turn"
                } else {
                    "turns"
                }
            ),
            format!("{secs:.1}s"),
        ];
        if self.tool_calls > 0 {
            parts.push(format!("{} tools", self.tool_calls));
        }
        if let (Some(inp), Some(out)) = (self.input_tokens, self.output_tokens)
            && (inp > 0 || out > 0)
        {
            parts.push(format!(
                "{} in / {} out",
                format_compact_tokens(inp),
                format_compact_tokens(out)
            ));
        }
        parts.join(" · ")
    }
}

fn format_compact_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Host-wired runner that executes a multi-turn sandboxed Agentic Dreaming session against an
/// authenticated GOAT 2 provider.
#[async_trait]
pub trait DreamAgenticRunner: Send + Sync {
    /// Returns `true` when this runner can execute real provider sessions (false for the default
    /// no-op runner in unit-only environments).
    fn is_configured(&self) -> bool {
        true
    }

    async fn run_agentic_dream(
        &self,
        req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError>;
}

/// Default unconfigured runner (keeps standalone `MemoryDreamEngine` deterministic until the host
/// wires the real sandboxed session runner).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopDreamAgenticRunner;

#[async_trait]
impl DreamAgenticRunner for NoopDreamAgenticRunner {
    fn is_configured(&self) -> bool {
        false
    }

    async fn run_agentic_dream(
        &self,
        _req: AgenticDreamRequest,
    ) -> Result<AgenticDreamOutput, DreamSemanticError> {
        Err(DreamSemanticError::ModelFailure {
            reason: "agentic_runner_not_configured".to_owned(),
        })
    }
}

/// Returns `true` if `slug` is a clean, meaningful taxonomy file stem (rejects fragments,
/// Korean verb endings like `할-수-있`, whitespace/control chars, and overly short/long slugs).
pub fn is_clean_taxonomy_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    let chars = trimmed.chars().count();
    if !(2..=64).contains(&chars) {
        return false;
    }
    if trimmed.starts_with('.')
        || trimmed.starts_with('-')
        || trimmed.ends_with('-')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if JUNK_SLUG_STOPWORDS.contains(&lower.as_str()) {
        return false;
    }
    // Reject dangling Korean sentence fragments / verb stems (e.g. `할-수-있`, `볼-수-있`).
    const BAD_KO_ENDINGS: &[&str] = &[
        "-있",
        "-없",
        "-하",
        "-되",
        "-했",
        "-할",
        "-한",
        "-하는",
        "-있는",
        "-없는",
        "-합니다",
        "-입니다",
        "-습니다",
        "-세요",
        "-까요",
        "-네요",
        "-군요",
    ];
    if BAD_KO_ENDINGS.iter().any(|suffix| lower.ends_with(suffix)) {
        return false;
    }
    // Must contain at least two alphanumeric characters (ASCII or Unicode letter/digit).
    let alnum_count = trimmed.chars().filter(|c| c.is_alphanumeric()).count();
    alnum_count >= 2
}

/// Validates that `path` is an allowed memory consolidation target (never hidden/system/traversal,
/// never episodic/bots/threads/conflicts/forgotten.jsonl/TAXONOMY.md, clean taxonomy slug).
pub fn validate_dream_target_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > 180 {
        return Err("path must be 1..=180 bytes".to_owned());
    }
    if path.starts_with('/')
        || path.starts_with('.')
        || path.contains("..")
        || path.contains('\\')
        || path.chars().any(char::is_control)
    {
        return Err(format!("disallowed path syntax: {path}"));
    }
    if path == "USER.md" || path == "MEMORY.md" {
        return Ok(());
    }
    if matches!(path, "TAXONOMY.md" | "forgotten.jsonl") {
        return Err(format!("path is read-only for dreaming: {path}"));
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return Err(format!(
            "target path must be USER.md, MEMORY.md, <category>/<slug>.md, or <category>/<slug>/<part>.md: {path}"
        ));
    }
    let dir = parts[0];
    if !ALLOWED_TAXONOMY_DIRS.contains(&dir) {
        return Err(format!(
            "top-level directory '{dir}' is not in the allowed taxonomy ({})",
            ALLOWED_TAXONOMY_DIRS.join(", ")
        ));
    }
    let Some(&file_name) = parts.last() else {
        return Err(format!("invalid memory page path: {path}"));
    };
    let Some(stem) = file_name.strip_suffix(".md") else {
        return Err(format!("memory page must end in .md: {path}"));
    };
    if !is_clean_taxonomy_slug(stem) {
        return Err(format!(
            "slug '{stem}' is rejected as a fragment, stopword, or invalid identifier; choose a concrete canonical noun slug"
        ));
    }
    if parts.len() == 3 && !is_clean_taxonomy_slug(parts[1]) {
        return Err(format!(
            "parent slug '{}' is rejected as invalid; choose a concrete canonical noun slug",
            parts[1]
        ));
    }
    Ok(())
}

/// Filters out assistant status chatter, boilerplate, ultra-short noise, and secret-bearing bullets
/// before episodic evidence enters the Dreaming agent prompt (Garbage-In prevention).
pub fn filter_episodic_bullet_for_agent(raw: &str, is_user: bool) -> Option<String> {
    let cleaned = neutralize_memory_tags(&strip_orchestration_boilerplate(raw));
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed.starts_with("Touched:") {
        return None;
    }
    if trimmed.chars().count() < 6 {
        return None;
    }
    if scan_for_secrets_and_pii(trimmed).is_err() {
        return None;
    }
    if MemoryTrustGate::check_episodic_bullet(trimmed).is_err() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    // Reject status narration & ephemeral chatter (especially from assistant turns).
    const CHATTER_PREFIXES: &[&str] = &[
        "i'll ",
        "i will ",
        "let me ",
        "checking ",
        "looking at ",
        "now i'll ",
        "sure,",
        "okay,",
        "ok,",
        "got it",
        "done!",
        "all set",
        "확인하겠습니다",
        "확인해 보겠습니다",
        "진행하겠습니다",
        "살펴보겠습니다",
        "읽어보겠습니다",
        "수정하겠습니다",
        "완료했습니다",
        "알겠습니다",
        "네,",
    ];
    if !is_user && CHATTER_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return None;
    }
    if is_ephemeral_session_imperative(trimmed) {
        return None;
    }
    // Cap individual episodic bullet size so a raw transcript dump never floods the dream context.
    let bounded: String = trimmed.chars().take(600).collect();
    Some(bounded)
}

/// Converts raw collected episodic entries into sanitized, garbage-filtered digests for the agent.
pub(super) fn build_agentic_episodic_digests(
    entries: &[CollectedEpisodicEntry],
    tombstones: &[ForgetTombstone],
) -> Vec<AgenticEpisodicDigest> {
    let mut out = Vec::new();
    for entry in entries {
        let is_user = entry.provenance.is_user();
        let mut bullets = Vec::new();
        for b in &entry.bullets {
            let Some(clean) = filter_episodic_bullet_for_agent(b, is_user) else {
                continue;
            };
            if tombstones
                .iter()
                .any(|t| t.matches_item(None, None, None, &clean))
            {
                continue;
            }
            bullets.push(clean);
        }
        if bullets.is_empty() {
            continue;
        }
        out.push(AgenticEpisodicDigest {
            entry_id: entry.entry_id.clone(),
            observed_date: entry.observed_date.clone(),
            provenance: if is_user {
                "user".to_owned()
            } else {
                "assistant".to_owned()
            },
            is_user,
            scope: entry.scope.clone(),
            project_key: entry.project_key.clone(),
            thread_id: entry.thread_id.clone(),
            bullets,
        });
    }
    out
}

pub(super) fn project_target(key: &str, path: &str) -> bool {
    path.strip_prefix("projects/")
        .and_then(|s| s.strip_suffix(".md"))
        == Some(key)
        || parse_member_path(path).is_some_and(|p| {
            p.dir == "projects" && p.stem == key && matches!(p.member, FamilyMember::Part(_))
        })
}

/// In-memory staged memory sandbox exposed exclusively through the 4 Agentic Dreaming MCP tools
/// (`memory_list`, `memory_read`, `memory_search`, `memory_edit`).
///
/// Never mutates disk directly: every `propose_edit` validates path allowlist, anti-junk slug,
/// secrets/PII, tombstones, L1 char budgets, and the claim-level diff gate, staging accepted edits
/// in memory for Stage 3/4 transactional commit.
pub struct DreamMemorySandbox {
    pub(super) service: Arc<MemoryService>,
    tombstones: Vec<ForgetTombstone>,
    overlay: DreamStagingOverlay,
    telemetry: Mutex<AgenticRunTelemetry>,
    tool_calls: AtomicU32,
    max_tool_calls: u32,
    cleanup_migration_mode: bool,
    project: Option<String>,
}

impl DreamMemorySandbox {
    pub fn new(
        service: Arc<MemoryService>,
        tombstones: Vec<ForgetTombstone>,
        bounds: &AgenticDreamBounds,
    ) -> Self {
        Self::new_with_cleanup(service, tombstones, bounds, false)
    }

    pub fn new_with_cleanup(
        service: Arc<MemoryService>,
        tombstones: Vec<ForgetTombstone>,
        bounds: &AgenticDreamBounds,
        cleanup_migration_mode: bool,
    ) -> Self {
        Self {
            service,
            tombstones,
            overlay: DreamStagingOverlay::new(bounds.max_files_modified),
            telemetry: Mutex::new(AgenticRunTelemetry::default()),
            tool_calls: AtomicU32::new(0),
            max_tool_calls: bounds.max_tool_calls,
            cleanup_migration_mode,
            project: None,
        }
    }

    pub(super) fn for_project(
        service: Arc<MemoryService>,
        tombstones: Vec<ForgetTombstone>,
        bounds: &AgenticDreamBounds,
        key: &str,
    ) -> Result<Self, MemoryError> {
        goat2_memory::paths::validate_slug(key, key)?;
        if sanitize_slug(key) != key {
            return Err(MemoryError::InvalidRequest(
                "invalid project binding".into(),
            ));
        }
        Ok(Self {
            project: Some(key.to_owned()),
            ..Self::new(service, tombstones, bounds)
        })
    }

    pub(super) fn project_key(&self) -> Option<&str> {
        self.project.as_deref()
    }

    // Do not enumerate the whole store or search the global index in a project session.
    async fn project_pages(
        &self,
        key: &str,
        prefix: &str,
    ) -> Result<Vec<(String, String, bool)>, String> {
        let main = format!("projects/{key}.md");
        let mut paths = BTreeSet::from([main.clone()]);
        for (member, path) in list_family_members(self.service.memory_root(), &main)
            .map_err(|_| "unable to list project pages")?
        {
            if matches!(member, FamilyMember::Part(_)) {
                paths.insert(path);
            }
        }
        paths.extend(self.overlay.staged_byte_sizes().into_keys());
        let mut pages = Vec::new();
        for path in paths {
            if !path.starts_with(prefix) || !self.is_visible_to_dream_agent(&path) {
                continue;
            }
            if let Some(content) = self.overlay.read_staged(&path) {
                pages.push((path, content, true));
            } else {
                match self.service.read_file(path.clone(), false).await {
                    Ok(doc) => pages.push((path, doc.content, false)),
                    Err(MemoryError::NotFound { .. }) => (),
                    Err(_) => return Err("unable to read project page".into()),
                }
            }
        }
        Ok(pages)
    }

    /// Validates a path allowing reads/cleanup of already-existing legacy junk-slug pages ONLY
    /// inside an allowed taxonomy folder during one-time cleanup migration (still blocking all
    /// traversal, hidden files, and creating brand-new junk slugs).
    fn is_safe_existing_legacy_path(path: &str) -> bool {
        if path.is_empty()
            || path.starts_with('/')
            || path.contains('\\')
            || path.contains("..")
            || path.starts_with('.')
            || !path.ends_with(".md")
        {
            return false;
        }
        let parts: Vec<&str> = path.split('/').collect();
        (parts.len() == 2 || parts.len() == 3) && ALLOWED_TAXONOMY_DIRS.contains(&parts[0])
    }

    pub fn tool_call_count(&self) -> u32 {
        self.tool_calls.load(Ordering::SeqCst)
    }

    pub fn add_permission_denials(&self, denials: u32) {
        if denials > 0 {
            let mut t = self.telemetry.lock().unwrap_or_else(|p| p.into_inner());
            t.permission_denials = t.permission_denials.saturating_add(denials);
        }
    }

    pub fn snapshot_telemetry(&self) -> AgenticRunTelemetry {
        self.telemetry
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn record_tool_outcome<T>(&self, tool: &str, res: Result<T, String>) -> Result<T, String> {
        let mut t = self.telemetry.lock().unwrap_or_else(|p| p.into_inner());
        t.record_tool_call(tool);
        if let Err(ref err) = res {
            t.record_rejection(tool, err);
        }
        res
    }

    fn consume_tool_call(&self) -> Result<(), String> {
        let prev = self.tool_calls.fetch_add(1, Ordering::SeqCst);
        if prev >= self.max_tool_calls {
            return Err(format!(
                "tool call budget exhausted (max {} tool calls per dreaming run); finish now",
                self.max_tool_calls
            ));
        }
        Ok(())
    }

    fn is_visible_to_dream_agent(&self, path: &str) -> bool {
        if let Some(key) = self.project_key() {
            // On a case-insensitive volume the exact string check alone could
            // open another project's differently cased file or part directory.
            return project_target(key, path)
                && goat2_memory::paths::check_path_collision(self.service.memory_root(), path)
                    .is_ok();
        }
        if path.starts_with('.')
            || path == "forgotten.jsonl"
            || path.starts_with("projects/")
            || path.starts_with("episodic/")
            || path.starts_with("bots/")
            || path.starts_with("threads/")
            || path.starts_with("conflicts/")
            || path.starts_with("external/")
        {
            return false;
        }
        true
    }

    /// Tool 1: `memory_list` — lists existing taxonomy/L1 memory pages and staged edits.
    pub async fn list_files(&self, prefix: Option<String>) -> Result<Value, String> {
        let res = self.list_files_inner(prefix).await;
        self.record_tool_outcome("memory_list", res)
    }

    async fn list_files_inner(&self, prefix: Option<String>) -> Result<Value, String> {
        self.consume_tool_call()?;
        if let Some(key) = self.project_key() {
            let prefix = prefix.as_deref().unwrap_or_default();
            if !matches!(prefix, "" | "projects" | "projects/")
                && !project_target(key, prefix)
                && prefix != format!("projects/{key}/")
            {
                return Err("Page outside dream scope".into());
            }
            let rows: Vec<_> = self
                .project_pages(key, prefix)
                .await?
                .into_iter()
                .take(200)
                .map(|(path, content, staged)| {
                    json!({
                        "path": path, "kind": "project", "title": null,
                        "bytes": content.len(), "staged": staged,
                    })
                })
                .collect();
            return Ok(json!({"files":rows,"total":rows.len()}));
        }
        let entries = self
            .service
            .list_files(prefix.clone(), false)
            .await
            .map_err(|e| format!("list_files failed: {e}"))?;

        let staged_snapshot = self.overlay.staged_byte_sizes();

        let mut rows = Vec::new();
        let mut seen = BTreeSet::new();
        for e in entries {
            if !self.is_visible_to_dream_agent(&e.path) {
                continue;
            }
            seen.insert(e.path.clone());
            let staged_bytes = staged_snapshot.get(&e.path).copied();
            rows.push(json!({
                "path": e.path,
                "kind": e.kind,
                "title": e.title,
                "bytes": staged_bytes.map_or(e.bytes, |b| b as u64),
                "staged": staged_bytes.is_some(),
            }));
        }
        for (path, bytes) in staged_snapshot {
            if seen.contains(&path) {
                continue;
            }
            if let Some(ref pfx) = prefix
                && !path.starts_with(pfx.as_str())
            {
                continue;
            }
            rows.push(json!({
                "path": path,
                "kind": "staged",
                "title": Value::Null,
                "bytes": bytes as u64,
                "staged": true,
            }));
        }
        rows.truncate(200);
        Ok(json!({ "files": rows, "total": rows.len() }))
    }

    /// Tool 2: `memory_read` — reads an existing or staged memory page (scrubbed of secrets/PII).
    pub async fn read_file(&self, path: String) -> Result<Value, String> {
        let res = self.read_file_inner(path).await;
        self.record_tool_outcome("memory_read", res)
    }

    async fn read_file_inner(&self, path: String) -> Result<Value, String> {
        self.consume_tool_call()?;
        let trimmed = path.trim();
        if !self.is_visible_to_dream_agent(trimmed) {
            return Err("Page outside dream scope".into());
        }
        if self.project.is_none()
            && trimmed != "TAXONOMY.md"
            && let Err(err) = validate_dream_target_path(trimmed)
        {
            let legacy_ok = self.cleanup_migration_mode
                && Self::is_safe_existing_legacy_path(trimmed)
                && self
                    .service
                    .read_file(trimmed.to_owned(), false)
                    .await
                    .is_ok();
            if !legacy_ok {
                return Err(err);
            }
        }
        let staged_content = self.overlay.read_staged(trimmed);
        let (exists, raw) = match staged_content {
            Some(c) => (true, c),
            None => match self.service.read_file(trimmed.to_owned(), false).await {
                Ok(doc) => (true, doc.content),
                Err(MemoryError::NotFound { .. }) => (false, String::new()),
                Err(e) => return Err(format!("read_file failed: {e}")),
            },
        };
        let safe_content = scrub_secret_lines(&raw);
        let chars = safe_content.chars().count();
        let budget_chars: Option<usize> = match trimmed {
            "USER.md" => Some(MEMORY_USER_L1_MAX_CHARS),
            "MEMORY.md" => Some(MEMORY_RULES_L1_MAX_CHARS),
            _ => None,
        };
        Ok(json!({
            "path": trimmed,
            "exists": exists,
            "chars": chars,
            "budgetChars": budget_chars,
            "content": safe_content,
        }))
    }

    /// Tool 3: `memory_search` — searches existing memory pages before creating or updating pages.
    pub async fn search(&self, query: String, limit: Option<usize>) -> Result<Value, String> {
        let res = self.search_inner(query, limit).await;
        self.record_tool_outcome("memory_search", res)
    }

    async fn search_inner(&self, query: String, limit: Option<usize>) -> Result<Value, String> {
        self.consume_tool_call()?;
        let q = query.trim();
        if q.is_empty() {
            return Err("query must be non-empty".to_owned());
        }
        let capped = limit.unwrap_or(8).clamp(1, 12);
        if let Some(key) = self.project_key() {
            let needle = q.to_lowercase();
            let mut hits = Vec::new();
            for (path, content, _) in self.project_pages(key, "").await? {
                for (index, line) in scrub_secret_lines(&content).lines().enumerate() {
                    if line.to_lowercase().contains(&needle) {
                        if hits.len() == capped {
                            return Ok(json!({"query":q,"hits":hits,"incomplete":true}));
                        }
                        hits.push(json!({
                            "path": path,
                            "line": index + 1,
                            "excerpt": line.chars().take(512).collect::<String>(),
                            "score": 1.0,
                        }));
                    }
                }
            }
            return Ok(json!({"query":q,"hits":hits,"incomplete":false}));
        }
        let req = HybridSearchV2Request {
            query: q.to_owned(),
            scope: None,
            project_key: None,
            thread_id: None,
            bot_id: None,
            exclude_shared_memory: false,
            include_bots: false,
            include_history: true,
            limit: Some(capped),
            time_budget_ms: Some(1_500),
            byte_budget: Some(16 * 1024),
        };
        let res = self
            .service
            .search_hybrid(req)
            .await
            .map_err(|e| format!("search failed: {e}"))?;
        let projected = res.to_memory_search_result();
        let hits: Vec<Value> = projected
            .hits
            .into_iter()
            .filter(|h| self.is_visible_to_dream_agent(&h.path))
            .take(capped)
            .map(|h| {
                json!({
                    "path": h.path,
                    "line": h.line,
                    "excerpt": scrub_secret_lines(&h.excerpt),
                    "score": h.score,
                })
            })
            .collect();
        Ok(json!({
            "query": q,
            "hits": hits,
            "incomplete": projected.incomplete,
        }))
    }

    /// Tool 4 (partial patch mode): applies targeted `move_to_history`, `edits`, and
    /// `append_current` patches onto the current overlaid/disk page content, then validates and
    /// stages the result through the exact same safety gates as [`Self::propose_edit`].
    pub async fn propose_patch(
        &self,
        path: String,
        patch: MemoryPatchRequest,
        summary: Option<String>,
    ) -> Result<Value, String> {
        let res = self.propose_patch_inner(path, patch, summary).await;
        self.record_tool_outcome("memory_edit", res)
    }

    async fn propose_patch_inner(
        &self,
        path: String,
        patch: MemoryPatchRequest,
        summary: Option<String>,
    ) -> Result<Value, String> {
        if patch.is_empty() {
            self.consume_tool_call()?;
            return Err("memory_edit requires either 'content' or at least one of 'append_current', 'edits', or 'move_to_history'".to_owned());
        }
        let trimmed = path.trim().to_owned();
        if !self.is_visible_to_dream_agent(&trimmed) {
            return Err("Page outside dream scope".into());
        }
        if self.project.is_none()
            && let Err(err) = validate_dream_target_path(&trimmed)
        {
            let legacy_existing = self.cleanup_migration_mode
                && Self::is_safe_existing_legacy_path(&trimmed)
                && self.service.read_file(trimmed.clone(), false).await.is_ok();
            if !legacy_existing {
                self.consume_tool_call()?;
                return Err(err);
            }
        }
        let current = match self.overlay.read_staged(&trimmed) {
            Some(c) => c,
            None => match self.service.read_file(trimmed.clone(), false).await {
                Ok(doc) => doc.content,
                Err(MemoryError::NotFound { .. }) => String::new(),
                Err(e) => {
                    self.consume_tool_call()?;
                    return Err(format!("failed to read base file {trimmed}: {e}"));
                }
            },
        };
        // Pre-check existing content before evaluating any `old_text` matcher so a partial patch
        // can neither act as a secret-guessing oracle nor stage an edit that Stage 4's full-file
        // secret scan would later reject.
        if !current.is_empty() && scan_for_secrets_and_pii(&current).is_err() {
            self.consume_tool_call()?;
            return Err(
                "existing file contains sensitive/redacted content that must be removed manually before dreaming can patch it"
                    .to_owned(),
            );
        }
        let patched = match apply_memory_patch(&trimmed, &current, &patch) {
            Ok(updated) => updated,
            Err(err) => {
                self.consume_tool_call()?;
                return Err(err);
            }
        };
        self.propose_edit_inner(trimmed, patched, summary).await
    }

    /// Tool 4: `memory_edit` — validates and stages a proposed full-file edit in memory.
    ///
    /// Enforces path allowlist, anti-junk slug rules, secret/PII refusal, tombstone check,
    /// L1/page size caps, and the claim-level diff gate, returning immediate actionable errors so
    /// the agent can self-correct in-loop.
    pub async fn propose_edit(
        &self,
        path: String,
        content: String,
        summary: Option<String>,
    ) -> Result<Value, String> {
        let res = self.propose_edit_inner(path, content, summary).await;
        self.record_tool_outcome("memory_edit", res)
    }

    async fn propose_edit_inner(
        &self,
        path: String,
        content: String,
        summary: Option<String>,
    ) -> Result<Value, String> {
        self.consume_tool_call()?;
        let trimmed = path.trim().to_owned();
        if !self.is_visible_to_dream_agent(&trimmed) {
            return Err("Page outside dream scope".into());
        }
        if self.project.is_none()
            && let Err(err) = validate_dream_target_path(&trimmed)
        {
            let legacy_existing = self.cleanup_migration_mode
                && Self::is_safe_existing_legacy_path(&trimmed)
                && self.service.read_file(trimmed.clone(), false).await.is_ok();
            if !legacy_existing {
                return Err(err);
            }
        }

        let normalized = normalize_markdown_trailing_newline(&content);
        if normalized.trim().is_empty() {
            return Err("proposed content must not be empty".to_owned());
        }
        if normalized.len() > MEMORY_PAGE_MAX_BYTES {
            return Err(format!(
                "proposed content ({} bytes) exceeds page cap ({} bytes); split into a part page <type>/<slug>/<part>.md",
                normalized.len(),
                MEMORY_PAGE_MAX_BYTES
            ));
        }
        if let Err(rules) = scan_for_secrets_and_pii(&normalized) {
            return Err(format!(
                "secret or PII detected ({}); remove sensitive values before retrying",
                rules.join(", ")
            ));
        }

        let is_l1 = matches!(trimmed.as_str(), "USER.md" | "MEMORY.md");
        if trimmed == "USER.md" && normalized.chars().count() > MEMORY_USER_L1_MAX_CHARS {
            return Err(format!(
                "USER.md is {} chars, exceeding the {} char L1 budget; condense or move details to entities/ pages",
                normalized.chars().count(),
                MEMORY_USER_L1_MAX_CHARS
            ));
        }
        if trimmed == "MEMORY.md" && normalized.chars().count() > MEMORY_RULES_L1_MAX_CHARS {
            return Err(format!(
                "MEMORY.md is {} chars, exceeding the {} char L1 budget; condense or move details to playbooks/ or agent/ pages",
                normalized.chars().count(),
                MEMORY_RULES_L1_MAX_CHARS
            ));
        }

        // Preserve original disk base snapshot across multiple edits to the same file in one run.
        let (base_content, base_revision, base_sha256) = match self.overlay.lookup_base(&trimmed)? {
            OverlayBaseLookup::Existing {
                base_content,
                base_revision,
                base_sha256,
            } => (base_content, base_revision, base_sha256),
            OverlayBaseLookup::NeedsDiskBase => {
                match self.service.read_file(trimmed.clone(), false).await {
                    Ok(doc) => {
                        let sha = sha256_str_hex(&doc.content);
                        (doc.content, Some(doc.revision), sha)
                    }
                    Err(MemoryError::NotFound { .. }) => (String::new(), None, sha256_str_hex("")),
                    Err(e) => return Err(format!("failed to read base file {trimmed}: {e}")),
                }
            }
        };

        // Layer 3: MemoryTrustGate (provenance forgery, pin escalation, instruction-boundary
        // breakouts, role-prefix smuggling, prompt injection, and invisible Unicode smuggling).
        if let Err(trust_err) = MemoryTrustGate::validate_edit(
            &trimmed,
            &base_content,
            &normalized,
            TrustGateMode::UntrustedLlm,
        ) {
            return Err(format!(
                "memory trust gate rejected edit to {trimmed}: {trust_err:?}"
            ));
        }

        // Check tombstones against newly added lines.
        let base_lines: BTreeSet<&str> = base_content.lines().map(str::trim).collect();
        for line in normalized.lines() {
            let lt = line.trim();
            if lt.is_empty() || base_lines.contains(lt) {
                continue;
            }
            if self
                .tombstones
                .iter()
                .any(|t| t.matches_item(Some(&trimmed), None, None, lt))
            {
                return Err(format!(
                    "proposed line matches a forgotten tombstone and cannot be resurrected: {}",
                    lt.chars().take(80).collect::<String>()
                ));
            }
        }

        // Run the real claim-level diff gate + Layer 2 AntiWipeoutGuard so the agent gets
        // immediate self-correction feedback before staging.
        let cross_file_claims = if !is_l1 || self.cleanup_migration_mode {
            let staged_map = self.overlay.snapshot_map();
            Some(collect_cross_file_preserved_claims(&staged_map, &trimmed))
        } else {
            None
        };
        let empty_archive = BTreeSet::new();
        let cleanup_opts = CleanupGateOptions {
            allow_broken_fragments: self.cleanup_migration_mode,
            cross_file_preserved_claims: cross_file_claims.as_ref(),
        };
        if let Err(wipeout_err) = AntiWipeoutGuard::default().check_single_file(
            &trimmed,
            &base_content,
            &normalized,
            &self.tombstones,
            &empty_archive,
            cleanup_opts,
        ) {
            return Err(format!(
                "anti-wipeout guard rejected edit to {trimmed}: {wipeout_err:?}. \
                 Preserve existing substantive content or move superseded facts to ## History."
            ));
        }
        if let Err(gate_err) = validate_claim_level_diff_gate_with_cleanup(
            &trimmed,
            &base_content,
            &normalized,
            &self.tombstones,
            &empty_archive,
            cleanup_opts,
        ) {
            return Err(format!(
                "claim-level diff gate rejected edit to {trimmed}: {gate_err:?}. \
                 Keep existing ## History lines verbatim, preserve pinned/hand-written L1 lines, \
                 and move any superseded ## Current facts into ## History with date/source instead of deleting them."
            ));
        }

        let summary_clean = summary
            .unwrap_or_default()
            .trim()
            .chars()
            .take(200)
            .collect::<String>();
        let chars = normalized.chars().count();
        let (unchanged, staged_count) = self.overlay.stage_edit(StagedAgentEdit {
            path: trimmed.clone(),
            is_l1,
            base_content,
            base_revision,
            base_sha256,
            new_content: normalized,
            summary: summary_clean,
        })?;
        if unchanged {
            return Ok(json!({
                "ok": true,
                "path": trimmed,
                "unchanged": true,
                "stagedCount": staged_count,
            }));
        }

        Ok(json!({
            "ok": true,
            "path": trimmed,
            "chars": chars,
            "stagedCount": staged_count,
        }))
    }

    /// Extracts all staged edits after the agent session completes.
    pub fn snapshot_staged_edits(&self) -> Vec<StagedAgentEdit> {
        self.overlay.snapshot_edits()
    }
}

#[cfg(test)]
#[path = "agentic_tests.rs"]
mod agentic_tests;

#[cfg(test)]
#[path = "agentic_fixes_tests.rs"]
mod agentic_fixes_tests;

#[cfg(test)]
#[path = "agentic_reliability_tests.rs"]
mod agentic_reliability_tests;
