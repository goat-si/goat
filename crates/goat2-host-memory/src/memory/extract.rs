//! Auto post-session episodic extractor for GOAT 2 Memory v2.
//!
//! Receives structured [`TurnDigest`] inputs after completed runs and appends concise,
//! provenance-tagged Markdown entries to per-device append-only shards:
//! - Shared scope: `episodic/YYYY-MM-DD/<deviceId>.md`
//! - Bot-isolated scope (`bot_id = Some(id)` and `exclude_shared_memory = true`):
//!   `bots/<botId>/episodic/YYYY-MM-DD/<deviceId>.md`
//!
//! Raw tool outputs, stack traces, git diffs, HTML/JSON dumps, secrets, PII, and tombstoned
//! content are strictly rejected. Most routine coding turns emit zero entries.

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use goat2_contracts::{MemoryAccessCeiling, ModelSelection};
use goat2_host_kit::inline_marks::strip_inline_marks;
use goat2_memory::MemoryError;
use goat2_memory::io::sha256_hex;
use goat2_memory::paths::sanitize_slug;
use goat2_memory::secrets::scan_for_secrets;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, Semaphore, mpsc};
use unicode_normalization::UnicodeNormalization;

use super::boilerplate::TurnOriginKind;

use self::filters::{
    PII_KOREAN_PCCC_RE, PII_KOREAN_RRN_RE, cap_bullets_to_budget, has_luhn_payment_card,
    has_passport_pii, normalize_shingle_tokens, sanitize_tag_value, sanitize_touched_paths,
};
use self::llm::STAGE1_MAX_CONCURRENT_EXTRACTIONS;
use self::shard::{
    CandidateMode, append_entries_to_shard, collect_candidates, load_tombstone_index,
    resolve_shard_target,
};

pub use self::llm::{
    BridgedEpisodicLlmExtractor, EpisodicLlmExtractor, STAGE1_WARM_CACHE_MAX_TOKENS,
    Stage1ExtractContext, Stage1LlmOutput, Stage1Route, extract_digest_with_llm_async,
    resolve_stage1_extraction_routes, stage1_extraction_output_schema,
};

/// Maximum prose length (in Unicode scalar values) per extracted episodic entry.
pub const EPISODIC_ENTRY_MAX_CHARS: usize = 600;

/// Default bounded capacity of the non-blocking post-session extraction queue.
pub const EXTRACTOR_QUEUE_CAPACITY: usize = 256;

/// Maximum number of touched file paths recorded on one episodic entry.
const MAX_TOUCHED_PATHS_PER_ENTRY: usize = 8;

/// Crockford Base32 alphabet for 26-char sortable ULID entry identifiers.
const CROCKFORD_B32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Monotonic tie-breaker mixed into ULID random bits so entries generated in the same
/// millisecond remain strictly ordered and collision-free.
static ENTRY_ID_SEQ: AtomicU64 = AtomicU64::new(0);

/// Provenance tag attached to every extracted episodic entry (`<!-- e:... src:<tag> -->`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodicProvenance {
    User,
    Assistant,
    Tool(String),
    Web(String),
}

impl EpisodicProvenance {
    /// Serializes provenance to its canonical comment tag (`user`, `assistant`, `tool:<name>`, `web:<host>`).
    pub fn as_tag(&self) -> String {
        match self {
            Self::User => "user".to_owned(),
            Self::Assistant => "assistant".to_owned(),
            Self::Tool(name) => format!("tool:{}", sanitize_tag_value(name)),
            Self::Web(host) => format!("web:{}", sanitize_tag_value(host)),
        }
    }

    /// Parses a provenance tag string. Unknown tags fail closed to [`Self::Assistant`]
    /// (never promoted to [`Self::User`]).
    pub fn parse_tag(s: &str) -> Self {
        let trimmed = s.trim();
        if trimmed.eq_ignore_ascii_case("user") {
            return Self::User;
        }
        if trimmed.eq_ignore_ascii_case("assistant") {
            return Self::Assistant;
        }
        if let Some((prefix, rest)) = trimmed.split_once(':') {
            let value = sanitize_tag_value(rest);
            if prefix.eq_ignore_ascii_case("tool") {
                return Self::Tool(value);
            }
            if prefix.eq_ignore_ascii_case("web") {
                return Self::Web(value);
            }
        }
        Self::Assistant
    }

    /// Returns `true` only when the entry originated directly from the user.
    pub fn is_user(&self) -> bool {
        matches!(self, Self::User)
    }
}

impl fmt::Display for EpisodicProvenance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.as_tag())
    }
}

/// Structured post-run turn digest passed into the episodic extractor.
///
/// Raw tool stdout/stderr and raw web payloads are intentionally absent from this struct so
/// untrusted tool/web dumps cannot enter the episodic extraction pipeline.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnDigest {
    #[serde(default)]
    pub source_kind: TurnOriginKind,
    pub thread_id: String,
    pub run_id: String,
    pub project_key: Option<String>,
    pub bot_id: Option<String>,
    pub exclude_shared_memory: bool,
    pub is_incognito: bool,
    pub access_ceiling: MemoryAccessCeiling,
    pub user_messages: Vec<String>,
    pub final_assistant_answer: Option<String>,
    pub explicit_decisions: Vec<String>,
    pub touched_paths: Vec<String>,
    pub observed_at: DateTime<Utc>,
    #[serde(default)]
    pub session_model: Option<ModelSelection>,
    #[serde(default)]
    pub session_context_tokens: Option<u64>,
}

/// One extracted episodic Markdown entry appended to a shard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedEpisodicEntry {
    pub entry_id: String,
    pub provenance: EpisodicProvenance,
    pub observed_date: String,
    pub scope: String,
    pub bullets: Vec<String>,
    pub touched_paths: Vec<String>,
    pub shard_path: String,
}

/// Result of running extraction on one [`TurnDigest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractionOutcome {
    pub appended: bool,
    pub skipped_reason: Option<String>,
    pub entries: Vec<ExtractedEpisodicEntry>,
    pub shard_path: Option<String>,
    /// Exact Markdown block appended to `shard_path` (indexed and synced by the store).
    pub appended_markdown: Option<String>,
}

impl ExtractionOutcome {
    fn skipped(reason: impl Into<String>) -> Self {
        Self {
            appended: false,
            skipped_reason: Some(reason.into()),
            entries: Vec::new(),
            shard_path: None,
            appended_markdown: None,
        }
    }
}

/// Optional callback invoked by [`EpisodicExtractor`] after each completed extraction attempt.
pub type OnExtractedCallback = Arc<dyn Fn(&ExtractionOutcome, &TurnDigest) + Send + Sync>;

/// Non-blocking bounded async worker that extracts durable episodic entries from completed runs.
#[derive(Clone)]
pub struct EpisodicExtractor {
    tx: mpsc::Sender<TurnDigest>,
    memory_enabled: Arc<AtomicBool>,
    dropped_count: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
    worker: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
}

impl EpisodicExtractor {
    /// Spawns the background episodic extraction worker with default queue capacity (`256`).
    pub fn spawn(
        memory_root: PathBuf,
        device_id: String,
        memory_enabled: bool,
        on_extracted: Option<OnExtractedCallback>,
    ) -> Self {
        Self::spawn_with_capacity(
            memory_root,
            device_id,
            memory_enabled,
            EXTRACTOR_QUEUE_CAPACITY,
            on_extracted,
        )
    }

    /// Spawns the background episodic extraction worker with a custom bounded queue capacity.
    pub fn spawn_with_capacity(
        memory_root: PathBuf,
        device_id: String,
        memory_enabled: bool,
        capacity: usize,
        on_extracted: Option<OnExtractedCallback>,
    ) -> Self {
        Self::spawn_with_llm(
            memory_root,
            device_id,
            memory_enabled,
            capacity,
            Arc::new(RwLock::new(None)),
            on_extracted,
        )
    }

    /// Spawns the background episodic extraction worker backed by a shared late-bindable Stage 1
    /// LLM extractor slot, bounded concurrency, and cancellation-aware shutdown.
    pub fn spawn_with_llm(
        memory_root: PathBuf,
        device_id: String,
        memory_enabled: bool,
        capacity: usize,
        llm_slot: Arc<RwLock<Option<Arc<dyn EpisodicLlmExtractor>>>>,
        on_extracted: Option<OnExtractedCallback>,
    ) -> Self {
        let cap = capacity.max(1);
        let (tx, mut rx) = mpsc::channel::<TurnDigest>(cap);
        let enabled_flag = Arc::new(AtomicBool::new(memory_enabled));
        let worker_enabled = Arc::clone(&enabled_flag);
        let dropped_count = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_notify = Arc::new(Notify::new());
        let worker_cancel = Arc::clone(&cancel);
        let worker_cancel_notify = Arc::clone(&cancel_notify);

        let handle = tokio::spawn(async move {
            let sem = Arc::new(Semaphore::new(STAGE1_MAX_CONCURRENT_EXTRACTIONS));
            let shard_write_lock = Arc::new(Mutex::new(()));
            let mut in_flight = tokio::task::JoinSet::new();

            loop {
                tokio::select! {
                    biased;
                    _ = worker_cancel_notify.notified() => {
                        break;
                    }
                    Some(_) = in_flight.join_next(), if !in_flight.is_empty() => {}
                    maybe_digest = rx.recv() => {
                        let Some(digest) = maybe_digest else {
                            break;
                        };
                        if worker_cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        let permit = tokio::select! {
                            biased;
                            _ = worker_cancel_notify.notified() => break,
                            p = Arc::clone(&sem).acquire_owned() => match p {
                                Ok(p) => p,
                                Err(_) => break,
                            },
                        };
                        let enabled = worker_enabled.load(Ordering::Relaxed);
                        let root = memory_root.clone();
                        let dev = device_id.clone();
                        let llm = llm_slot.read().unwrap_or_else(|p| p.into_inner()).clone();
                        let write_lock = Arc::clone(&shard_write_lock);
                        let task_cancel = Arc::clone(&worker_cancel);
                        let task_cancel_notify = Arc::clone(&worker_cancel_notify);
                        let cb = on_extracted.clone();
                        in_flight.spawn(async move {
                            let _permit = permit;
                            let outcome = extract_digest_with_llm_async(
                                Stage1ExtractContext {
                                    memory_root: root,
                                    device_id: dev,
                                    memory_enabled: enabled,
                                    llm,
                                    shard_write_lock: write_lock,
                                    cancel: task_cancel,
                                    cancel_notify: task_cancel_notify,
                                },
                                digest.clone(),
                            )
                            .await;
                            match outcome {
                                Ok(res) => {
                                    if let Some(cb) = &cb {
                                        cb(&res, &digest);
                                    }
                                }
                                Err(err) => {
                                    tracing::warn!(
                                        thread_id = %digest.thread_id,
                                        run_id = %digest.run_id,
                                        error = %err,
                                        "post-session episodic extraction failed"
                                    );
                                }
                            }
                        });
                    }
                }
            }

            if worker_cancel.load(Ordering::SeqCst) {
                let drain = async { while in_flight.join_next().await.is_some() {} };
                if tokio::time::timeout(Duration::from_millis(500), drain)
                    .await
                    .is_err()
                {
                    in_flight.abort_all();
                    while in_flight.join_next().await.is_some() {}
                }
            } else {
                loop {
                    tokio::select! {
                        biased;
                        _ = worker_cancel_notify.notified() => {
                            let drain = async {
                                while in_flight.join_next().await.is_some() {}
                            };
                            if tokio::time::timeout(Duration::from_millis(500), drain)
                                .await
                                .is_err()
                            {
                                in_flight.abort_all();
                                while in_flight.join_next().await.is_some() {}
                            }
                            break;
                        }
                        next = in_flight.join_next() => {
                            if next.is_none() {
                                break;
                            }
                        }
                    }
                }
            }
        });

        Self {
            tx,
            memory_enabled: enabled_flag,
            dropped_count,
            cancel,
            cancel_notify,
            worker: Arc::new(Mutex::new(Some(handle))),
        }
    }

    /// Updates whether memory extraction is enabled for subsequent dequeued digests.
    pub fn set_memory_enabled(&self, enabled: bool) {
        self.memory_enabled.store(enabled, Ordering::Relaxed);
    }

    /// Returns whether memory extraction is currently enabled.
    pub fn is_memory_enabled(&self) -> bool {
        self.memory_enabled.load(Ordering::Relaxed)
    }

    /// Enqueues a [`TurnDigest`] without ever blocking the caller (e.g. `finish_run`).
    ///
    /// Returns `true` if queued, or `false` if the bounded queue is full or closed.
    pub fn enqueue(&self, digest: TurnDigest) -> bool {
        match self.tx.try_send(digest) {
            Ok(()) => true,
            Err(_) => {
                self.dropped_count.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Total number of digests dropped because the bounded queue was full or closed.
    pub fn dropped_count(&self) -> u64 {
        self.dropped_count.load(Ordering::Relaxed)
    }

    /// Closes the queue and waits up to 2 seconds for already-enqueued digests to finish before
    /// signalling cancellation so host shutdown never stalls on slow LLM calls.
    pub async fn shutdown(self) {
        self.shutdown_with_grace(Duration::from_secs(2)).await;
    }

    /// Closes the queue and waits up to `grace` before signalling cancellation and aborting.
    pub async fn shutdown_with_grace(self, grace: Duration) {
        let handle = self.worker.lock().unwrap_or_else(|p| p.into_inner()).take();
        drop(self.tx);
        if let Some(mut handle) = handle
            && tokio::time::timeout(grace, &mut handle).await.is_err()
        {
            self.cancel.store(true, Ordering::SeqCst);
            self.cancel_notify.notify_waiters();
            if tokio::time::timeout(Duration::from_millis(600), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
                let _ = handle.await;
            }
        }
    }
}

/// Scans `text` for credentials (via `goat2_memory::secrets::scan_for_secrets`) and sensitive PII
/// (Korean RRN, Korean PCCC, passport numbers, and Luhn-valid payment card numbers).
///
/// Returns `Ok(())` when clean, or `Err(sorted_rule_ids)` when blocked. Never echoes matched values.
pub fn scan_for_secrets_and_pii(text: &str) -> Result<(), Vec<String>> {
    let mut matched = BTreeSet::new();

    if let Err(rules) = scan_for_secrets(text) {
        matched.extend(rules);
    }

    if PII_KOREAN_RRN_RE.is_match(text) {
        matched.insert("pii_korean_rrn".to_owned());
    }

    if PII_KOREAN_PCCC_RE.is_match(text) {
        matched.insert("pii_korean_pccc".to_owned());
    }

    if has_passport_pii(text) {
        matched.insert("pii_passport".to_owned());
    }

    if has_luhn_payment_card(text) {
        matched.insert("pii_payment_card".to_owned());
    }

    if matched.is_empty() {
        Ok(())
    } else {
        Err(matched.into_iter().collect())
    }
}

/// Extracts durable episodic entries from `digest` and atomically appends them to the target
/// Markdown shard under `memory_root`.
pub fn extract_digest_now(
    memory_root: &Path,
    device_id: &str,
    memory_enabled: bool,
    digest: &TurnDigest,
) -> Result<ExtractionOutcome, MemoryError> {
    if !memory_enabled {
        return Ok(ExtractionOutcome::skipped("memory_disabled"));
    }
    if digest.source_kind != TurnOriginKind::HumanDirect {
        return Ok(ExtractionOutcome::skipped("non_human_source"));
    }
    if digest.is_incognito {
        return Ok(ExtractionOutcome::skipped("incognito"));
    }
    let session_policy = crate::memory::access::SessionMemoryPolicy::from_ceiling(
        memory_enabled,
        digest.is_incognito,
        digest.access_ceiling,
    );
    if !session_policy.allows_extraction() {
        return Ok(ExtractionOutcome::skipped(
            "access_ceiling_below_read_write",
        ));
    }

    let observed_date = digest.observed_at.format("%Y-%m-%d").to_string();
    let observed_time = digest.observed_at.format("%H:%M UTC").to_string();
    let safe_device = sanitize_slug(device_id);
    let safe_thread = sanitize_slug(&digest.thread_id);
    let safe_project = digest
        .project_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_slug);

    let (shard_path, scope) = resolve_shard_target(
        digest.bot_id.as_deref(),
        digest.exclude_shared_memory,
        &observed_date,
        &safe_device,
    );

    let tombstones = load_tombstone_index(memory_root)?;

    let mut raw_user_bullets = Vec::new();
    let mut seen_norm = HashSet::new();
    let mut blocked_by_secret = false;
    let mut blocked_by_tombstone = false;

    for decision in &digest.explicit_decisions {
        collect_candidates(
            decision,
            CandidateMode::ExplicitDecision,
            &shard_path,
            &digest.thread_id,
            &tombstones,
            &mut seen_norm,
            &mut raw_user_bullets,
            &mut blocked_by_secret,
            &mut blocked_by_tombstone,
        );
    }

    for msg in &digest.user_messages {
        collect_candidates(
            msg,
            CandidateMode::UserMessage,
            &shard_path,
            &digest.thread_id,
            &tombstones,
            &mut seen_norm,
            &mut raw_user_bullets,
            &mut blocked_by_secret,
            &mut blocked_by_tombstone,
        );
    }

    let mut raw_assistant_bullets = Vec::new();
    if digest
        .user_messages
        .iter()
        .any(|message| !message.trim().is_empty())
        && let Some(answer) = digest.final_assistant_answer.as_deref()
    {
        collect_candidates(
            &strip_inline_marks(answer),
            CandidateMode::AssistantAnswer,
            &shard_path,
            &digest.thread_id,
            &tombstones,
            &mut seen_norm,
            &mut raw_assistant_bullets,
            &mut blocked_by_secret,
            &mut blocked_by_tombstone,
        );
    }

    let user_bullets = cap_bullets_to_budget(raw_user_bullets, EPISODIC_ENTRY_MAX_CHARS);
    let assistant_bullets = cap_bullets_to_budget(raw_assistant_bullets, EPISODIC_ENTRY_MAX_CHARS);

    if user_bullets.is_empty() && assistant_bullets.is_empty() {
        let reason = if blocked_by_secret {
            "secret_or_pii_blocked"
        } else if blocked_by_tombstone {
            "tombstone_suppressed"
        } else {
            "no_durable_signal"
        };
        return Ok(ExtractionOutcome::skipped(reason));
    }

    let touched_paths = sanitize_touched_paths(&digest.touched_paths);
    let mut entries = Vec::new();

    if !user_bullets.is_empty() {
        entries.push(ExtractedEpisodicEntry {
            entry_id: generate_entry_id(digest.observed_at),
            provenance: EpisodicProvenance::User,
            observed_date: observed_date.clone(),
            scope: scope.clone(),
            bullets: user_bullets,
            touched_paths: touched_paths.clone(),
            shard_path: shard_path.clone(),
        });
    }

    if !assistant_bullets.is_empty() {
        entries.push(ExtractedEpisodicEntry {
            entry_id: generate_entry_id(digest.observed_at),
            provenance: EpisodicProvenance::Assistant,
            observed_date: observed_date.clone(),
            scope: scope.clone(),
            bullets: assistant_bullets,
            touched_paths: if entries.is_empty() {
                touched_paths
            } else {
                Vec::new()
            },
            shard_path: shard_path.clone(),
        });
    }

    let appended_markdown = append_entries_to_shard(
        memory_root,
        &shard_path,
        &observed_date,
        &observed_time,
        &safe_device,
        &safe_thread,
        safe_project.as_deref(),
        &entries,
    )?;

    Ok(ExtractionOutcome {
        appended: true,
        skipped_reason: None,
        entries,
        shard_path: Some(shard_path),
        appended_markdown: Some(appended_markdown),
    })
}

/// Computes salted 3-word shingle SHA-256 hashes (plus full normalized text hash for short inputs)
/// for anti-resurrection tombstone matching.
pub fn compute_salted_shingles(text: &str, salt: &str) -> BTreeSet<String> {
    let tokens = normalize_shingle_tokens(text);
    let mut hashes = BTreeSet::new();
    if tokens.is_empty() {
        return hashes;
    }

    let full = tokens.join(" ");
    hashes.insert(sha256_hex(format!("{salt}:{full}").as_bytes()));

    if tokens.len() >= 3 {
        for window in tokens.windows(3) {
            let shingle = window.join(" ");
            hashes.insert(sha256_hex(format!("{salt}:{shingle}").as_bytes()));
        }
    }
    hashes
}

/// Generates a 26-character Crockford Base32 ULID-like identifier sortable by `observed_at`.
pub fn generate_entry_id(observed_at: DateTime<Utc>) -> String {
    let ms = observed_at.timestamp_millis().max(0) as u64;
    let mut rand_bytes = [0u8; 10];
    rand::rng().fill_bytes(&mut rand_bytes);
    let seq = ENTRY_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    // Mix monotonic sequence into top 2 bytes of random payload so same-ms IDs sort strictly.
    let seq_be = ((seq & 0xffff) as u16).to_be_bytes();
    rand_bytes[0] = seq_be[0];
    rand_bytes[1] = seq_be[1];

    let mut out = [0u8; 26];
    // 48-bit timestamp -> 10 base32 chars (50 bits, top 2 bits zero).
    let mut ts = ms & 0x0000_ffff_ffff_ffff;
    for i in (0..10).rev() {
        out[i] = CROCKFORD_B32[(ts & 0x1f) as usize];
        ts >>= 5;
    }

    // 80-bit random/seq -> 16 base32 chars (exact: 80 / 5 = 16).
    let mut bits: u128 = 0;
    for b in rand_bytes {
        bits = (bits << 8) | u128::from(b);
    }
    for i in (10..26).rev() {
        out[i] = CROCKFORD_B32[(bits & 0x1f) as usize];
        bits >>= 5;
    }

    out.iter().copied().map(char::from).collect()
}

/// Neutralizes `<` and `>` characters and collapses whitespace so recalled or episodic prose
/// cannot inject raw HTML/XML tags or break out of comment delimiters.
pub fn neutralize_episodic_text(text: &str) -> String {
    let nfc: String = text.nfc().collect();
    let mut out = String::with_capacity(nfc.len());
    let mut prev_ws = false;
    for ch in nfc.chars() {
        match ch {
            '<' => {
                out.push_str("&lt;");
                prev_ws = false;
            }
            '>' => {
                out.push_str("&gt;");
                prev_ws = false;
            }
            c if c.is_control() || c.is_whitespace() => {
                if !prev_ws && !out.is_empty() {
                    out.push(' ');
                    prev_ws = true;
                }
            }
            c => {
                out.push(c);
                prev_ws = false;
            }
        }
    }
    out.trim_end().to_owned()
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

mod filters;
pub mod llm;
mod shard;

#[cfg(test)]
mod tests;
