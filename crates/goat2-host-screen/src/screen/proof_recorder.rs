//! 3-Use Unified Chaptered Proof Recorder (`ChapteredProofRecorder`) across Browser, Desktop,
//! and Phone control runs.
//!
//! Design & privacy invariants:
//! - Records compact, fixed-vocabulary chapter milestones (`verb`, scrubbed `target_label`,
//!   `outcome`, `error_code`, `duration_ms`, optional content-addressed SHA-256 `frame_ref`)
//!   strictly OUT-OF-BAND from the thread's `goat.jsonl` log so thread JSON logs never bloat.
//! - Unconditionally drops ALL frames before hashing/storing whenever `secret_fill == true`,
//!   `private_surface_hit == true`, or `status != ScreenRunStatus::Completed` (stricter than
//!   `cell_images::attached_images`, which allows explicitly named imageRefs).
//! - Stores proof frame blobs strictly in bounded, reference-counted in-memory LRU storage
//!   (`MAX_TOTAL_PROOF_BYTES = 16 MiB`), with `purge_thread` freeing unreferenced blobs
//!   immediately and zero unbounded `data_dir` disk growth.
//! - Enforces per-thread chapter membership when serving a frame (`get_thread_frame`), so a
//!   caller cannot probe frame hashes belonging to another thread.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_contracts::{ScreenCallMeta, ScreenRunStatus, ScreenTargetLabel};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::app_port::AppImage;

/// Maximum proofs retained per thread (oldest evicted FIFO with ref-count GC).
pub const MAX_PROOFS_PER_THREAD: usize = 64;
/// Maximum chapters retained per proof record.
pub const MAX_CHAPTERS_PER_PROOF: usize = 64;
/// Maximum threads tracked concurrently in memory.
pub const MAX_PROOF_THREADS: usize = 128;
/// Maximum single frame blob size accepted into the proof store (512 KiB).
pub const MAX_PROOF_FRAME_BYTES: usize = 512 * 1024;
/// Hard global memory budget for all content-addressed proof frame blobs (16 MiB).
pub const MAX_TOTAL_PROOF_BYTES: usize = 16 * 1024 * 1024;

/// Control surface recorded on a proof chapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProofSurface {
    Browser,
    Desktop,
    Phone,
}

impl ProofSurface {
    pub fn from_method_and_target(method: &str, target: Option<&ScreenTargetLabel>) -> Self {
        if let Some(t) = target {
            match t.kind.as_str() {
                "tab" | "browser" => return Self::Browser,
                "phone" | "device" => return Self::Phone,
                "app" | "window" | "desktop" => return Self::Desktop,
                _ => {}
            }
        }
        if method.starts_with("phone_") || method.starts_with("device.") {
            Self::Phone
        } else if method.starts_with("tab.")
            || method.starts_with("browser_")
            || matches!(
                method,
                "navigate" | "open_tab" | "close_tab" | "read_page" | "evaluate" | "fill_secret"
            )
        {
            Self::Browser
        } else {
            Self::Desktop
        }
    }
}

/// Safe privacy-bounded outcome of a chapter milestone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofChapterOutcome {
    Confirmed,
    Refused,
    Partial,
    Unverifiable,
    UnknownOutcome,
}

impl ProofChapterOutcome {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "confirmed" => Self::Confirmed,
            "refused" => Self::Refused,
            "partial" => Self::Partial,
            "unknown_outcome" => Self::UnknownOutcome,
            _ => Self::Unverifiable,
        }
    }
}

/// One milestone chapter inside a proof timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofChapter {
    pub chapter_id: String,
    pub index: u32,
    pub surface: ProofSurface,
    pub method: String,
    pub verb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_label: Option<String>,
    pub outcome: ProofChapterOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub duration_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_ref: Option<String>,
}

/// Compact chaptered proof timeline for one `screen.run` cell execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofTimelineRecord {
    pub proof_id: String,
    pub thread_id: String,
    pub cell_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub status: String,
    pub created_at_ms: u64,
    pub total_duration_ms: u32,
    pub surfaces: Vec<ProofSurface>,
    pub chapters: Vec<ProofChapter>,
}

/// Stored frame blob with its content MIME type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProofFrameBlob {
    pub mime_type: &'static str,
    pub bytes: Vec<u8>,
}

/// Input bundle for recording one completed `screen.run` cell into [`ChapteredProofRecorder`].
pub struct RecordScreenRunProof<'a> {
    pub thread_id: &'a str,
    pub cell_id: &'a str,
    pub title: Option<&'a str>,
    pub status: &'a ScreenRunStatus,
    pub total_duration_ms: u64,
    pub calls: &'a [ScreenCallMeta],
    pub targets: &'a [ScreenTargetLabel],
    pub images: &'a [AppImage],
    pub secret_fill: bool,
    pub private_surface_hit: bool,
}

struct RefCountedBlob {
    mime_type: &'static str,
    bytes: Vec<u8>,
    refs: usize,
}

struct RecorderState {
    max_total_bytes: usize,
    max_proofs_per_thread: usize,
    total_blob_bytes: usize,
    blobs: HashMap<String, RefCountedBlob>,
    blob_lru: VecDeque<String>,
    threads: HashMap<String, VecDeque<ProofTimelineRecord>>,
    thread_order: VecDeque<String>,
}

impl RecorderState {
    fn new(max_total_bytes: usize, max_proofs_per_thread: usize) -> Self {
        Self {
            max_total_bytes: max_total_bytes.max(1024),
            max_proofs_per_thread: max_proofs_per_thread.max(1),
            total_blob_bytes: 0,
            blobs: HashMap::new(),
            blob_lru: VecDeque::new(),
            threads: HashMap::new(),
            thread_order: VecDeque::new(),
        }
    }

    fn store_blob(&mut self, mime_type: &'static str, bytes: &[u8]) -> Option<String> {
        if bytes.is_empty() || bytes.len() > MAX_PROOF_FRAME_BYTES {
            return None;
        }
        let digest = hex_sha256(bytes);
        if let Some(existing) = self.blobs.get_mut(&digest) {
            existing.refs = existing.refs.saturating_add(1);
            return Some(digest);
        }
        let needed = bytes.len();
        if needed > self.max_total_bytes {
            return None;
        }
        // Evict oldest unreferenced or least-recently-used blobs until budget fits.
        while self.total_blob_bytes.saturating_add(needed) > self.max_total_bytes {
            let Some(victim_key) = self.blob_lru.pop_front() else {
                break;
            };
            if let Some(removed) = self.blobs.remove(&victim_key) {
                self.total_blob_bytes = self.total_blob_bytes.saturating_sub(removed.bytes.len());
                // Clear dangling frame_ref pointers on chapters referencing the evicted blob.
                for records in self.threads.values_mut() {
                    for rec in records.iter_mut() {
                        for ch in rec.chapters.iter_mut() {
                            if ch.frame_ref.as_deref() == Some(victim_key.as_str()) {
                                ch.frame_ref = None;
                            }
                        }
                    }
                }
            }
        }
        self.total_blob_bytes = self.total_blob_bytes.saturating_add(needed);
        self.blobs.insert(
            digest.clone(),
            RefCountedBlob {
                mime_type,
                bytes: bytes.to_vec(),
                refs: 1,
            },
        );
        self.blob_lru.push_back(digest.clone());
        Some(digest)
    }

    fn release_record_blobs(&mut self, record: &ProofTimelineRecord) {
        for chapter in &record.chapters {
            if let Some(frame_ref) = chapter.frame_ref.as_deref() {
                let mut remove = false;
                if let Some(blob) = self.blobs.get_mut(frame_ref) {
                    blob.refs = blob.refs.saturating_sub(1);
                    if blob.refs == 0 {
                        remove = true;
                    }
                }
                if remove && let Some(removed) = self.blobs.remove(frame_ref) {
                    self.total_blob_bytes =
                        self.total_blob_bytes.saturating_sub(removed.bytes.len());
                    self.blob_lru.retain(|k| k != frame_ref);
                }
            }
        }
    }

    fn evict_oldest_thread_if_needed(&mut self, keep_thread: &str) {
        while self.threads.len() >= MAX_PROOF_THREADS {
            let Some(oldest) = self.thread_order.pop_front() else {
                break;
            };
            if oldest == keep_thread {
                continue;
            }
            if let Some(records) = self.threads.remove(&oldest) {
                for rec in &records {
                    self.release_record_blobs(rec);
                }
            }
        }
    }
}

/// Bounded in-memory 3-use chaptered proof recorder with ref-counted content-addressed blobs.
pub struct ChapteredProofRecorder {
    state: Mutex<RecorderState>,
}

impl Default for ChapteredProofRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl ChapteredProofRecorder {
    pub fn new() -> Self {
        Self::with_limits(MAX_TOTAL_PROOF_BYTES, MAX_PROOFS_PER_THREAD)
    }

    pub fn with_limits(max_total_bytes: usize, max_proofs_per_thread: usize) -> Self {
        Self {
            state: Mutex::new(RecorderState::new(max_total_bytes, max_proofs_per_thread)),
        }
    }

    /// Record a finished 3-use `screen.run` cell as a chaptered proof timeline.
    ///
    /// Frames are UNCONDITIONALLY dropped before hashing/storing when `secret_fill`,
    /// `private_surface_hit`, or `status != ScreenRunStatus::Completed`.
    pub fn record_screen_run(
        &self,
        input: RecordScreenRunProof<'_>,
    ) -> Option<ProofTimelineRecord> {
        if input.thread_id.is_empty() || input.cell_id.is_empty() {
            return None;
        }
        let status_str = match input.status {
            ScreenRunStatus::Completed => "completed",
            ScreenRunStatus::Stopped => "stopped",
            ScreenRunStatus::Deadline => "deadline",
            ScreenRunStatus::ResourceExhausted => "resource_exhausted",
            ScreenRunStatus::Failed | ScreenRunStatus::Unknown(_) => "failed",
        };
        let private_error_hit = input.calls.iter().any(|c| {
            matches!(
                c.error_code.as_deref(),
                Some(
                    "private_mode"
                        | "privateMode"
                        | "secure_input_active"
                        | "excluded_surface"
                        | "screen_capture_disabled"
                        | "secret_fill_blocked"
                )
            )
        });
        let allow_frames = !input.secret_fill
            && !input.private_surface_hit
            && !private_error_hit
            && *input.status == ScreenRunStatus::Completed;

        let default_target = input.targets.last();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);

        let mut stored_frame_refs: Vec<String> = Vec::new();
        if allow_frames {
            for img in input.images.iter().take(MAX_CHAPTERS_PER_PROOF) {
                let mime = match img.mime_type {
                    "image/jpeg" => "image/jpeg",
                    "image/webp" => "image/webp",
                    _ => "image/png",
                };
                if let Some(frame_ref) = state.store_blob(mime, &img.bytes) {
                    stored_frame_refs.push(frame_ref);
                }
            }
            // Drop any earlier ref from this cell if a later frame in the same cell evicted it.
            stored_frame_refs.retain(|frame_ref| state.blobs.contains_key(frame_ref));
        }

        let mut chapters = Vec::new();
        let mut surfaces_seen = HashSet::new();
        let mut surfaces = Vec::new();

        if input.calls.is_empty() {
            let surface = ProofSurface::from_method_and_target("", default_target);
            surfaces.push(surface);
            let frame_ref = stored_frame_refs.last().cloned();
            // Release any extra frame refs that didn't attach to a chapter.
            let extra_count = stored_frame_refs.len().saturating_sub(1);
            for extra in stored_frame_refs.iter().take(extra_count) {
                decrement_blob(&mut state, extra);
            }
            chapters.push(ProofChapter {
                chapter_id: format!("{}:ch0", input.cell_id),
                index: 0,
                surface,
                method: "screen.run".to_owned(),
                verb: "observe".to_owned(),
                target_label: default_target.map(|t| t.label.clone()),
                outcome: if *input.status == ScreenRunStatus::Completed {
                    ProofChapterOutcome::Confirmed
                } else {
                    ProofChapterOutcome::Refused
                },
                error_code: None,
                duration_ms: input.total_duration_ms.min(u64::from(u32::MAX)) as u32,
                frame_ref,
            });
        } else {
            let calls_slice = &input.calls[..input.calls.len().min(MAX_CHAPTERS_PER_PROOF)];
            let last_idx = calls_slice.len().saturating_sub(1);
            // Attach stored frames in order to the final N chapters (or 1-to-1 when counts match).
            let frame_start = calls_slice.len().saturating_sub(stored_frame_refs.len());
            let mut used_frames = 0usize;
            for (idx, call) in calls_slice.iter().enumerate() {
                let target = call.subject.as_ref().or(default_target);
                let surface = ProofSurface::from_method_and_target(&call.method, target);
                if surfaces_seen.insert(surface) {
                    surfaces.push(surface);
                }
                let frame_ref = if (idx >= frame_start || idx == last_idx)
                    && used_frames < stored_frame_refs.len()
                {
                    let r = stored_frame_refs[used_frames].clone();
                    used_frames += 1;
                    Some(r)
                } else {
                    None
                };
                chapters.push(ProofChapter {
                    chapter_id: format!("{}:ch{idx}", input.cell_id),
                    index: idx as u32,
                    surface,
                    method: call.method.clone(),
                    verb: call.verb.clone(),
                    target_label: target.map(|t| t.label.clone()),
                    outcome: ProofChapterOutcome::parse(&call.outcome),
                    error_code: call.error_code.clone(),
                    duration_ms: call.duration_ms,
                    frame_ref,
                });
            }
            for unused in stored_frame_refs.iter().skip(used_frames) {
                decrement_blob(&mut state, unused);
            }
        }

        let record = ProofTimelineRecord {
            proof_id: format!("proof_{}", input.cell_id),
            thread_id: input.thread_id.to_owned(),
            cell_id: input.cell_id.to_owned(),
            title: input
                .title
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            status: status_str.to_owned(),
            created_at_ms: now_epoch_ms(),
            total_duration_ms: input.total_duration_ms.min(u64::from(u32::MAX)) as u32,
            surfaces,
            chapters,
        };

        if !state.threads.contains_key(input.thread_id) {
            state.evict_oldest_thread_if_needed(input.thread_id);
            state.thread_order.push_back(input.thread_id.to_owned());
        }
        let max_per_thread = state.max_proofs_per_thread;
        let evicted = {
            let entry = state.threads.entry(input.thread_id.to_owned()).or_default();
            entry.push_back(record.clone());
            let mut out = Vec::new();
            while entry.len() > max_per_thread {
                if let Some(old) = entry.pop_front() {
                    out.push(old);
                }
            }
            out
        };
        for old in &evicted {
            state.release_record_blobs(old);
        }

        Some(record)
    }

    /// List all recorded chaptered proofs for `thread_id` (newest last).
    pub fn list_for_thread(&self, thread_id: &str) -> Vec<ProofTimelineRecord> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .threads
            .get(thread_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Fetch a specific proof frame blob ONLY if `frame_ref` is a valid 64-hex SHA-256 digest
    /// AND belongs to at least one chapter of `thread_id` (prevents cross-thread frame probing).
    pub fn get_thread_frame(&self, thread_id: &str, frame_ref: &str) -> Option<ProofFrameBlob> {
        if !is_valid_frame_ref(frame_ref) {
            return None;
        }
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let thread_records = state.threads.get(thread_id)?;
        let belongs_to_thread = thread_records.iter().any(|rec| {
            rec.chapters
                .iter()
                .any(|ch| ch.frame_ref.as_deref() == Some(frame_ref))
        });
        if !belongs_to_thread {
            return None;
        }
        let blob = state.blobs.get(frame_ref)?;
        Some(ProofFrameBlob {
            mime_type: blob.mime_type,
            bytes: blob.bytes.clone(),
        })
    }

    /// Purge all proofs for `thread_id` and immediately release unreferenced blobs.
    pub fn purge_thread(&self, thread_id: &str) -> usize {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.thread_order.retain(|t| t != thread_id);
        let Some(records) = state.threads.remove(thread_id) else {
            return 0;
        };
        let count = records.len();
        for rec in &records {
            state.release_record_blobs(rec);
        }
        count
    }

    /// Current total bytes held in the ref-counted frame blob store.
    pub fn total_blob_bytes(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .total_blob_bytes
    }
}

fn decrement_blob(state: &mut RecorderState, frame_ref: &str) {
    let mut remove = false;
    if let Some(blob) = state.blobs.get_mut(frame_ref) {
        blob.refs = blob.refs.saturating_sub(1);
        if blob.refs == 0 {
            remove = true;
        }
    }
    if remove && let Some(removed) = state.blobs.remove(frame_ref) {
        state.total_blob_bytes = state.total_blob_bytes.saturating_sub(removed.bytes.len());
        state.blob_lru.retain(|k| k != frame_ref);
    }
}

/// Strictly validates a 64-character lowercase hex SHA-256 frame reference.
pub fn is_valid_frame_ref(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64)
}

/// Shared per-`data_dir` weak-reference registry (mirrors `shared_temp_web_sessions_for_data_dir`).
static DATA_DIR_PROOF_RECORDERS: OnceLock<Mutex<HashMap<PathBuf, Weak<ChapteredProofRecorder>>>> =
    OnceLock::new();

pub fn shared_proof_recorder_for_data_dir(data_dir: &Path) -> Arc<ChapteredProofRecorder> {
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let map_lock = DATA_DIR_PROOF_RECORDERS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = map_lock.lock().unwrap_or_else(PoisonError::into_inner);
    map.retain(|_, weak| weak.strong_count() > 0);
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created = Arc::new(ChapteredProofRecorder::new());
    map.insert(key, Arc::downgrade(&created));
    created
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_image(id: &str, bytes: &[u8]) -> AppImage {
        AppImage {
            image_ref: id.to_owned(),
            mime_type: "image/jpeg",
            bytes: bytes.to_vec(),
        }
    }

    fn call(method: &str, verb: &str, kind: &str, label: &str, outcome: &str) -> ScreenCallMeta {
        ScreenCallMeta {
            method: method.to_owned(),
            verb: verb.to_owned(),
            subject: Some(ScreenTargetLabel {
                kind: kind.to_owned(),
                label: label.to_owned(),
                bundle_id: None,
                tab_id: None,
                icon_hash: None,
                extra: Default::default(),
            }),
            shortcut: None,
            outcome: outcome.to_owned(),
            error_code: None,
            duration_ms: 42,
        }
    }

    #[test]
    fn records_3_use_chapters_with_content_addressed_frames_and_thread_isolation() {
        let recorder = ChapteredProofRecorder::new();
        let img1 = sample_image("img1", &[0xFF, 0xD8, 0x01, 0xFF, 0xD9]);
        let img2 = sample_image("img2", &[0xFF, 0xD8, 0x02, 0xFF, 0xD9]);
        let calls = vec![
            call("tab.click", "click", "tab", "example.com", "confirmed"),
            call("click", "click", "app", "Notes", "confirmed"),
            call("phone_tap", "tap", "phone", "iPhone 17e", "confirmed"),
        ];
        let rec = recorder
            .record_screen_run(RecordScreenRunProof {
                thread_id: "thr_alpha",
                cell_id: "cell_1",
                title: Some("Verify checkout"),
                status: &ScreenRunStatus::Completed,
                total_duration_ms: 210,
                calls: &calls,
                targets: &[],
                images: &[img1, img2],
                secret_fill: false,
                private_surface_hit: false,
            })
            .expect("proof recorded");

        assert_eq!(
            rec.surfaces,
            vec![
                ProofSurface::Browser,
                ProofSurface::Desktop,
                ProofSurface::Phone
            ]
        );
        assert_eq!(rec.chapters.len(), 3);
        let frame_ref = rec.chapters[2]
            .frame_ref
            .as_deref()
            .expect("frame ref attached");
        assert!(is_valid_frame_ref(frame_ref));

        // Thread that owns the proof can read its frame; another thread gets None.
        assert!(recorder.get_thread_frame("thr_alpha", frame_ref).is_some());
        assert!(recorder.get_thread_frame("thr_other", frame_ref).is_none());
        assert!(
            recorder
                .get_thread_frame("thr_alpha", "../etc/passwd")
                .is_none()
        );

        // Purging the thread frees its ref-counted blobs immediately.
        assert!(recorder.total_blob_bytes() > 0);
        assert_eq!(recorder.purge_thread("thr_alpha"), 1);
        assert_eq!(recorder.total_blob_bytes(), 0);
        assert!(recorder.list_for_thread("thr_alpha").is_empty());
    }

    #[test]
    fn secret_fill_private_mode_and_non_completed_cells_record_zero_frames() {
        let recorder = ChapteredProofRecorder::new();
        let img = sample_image("secret_shot", &[0xFF, 0xD8, 0x99, 0xFF, 0xD9]);
        let calls = vec![call(
            "tab.fillSecret",
            "fill",
            "tab",
            "bank.example",
            "confirmed",
        )];

        // 1. secret_fill == true -> MUST record 0 frames even if images were explicitly emitted.
        let secret_rec = recorder
            .record_screen_run(RecordScreenRunProof {
                thread_id: "thr_sec",
                cell_id: "cell_secret",
                title: Some("Sign in"),
                status: &ScreenRunStatus::Completed,
                total_duration_ms: 50,
                calls: &calls,
                targets: &[],
                images: std::slice::from_ref(&img),
                secret_fill: true,
                private_surface_hit: false,
            })
            .expect("metadata chapter recorded");
        assert!(secret_rec.chapters.iter().all(|c| c.frame_ref.is_none()));
        assert_eq!(recorder.total_blob_bytes(), 0);

        // 2. private_surface_hit == true -> 0 frames.
        let priv_rec = recorder
            .record_screen_run(RecordScreenRunProof {
                thread_id: "thr_sec",
                cell_id: "cell_priv",
                title: None,
                status: &ScreenRunStatus::Completed,
                total_duration_ms: 50,
                calls: &calls,
                targets: &[],
                images: std::slice::from_ref(&img),
                secret_fill: false,
                private_surface_hit: true,
            })
            .expect("private metadata recorded");
        assert!(priv_rec.chapters.iter().all(|c| c.frame_ref.is_none()));
        assert_eq!(recorder.total_blob_bytes(), 0);

        // 3. Non-completed cell -> 0 frames.
        let failed_rec = recorder
            .record_screen_run(RecordScreenRunProof {
                thread_id: "thr_sec",
                cell_id: "cell_fail",
                title: None,
                status: &ScreenRunStatus::Failed,
                total_duration_ms: 50,
                calls: &calls,
                targets: &[],
                images: &[img],
                secret_fill: false,
                private_surface_hit: false,
            })
            .expect("failed metadata recorded");
        assert!(failed_rec.chapters.iter().all(|c| c.frame_ref.is_none()));
        assert_eq!(recorder.total_blob_bytes(), 0);
    }

    #[test]
    fn lru_eviction_enforces_global_memory_cap_and_clears_evicted_refs() {
        let recorder = ChapteredProofRecorder::with_limits(2048, 8);
        let blob_a = vec![0xAA; 1200];
        let blob_b = vec![0xBB; 1200];
        let calls = vec![call("click", "click", "app", "Editor", "confirmed")];

        let rec1 = recorder
            .record_screen_run(RecordScreenRunProof {
                thread_id: "thr_lru",
                cell_id: "c1",
                title: None,
                status: &ScreenRunStatus::Completed,
                total_duration_ms: 10,
                calls: &calls,
                targets: &[],
                images: &[sample_image("a", &blob_a)],
                secret_fill: false,
                private_surface_hit: false,
            })
            .expect("rec1");
        let ref_a = rec1.chapters[0].frame_ref.clone().expect("ref_a");
        assert_eq!(recorder.total_blob_bytes(), 1200);

        let rec2 = recorder
            .record_screen_run(RecordScreenRunProof {
                thread_id: "thr_lru",
                cell_id: "c2",
                title: None,
                status: &ScreenRunStatus::Completed,
                total_duration_ms: 10,
                calls: &calls,
                targets: &[],
                images: &[sample_image("b", &blob_b)],
                secret_fill: false,
                private_surface_hit: false,
            })
            .expect("rec2");
        let ref_b = rec2.chapters[0].frame_ref.clone().expect("ref_b");

        assert!(recorder.total_blob_bytes() <= 2048);
        assert!(recorder.get_thread_frame("thr_lru", &ref_a).is_none());
        assert!(recorder.get_thread_frame("thr_lru", &ref_b).is_some());
    }
}
