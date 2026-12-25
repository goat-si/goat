//! `POST /api/artifacts/ai/{op}` (GOAT Artifacts P3): `window.goat.ai` behind the bridge handle.
//!
//! The shell holds the handle and passes on only `complete`, `json` and `limits` from the frame. A
//! person's `allow`, `stop`, `pause` and `resume`, and `status` for the window's own controls, come
//! from the shell itself. A running call ends when the person stops or pauses it, when a newer frame
//! replaces its own, and when its window closes.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ArtifactRecord, ArtifactSnapshotErrorCode as Code, ThreadId};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ArtifactRenderService, Handle, StorageAnswer, StorageRefusal};
use crate::artifact_ai::gate::{ArtifactAiGate, CALLS_PER_DAY, GateRefusal};
use crate::artifact_ai::{ArtifactAiProvider, MAX_PROMPT_BYTES, is_answer_schema};
use crate::artifact_snapshot::SnapshotError;

/// Largest request body: a 64 KiB prompt and a 16 KiB schema, JSON-escaped, fit.
pub const MAX_AI_BODY: usize = 512 * 1024;
/// How often a running call checks that its window and frame are still there.
const FRAME_CHECK: Duration = Duration::from_millis(500);

/// Operations that only read. A device without the right to act may ask for these.
pub const AI_READ_OPS: &[&str] = &["status", "limits"];

pub(super) struct AiBridge {
    gate: Arc<ArtifactAiGate>,
    provider: Arc<dyn ArtifactAiProvider>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AiBody {
    frame_generation: u64,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    schema: Option<Value>,
}

impl From<GateRefusal> for StorageRefusal {
    fn from(refusal: GateRefusal) -> Self {
        let status = match refusal {
            GateRefusal::ConsentRequired | GateRefusal::Paused => 403,
            GateRefusal::Storage => 500,
            _ => 429,
        };
        Self {
            status,
            code: refusal.code(),
        }
    }
}

impl From<SnapshotError> for StorageRefusal {
    fn from(error: SnapshotError) -> Self {
        match error.code {
            Code::InvalidRequest => Self::INVALID,
            Code::AiNotDeclared => Self::NOT_GRANTED,
            Code::ProviderNotIsolated => Self {
                status: 403,
                code: "provider_not_isolated",
            },
            Code::GoogleAiTransferBlocked => Self {
                status: 403,
                code: goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            },
            _ => Self {
                status: 502,
                code: "provider_failed",
            },
        }
    }
}

impl ArtifactRenderService {
    /// Turns the AI bridge on. Without it no frame is granted `ai`.
    pub fn set_ai(&self, gate: Arc<ArtifactAiGate>, provider: Arc<dyn ArtifactAiProvider>) {
        let _ = self.ai.set(AiBridge { gate, provider });
    }

    /// The artifact is gone, and so is the person's consent. A running call ends.
    pub fn forget_ai(&self, artifact: &goat2_contracts::ArtifactId) {
        if let Some(bridge) = self.ai.get() {
            let _ = bridge.gate.forget(artifact);
        }
    }

    fn still_framed(&self, bearer: Option<&str>, generation: u64) -> Result<(), StorageRefusal> {
        let (handle, current) = self.handle(bearer).map_err(|_| StorageRefusal::STALE)?;
        if handle.generation == generation && current == Some(generation) {
            Ok(())
        } else {
            Err(StorageRefusal::STALE)
        }
    }

    /// One AI call. Checks, in order: the handle, the body, the frame generation, the granted bridge
    /// and the artifact as it is now, then the operation.
    pub async fn ai(
        &self,
        bearer: Option<&str>,
        op: &str,
        body: &[u8],
    ) -> Result<StorageAnswer, StorageRefusal> {
        let (handle, current) = self.handle(bearer)?;
        let body: AiBody = serde_json::from_slice(body).map_err(|_| StorageRefusal::INVALID)?;
        if body.frame_generation != handle.generation || current != Some(handle.generation) {
            return Err(StorageRefusal::STALE);
        }
        let bridge = self
            .ai
            .get()
            .filter(|_| handle.capabilities.ai)
            .ok_or(StorageRefusal::NOT_GRANTED)?;
        let store = self.store.clone();
        let id = handle.artifact_id.clone();
        let record = tokio::task::spawn_blocking(move || store.get(&id))
            .await
            .map_err(|_| StorageRefusal::INTERNAL)?
            .map_err(|_| StorageRefusal::NOT_FOUND)?;
        if !record.capabilities.ai {
            return Err(StorageRefusal::NOT_GRANTED);
        }
        let artifact = &handle.artifact_id;
        let gate = &bridge.gate;
        let value = match op {
            "complete" | "json" => {
                let answer = self.run(bridge, &handle, bearer, &record, op, body).await?;
                json!({ "value": answer })
            }
            "limits" => {
                let status = gate.status(artifact);
                json!({ "value": {
                    "allowed": status.allowed_version.is_some(),
                    "paused": status.paused,
                    "callsLeftThisMinute": status.calls_left_minute,
                    "callsLeftToday": status.calls_left_today,
                    "bytesLeftToday": status.bytes_left_today,
                    "maxPromptBytes": MAX_PROMPT_BYTES,
                } })
            }
            "status" => status(bridge, &handle, &record),
            "allow" => {
                let version = shown_version(self, &handle).await?;
                let id = artifact.clone();
                change(gate, move |gate| gate.allow(&id, version)).await?;
                status(bridge, &handle, &record)
            }
            "stop" => {
                let id = artifact.clone();
                change(gate, move |gate| gate.stop(&id)).await?;
                status(bridge, &handle, &record)
            }
            "pause" | "resume" => {
                let paused = op == "pause";
                change(gate, move |gate| gate.set_paused(paused)).await?;
                status(bridge, &handle, &record)
            }
            _ => return Err(StorageRefusal::INVALID),
        };
        Ok(StorageAnswer {
            value,
            shell_origin: handle.shell_origin,
        })
    }

    async fn run(
        &self,
        bridge: &AiBridge,
        handle: &Handle,
        bearer: Option<&str>,
        record: &ArtifactRecord,
        op: &str,
        body: AiBody,
    ) -> Result<Value, StorageRefusal> {
        let prompt = body
            .prompt
            .filter(|p| !p.trim().is_empty() && p.len() <= MAX_PROMPT_BYTES)
            .ok_or(StorageRefusal::INVALID)?;
        let schema = body.schema;
        if schema
            .as_ref()
            .is_some_and(|s| op != "json" || !is_answer_schema(s))
        {
            return Err(StorageRefusal::INVALID);
        }
        // Consent comes first, so a page that was never allowed learns nothing about the machine.
        bridge.gate.may_run(&handle.artifact_id)?;
        let holder = holder(record);
        bridge.provider.model(&holder)?;
        let mut changes = bridge.gate.changes();
        let free_text_json = op == "json" && schema.is_none();
        let gate = bridge.gate.clone();
        let (artifact, asked) = (handle.artifact_id.clone(), prompt.clone());
        let more = schema.as_ref().map_or(0, |s| s.to_string().len());
        let admission = tokio::task::spawn_blocking(move || gate.admit(&artifact, &asked, more))
            .await
            .map_err(|_| StorageRefusal::INTERNAL)??;
        let completion = (bridge.provider).complete(&holder, record.capabilities, prompt, schema);
        let ended = async {
            loop {
                tokio::select! {
                    _ = changes.changed() => {}
                    () = tokio::time::sleep(FRAME_CHECK) => {}
                }
                if let Err(refusal) = bridge.gate.may_run(&handle.artifact_id) {
                    return StorageRefusal::from(refusal);
                }
                if let Err(refusal) = self.still_framed(bearer, handle.generation) {
                    return refusal;
                }
            }
        };
        let answer = tokio::select! {
            biased;
            refusal = ended => return Err(refusal),
            answer = completion => answer?,
        };
        admission.answered(answer.to_string().len());
        // The person may have stopped it, or the frame gone, in the moment it answered.
        bridge.gate.may_run(&handle.artifact_id)?;
        self.still_framed(bearer, handle.generation)?;
        if free_text_json {
            return answer
                .as_str()
                .and_then(|text| serde_json::from_str(text.trim()).ok())
                .ok_or(StorageRefusal {
                    status: 502,
                    code: "provider_failed",
                });
        }
        Ok(answer)
    }
}

/// A person's change of consent or pause, which the gate writes to disk.
async fn change(
    gate: &Arc<ArtifactAiGate>,
    change: impl FnOnce(&ArtifactAiGate) -> Result<(), GateRefusal> + Send + 'static,
) -> Result<(), StorageRefusal> {
    let gate = gate.clone();
    tokio::task::spawn_blocking(move || change(&gate))
        .await
        .map_err(|_| StorageRefusal::INTERNAL)?
        .map_err(StorageRefusal::from)
}

/// The number of the version the frame shows; a version pruned since is stale.
async fn shown_version(
    svc: &ArtifactRenderService,
    handle: &Handle,
) -> Result<u32, StorageRefusal> {
    let (store, id, version_id) = (
        svc.store.clone(),
        handle.artifact_id.clone(),
        handle.version_id.clone(),
    );
    tokio::task::spawn_blocking(move || store.versions(&id))
        .await
        .map_err(|_| StorageRefusal::INTERNAL)?
        .map_err(|_| StorageRefusal::NOT_FOUND)?
        .into_iter()
        .find(|v| v.version_id == version_id)
        .map(|v| v.version)
        .ok_or(StorageRefusal::STALE)
}

/// Where the host keeps what the artifact's text may hold: its chat, or its own id without one.
fn holder(record: &ArtifactRecord) -> ThreadId {
    let own = || ThreadId::new(record.artifact_id.as_str());
    record.thread_id.clone().unwrap_or_else(own)
}

/// What the window's own controls show.
fn status(bridge: &AiBridge, handle: &Handle, record: &ArtifactRecord) -> Value {
    let status = bridge.gate.status(&handle.artifact_id);
    let model = bridge.provider.model(&holder(record));
    json!({ "value": {
        "allowed": status.allowed_version.is_some(),
        "paused": status.paused,
        "changedSinceConsent": status.allowed_version.is_some_and(|v| v != record.latest_version),
        "callsLeftToday": status.calls_left_today,
        "callsPerDay": CALLS_PER_DAY,
        "model": model.as_ref().ok(),
        "unavailable": model.as_ref().err().map(|e| StorageRefusal::from(e.clone()).code),
    } })
}
