use std::collections::{BTreeMap, VecDeque};

use goat2_secret_redaction::Pseudonyms;

use super::redact_common::truncate_utf8;
use super::{
    DiagnosticEntry, DiagnosticSeverity, DiagnosticsError, REDACTED_PLACEHOLDER, StartupMetric,
    SupportBundle, is_sensitive_key, redact_text,
};

/// Default ring-buffer entry capacity for client diagnostics.
pub const DEFAULT_DIAGNOSTICS_CAPACITY: usize = 500;
/// Hard upper bound for ring-buffer entry capacity.
pub const MAX_DIAGNOSTICS_CAPACITY: usize = 2000;
/// Maximum byte length retained for a single diagnostic message after redaction.
pub const MAX_MESSAGE_BYTES: usize = 2048;
/// Maximum structured fields retained per diagnostic entry.
pub const MAX_FIELDS_PER_ENTRY: usize = 16;
/// Maximum total retained memory budget across all buffered entries (512 KiB).
pub const MAX_DIAGNOSTICS_TOTAL_BYTES: usize = 512 * 1024;
/// Maximum startup metrics retained per session.
const MAX_STARTUP_METRICS: usize = 64;

/// Redacted, bounded entry payload prepared outside any mutex lock.
#[derive(Debug, Clone)]
pub struct PreparedDiagnosticRecord {
    pub(super) timestamp_ms: u64,
    pub(super) severity: DiagnosticSeverity,
    pub(super) component: String,
    pub(super) message: String,
    pub(super) fields: BTreeMap<String, String>,
}

/// Bounded, redacting ring-buffer diagnostics collector.
#[derive(Debug, Clone)]
pub struct DiagnosticsCollector {
    max_entries: usize,
    next_sequence: u64,
    dropped_count: u64,
    retained_bytes: usize,
    entries: VecDeque<DiagnosticEntry>,
    startup_metrics: Vec<StartupMetric>,
}

impl Default for DiagnosticsCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticsCollector {
    /// Create a collector with [`DEFAULT_DIAGNOSTICS_CAPACITY`].
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_DIAGNOSTICS_CAPACITY)
    }

    /// Create a collector with an explicit bounded capacity (`1..=MAX_DIAGNOSTICS_CAPACITY`).
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.clamp(1, MAX_DIAGNOSTICS_CAPACITY),
            next_sequence: 1,
            dropped_count: 0,
            retained_bytes: 0,
            entries: VecDeque::new(),
            startup_metrics: Vec::new(),
        }
    }

    /// Scrub and bound a diagnostic record before acquiring any ring-buffer lock.
    ///
    /// Classifies structured field keys for sensitivity on the **complete untruncated key** before
    /// truncating the stored key name so a long key ending in `Token` or `Secret` never loses its
    /// sensitive classification.
    pub fn prepare_record(
        timestamp_ms: u64,
        severity: DiagnosticSeverity,
        component: &str,
        message: &str,
        fields: BTreeMap<String, String>,
    ) -> PreparedDiagnosticRecord {
        let safe_component = truncate_utf8(&redact_text(component.trim()), 64);
        let safe_component = if safe_component.is_empty() {
            "unknown".to_owned()
        } else {
            safe_component
        };

        let safe_message = truncate_utf8(&redact_text(message), MAX_MESSAGE_BYTES);

        let mut safe_fields = BTreeMap::new();
        for (raw_key, raw_value) in fields.into_iter().take(MAX_FIELDS_PER_ENTRY) {
            let trimmed_key = raw_key.trim();
            if trimmed_key.is_empty() {
                continue;
            }
            // Classify sensitivity on the full untruncated key BEFORE redacting/truncating the key.
            let key_is_sensitive = is_sensitive_key(trimmed_key);
            let clean_key = truncate_utf8(&redact_text(trimmed_key), 64);
            if clean_key.is_empty() {
                continue;
            }
            let clean_value = if key_is_sensitive || is_sensitive_key(&clean_key) {
                REDACTED_PLACEHOLDER.to_owned()
            } else {
                truncate_utf8(&redact_text(&raw_value), 512)
            };
            safe_fields.insert(clean_key, clean_value);
        }

        PreparedDiagnosticRecord {
            timestamp_ms,
            severity,
            component: safe_component,
            message: safe_message,
            fields: safe_fields,
        }
    }

    /// Insert a previously prepared redacted record into the bounded ring buffer.
    pub fn push_prepared(&mut self, prepared: PreparedDiagnosticRecord) -> DiagnosticEntry {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.saturating_add(1);

        let entry = DiagnosticEntry {
            sequence,
            timestamp_ms: prepared.timestamp_ms,
            severity: prepared.severity,
            component: prepared.component,
            message: prepared.message,
            fields: prepared.fields,
        };

        let entry_bytes = estimate_entry_bytes(&entry);
        while self.entries.len() >= self.max_entries
            || (!self.entries.is_empty()
                && self.retained_bytes.saturating_add(entry_bytes) > MAX_DIAGNOSTICS_TOTAL_BYTES)
        {
            if let Some(evicted) = self.entries.pop_front() {
                self.retained_bytes = self
                    .retained_bytes
                    .saturating_sub(estimate_entry_bytes(&evicted));
                self.dropped_count = self.dropped_count.saturating_add(1);
            }
        }

        self.retained_bytes = self.retained_bytes.saturating_add(entry_bytes);
        self.entries.push_back(entry.clone());
        entry
    }

    /// Record a diagnostic entry, redacting secrets before inserting into the ring buffer.
    pub fn record(
        &mut self,
        timestamp_ms: u64,
        severity: DiagnosticSeverity,
        component: &str,
        message: &str,
        fields: BTreeMap<String, String>,
    ) -> DiagnosticEntry {
        let prepared = Self::prepare_record(timestamp_ms, severity, component, message, fields);
        self.push_prepared(prepared)
    }

    /// Record a startup timing metric (bounded to 64 phases).
    pub fn record_startup_metric(&mut self, phase: &str, elapsed_ms: u64, recorded_at_ms: u64) {
        let safe_phase = truncate_utf8(&redact_text(phase.trim()), 64);
        if safe_phase.is_empty() {
            return;
        }
        if let Some(existing) = self
            .startup_metrics
            .iter_mut()
            .find(|metric| metric.phase == safe_phase)
        {
            existing.elapsed_ms = elapsed_ms;
            existing.recorded_at_ms = recorded_at_ms;
            return;
        }
        if self.startup_metrics.len() >= MAX_STARTUP_METRICS {
            self.startup_metrics.remove(0);
        }
        self.startup_metrics.push(StartupMetric {
            phase: safe_phase,
            elapsed_ms,
            recorded_at_ms,
        });
    }

    /// Current entries in chronological (oldest-to-newest) order.
    pub fn entries(&self) -> Vec<DiagnosticEntry> {
        self.entries.iter().cloned().collect()
    }

    /// Number of currently retained entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the ring buffer holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total number of entries evicted from the ring buffer.
    pub fn dropped_count(&self) -> u64 {
        self.dropped_count
    }

    /// Clear all buffered diagnostic entries and startup metrics.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.startup_metrics.clear();
        self.retained_bytes = 0;
    }

    /// Build a defense-in-depth redacted [`SupportBundle`] snapshot. Device, network, chat and person ids become numbered
    /// markers here and not in the buffer, so that one id has one number in the whole bundle.
    pub fn export_support_bundle(
        &self,
        app_version: &str,
        platform: &str,
        exported_at_ms: u64,
    ) -> SupportBundle {
        let mut ids = Pseudonyms::new();
        for metric in &self.startup_metrics {
            ids.learn(&metric.phase);
        }
        for entry in &self.entries {
            ids.learn(&entry.message);
            for (name, value) in &entry.fields {
                ids.learn(&format!("{name}={value}"));
            }
        }
        let entries = self
            .entries
            .iter()
            .map(|entry| {
                let mut re_redacted_fields = BTreeMap::new();
                for (k, v) in &entry.fields {
                    let safe_val = if is_sensitive_key(k) {
                        REDACTED_PLACEHOLDER.to_owned()
                    } else {
                        let text = redact_text(v);
                        ids.scrub_field(k, &serde_json::Value::String(text.clone()))
                            .unwrap_or_else(|| ids.scrub(&text))
                    };
                    re_redacted_fields.insert(ids.scrub(&redact_text(k)), safe_val);
                }
                DiagnosticEntry {
                    sequence: entry.sequence,
                    timestamp_ms: entry.timestamp_ms,
                    severity: entry.severity,
                    component: ids.scrub(&redact_text(&entry.component)),
                    message: ids.scrub(&redact_text(&entry.message)),
                    fields: re_redacted_fields,
                }
            })
            .collect();

        let startup_metrics = self
            .startup_metrics
            .iter()
            .map(|metric| StartupMetric {
                phase: ids.scrub(&metric.phase),
                ..metric.clone()
            })
            .collect();

        SupportBundle {
            schema_version: 1,
            redacted: true,
            // Set by the app when it is built. A version with four parts reads like an address.
            app_version: truncate_utf8(&redact_text(app_version.trim()), 64),
            platform: truncate_utf8(&ids.scrub(&redact_text(platform.trim())), 32),
            exported_at_ms,
            dropped_count: self.dropped_count,
            startup_metrics,
            entries,
        }
    }

    /// Serialize a defense-in-depth redacted support bundle to deterministic JSON.
    pub fn export_support_bundle_json(
        &self,
        app_version: &str,
        platform: &str,
        exported_at_ms: u64,
    ) -> Result<String, DiagnosticsError> {
        let bundle = self.export_support_bundle(app_version, platform, exported_at_ms);
        serde_json::to_string(&bundle).map_err(|err| DiagnosticsError::ExportFailed {
            reason: format!("failed to encode support bundle JSON: {err}"),
        })
    }
}

fn estimate_entry_bytes(entry: &DiagnosticEntry) -> usize {
    let field_bytes: usize = entry
        .fields
        .iter()
        .map(|(k, v)| k.len().saturating_add(v.len()))
        .sum();
    entry
        .component
        .len()
        .saturating_add(entry.message.len())
        .saturating_add(field_bytes)
        .saturating_add(64)
}
