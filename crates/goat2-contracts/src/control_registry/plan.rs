//! The typed plan agents send to `control.plan` and `control.run`: its bounds, the values its steps take, how the
//! registry classes them, its hash, and the review a person or an agent reads.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::ControlRiskClass::{R2Sensitive, R3Destructive, R4TrustRoot};
use super::{ControlDescriptor, ControlRiskClass, ControlWrite, control};
use crate::{ClientFrame, ExpectedAccount, HostSettings, MachineRef};

/// The only plan schema this build reads.
pub const ACTION_PLAN_SCHEMA: u16 = 1;
/// The most steps one plan may hold.
pub const MAX_PLAN_STEPS: usize = 64;
/// The most steps that may run at the same time.
pub const MAX_PLAN_PARALLEL: u8 = 4;
/// The most bytes a plan may take as JSON.
pub const MAX_PLAN_BYTES: usize = 64 * 1024;
const MAX_STEP_ID_BYTES: usize = 64;
const MAX_NAME_UTF16: usize = 256;
const PLAN_HASH_DOMAIN: &[u8] = b"goat2.control.plan/1\0";

/// Why a plan is refused. The message never repeats a value from the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    Schema,
    StepCount,
    MaxParallel,
    TooLarge,
    StepId,
    Host(String),
    Name(&'static str),
    Account,
    UnknownSetting,
    NotWritable { id: &'static str, how: &'static str },
    Value(&'static str),
    DuplicateTarget(&'static str),
    TrustRoot(&'static str),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema => write!(f, "schema must be {ACTION_PLAN_SCHEMA}"),
            Self::StepCount => write!(f, "steps must hold 1 to {MAX_PLAN_STEPS} steps"),
            Self::MaxParallel => write!(f, "maxParallel must be 1 to {MAX_PLAN_PARALLEL}"),
            Self::TooLarge => write!(f, "the plan is larger than {MAX_PLAN_BYTES} bytes"),
            Self::StepId => write!(
                f,
                "every step needs its own id of 1 to {MAX_STEP_ID_BYTES} letters, digits, '.', '_' or '-'"
            ),
            Self::Host(step) => write!(f, "step '{step}' names no valid host"),
            Self::Name(field) => write!(
                f,
                "{field} must be 1 to {MAX_NAME_UTF16} characters without control characters"
            ),
            Self::Account => write!(
                f,
                "set_default_account needs an instanceId, or expected with the full address of the account; a masked address names nobody"
            ),
            Self::UnknownSetting => write!(f, "no such setting; find its key with control.find"),
            Self::NotWritable { id, how } => {
                write!(
                    f,
                    "'{id}' cannot be part of a plan; it is changed with {how}"
                )
            }
            Self::Value(id) => write!(f, "the value for '{id}' does not fit that setting"),
            Self::DuplicateTarget(id) => write!(
                f,
                "two steps change '{id}' on the same machine; keep one of them"
            ),
            Self::TrustRoot(id) => write!(
                f,
                "'{id}' decides whom this machine trusts; only a person does it, in GOAT itself"
            ),
        }
    }
}

impl std::error::Error for PlanError {}

/// A setting and a value that setting accepts. It can only be made by decoding the value as the field of
/// `ClientFrame::UpdateSettings` with that name, so no other JSON gets through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingUpdate {
    key: &'static str,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSettingUpdate {
    key: String,
    value: Value,
}

impl<'de> Deserialize<'de> for SettingUpdate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawSettingUpdate::deserialize(deserializer)?;
        Self::new(&raw.key, raw.value).map_err(serde::de::Error::custom)
    }
}

impl SettingUpdate {
    pub fn new(key: &str, value: Value) -> Result<Self, PlanError> {
        let control = control(key)
            .filter(|control| control.is_setting())
            .ok_or(PlanError::UnknownSetting)?;
        let id = control.id;
        match control.write {
            ControlWrite::UpdateSettings => {}
            ControlWrite::Dedicated(how) => return Err(PlanError::NotWritable { id, how }),
            ControlWrite::Frame | ControlWrite::Never => {
                let how = "nothing: the host reports it";
                return Err(PlanError::NotWritable { id, how });
            }
        }
        let frame: ClientFrame = serde_json::from_value(json!({
            "type": "update_settings", "reqId": "plan", "clientRequestId": "plan", id: value.clone(),
        }))
        .map_err(|_| PlanError::Value(id))?;
        // Unlike the file, the frame may pass over a field it does not know inside a value. A plan must not.
        let mut unknown = false;
        let as_setting: Result<HostSettings, _> =
            serde_ignored::deserialize(json!({ id: value }), |_| unknown = true);
        if as_setting.is_ok() && unknown {
            return Err(PlanError::Value(id));
        }
        let value = serde_json::to_value(frame)
            .ok()
            .and_then(|mut frame| frame.as_object_mut()?.remove(id))
            .ok_or(PlanError::Value(id))?;
        Ok(Self { key: id, value })
    }

    pub fn key(&self) -> &'static str {
        self.key
    }

    pub fn value(&self) -> &Value {
        &self.value
    }
}

/// A control action with its own typed arguments. Each `type` is the `ClientFrame` it stands for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlFrame {
    SetMachineEnabled { node_id: String, enabled: bool },
    ForgetMachine { node_id: String },
    RemoveMcpServer { name: String },
    DeleteProviderInstance { instance_id: String },
    DeleteBot { bot_id: String },
    DeleteThread { thread_id: String },
}

impl ControlFrame {
    fn parts(&self) -> (&'static str, &'static str, &str) {
        match self {
            Self::SetMachineEnabled { node_id, .. } => ("set_machine_enabled", "nodeId", node_id),
            Self::ForgetMachine { node_id } => ("forget_machine", "nodeId", node_id),
            Self::RemoveMcpServer { name } => ("remove_mcp_server", "name", name),
            Self::DeleteProviderInstance { instance_id } => {
                ("delete_provider_instance", "instanceId", instance_id)
            }
            Self::DeleteBot { bot_id } => ("delete_bot", "botId", bot_id),
            Self::DeleteThread { thread_id } => ("delete_thread", "threadId", thread_id),
        }
    }
}

/// What one step does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ControlAction {
    /// Make sure an account of a provider exists. Signing in stays with the person.
    EnsureProviderAccount { driver: String, instance_id: String },
    /// Choose the account new work of a provider uses: by its id, by the account it has to be signed in to, or both.
    SetDefaultAccount {
        driver: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance_id: Option<String>,
        /// Nothing changes unless the account is confirmed as this one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected: Option<ExpectedAccount>,
    },
    /// Change one host setting.
    UpdateSetting(SettingUpdate),
    /// Run one of the listed control actions.
    InvokeControlFrame { frame: ControlFrame },
}

/// How the registry classes one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionRisk {
    pub control: &'static ControlDescriptor,
    pub risk: ControlRiskClass,
    pub expands_access: bool,
}

impl ControlAction {
    fn control_id(&self) -> &'static str {
        match self {
            Self::EnsureProviderAccount { .. } => "set_provider_instance",
            Self::SetDefaultAccount { .. } => "patch_provider_accounts",
            Self::UpdateSetting(update) => update.key(),
            Self::InvokeControlFrame { frame } => frame.parts().0,
        }
    }

    /// The new value a dry run shows. An address is masked.
    pub fn after(&self) -> Value {
        match self {
            Self::UpdateSetting(update) => update.value().clone(),
            Self::EnsureProviderAccount {
                driver,
                instance_id,
            } => json!({ "driver": driver, "instanceId": instance_id }),
            Self::SetDefaultAccount {
                driver,
                instance_id,
                expected,
            } => {
                let mut after = json!({ "driver": driver });
                if let Some(instance_id) = instance_id {
                    after["instanceId"] = json!(instance_id);
                }
                if let Some(expected) = expected {
                    after["account"] = json!(expected.masked());
                    if let Some(account_id) = &expected.account_id {
                        after["accountId"] = json!(account_id);
                    }
                }
                after
            }
            Self::InvokeControlFrame { frame } => json!(frame),
        }
    }

    pub fn classify(&self) -> Result<ActionRisk, PlanError> {
        let control = control(self.control_id()).ok_or(PlanError::UnknownSetting)?;
        let (risk, expands_access) = control.risk_for(&self.after());
        if risk >= R4TrustRoot {
            return Err(PlanError::TrustRoot(control.id));
        }
        Ok(ActionRisk {
            control,
            risk,
            expands_access,
        })
    }

    /// What the step changes, so two steps never race for it.
    fn target(&self) -> (&'static str, &str) {
        match self {
            Self::EnsureProviderAccount { instance_id, .. } => (self.control_id(), instance_id),
            Self::SetDefaultAccount { driver, .. } => (self.control_id(), driver),
            Self::UpdateSetting(update) => (update.key(), ""),
            Self::InvokeControlFrame { frame } => (self.control_id(), frame.parts().2),
        }
    }

    fn check(&self) -> Result<(), PlanError> {
        match self {
            Self::EnsureProviderAccount {
                driver,
                instance_id,
            } => {
                check_name("driver", driver)?;
                check_name("instanceId", instance_id)
            }
            Self::SetDefaultAccount {
                driver,
                instance_id,
                expected,
            } => {
                check_name("driver", driver)?;
                if let Some(instance_id) = instance_id {
                    check_name("instanceId", instance_id)?;
                }
                match expected {
                    Some(expected) if !expected.is_valid() => Err(PlanError::Account),
                    None if instance_id.is_none() => Err(PlanError::Account),
                    _ => Ok(()),
                }
            }
            Self::UpdateSetting(_) => Ok(()),
            Self::InvokeControlFrame { frame } => {
                let (_, field, name) = frame.parts();
                check_name(field, name)
            }
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.encode_utf16().count() <= MAX_NAME_UTF16
        && !name.chars().any(char::is_control)
}

fn check_name(field: &'static str, name: &str) -> Result<(), PlanError> {
    valid_name(name).then_some(()).ok_or(PlanError::Name(field))
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionStep {
    /// Names the step in results. Unique in the plan.
    pub id: String,
    /// The machine it runs on. Absent means this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub action: ControlAction,
}

/// A checked plan. It cannot be made or decoded with a wrong schema, step count or parallelism.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", try_from = "RawActionPlan")]
pub struct ActionPlan {
    schema: u16,
    steps: Vec<ActionStep>,
    max_parallel: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawActionPlan {
    schema: u16,
    steps: Vec<ActionStep>,
    max_parallel: u8,
}

impl TryFrom<RawActionPlan> for ActionPlan {
    type Error = PlanError;

    fn try_from(raw: RawActionPlan) -> Result<Self, PlanError> {
        if raw.schema != ACTION_PLAN_SCHEMA {
            return Err(PlanError::Schema);
        }
        Self::new(raw.steps, raw.max_parallel)
    }
}

impl ActionPlan {
    pub fn new(mut steps: Vec<ActionStep>, max_parallel: u8) -> Result<Self, PlanError> {
        if steps.is_empty() || steps.len() > MAX_PLAN_STEPS {
            return Err(PlanError::StepCount);
        }
        if !(1..=MAX_PLAN_PARALLEL).contains(&max_parallel) {
            return Err(PlanError::MaxParallel);
        }
        let mut ids = HashSet::new();
        for step in &mut steps {
            let id_ok = !step.id.is_empty()
                && step.id.len() <= MAX_STEP_ID_BYTES
                && step
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
            if !id_ok || !ids.insert(step.id.clone()) {
                return Err(PlanError::StepId);
            }
            if let Some(host) = &step.host {
                if !valid_name(host) {
                    return Err(PlanError::Host(step.id.clone()));
                }
                let host = host.trim();
                step.host = (!host.eq_ignore_ascii_case("local")).then(|| host.to_owned());
            }
            step.action.check()?;
            step.action.classify()?;
        }
        let mut targets = HashSet::new();
        for step in &steps {
            let target = step.action.target();
            if !targets.insert((step.host.as_deref(), target)) {
                return Err(PlanError::DuplicateTarget(target.0));
            }
        }
        let plan = Self {
            schema: ACTION_PLAN_SCHEMA,
            steps,
            max_parallel,
        };
        if canonical_json(&json!(plan)).len() > MAX_PLAN_BYTES {
            return Err(PlanError::TooLarge);
        }
        Ok(plan)
    }

    pub fn schema(&self) -> u16 {
        self.schema
    }

    pub fn steps(&self) -> &[ActionStep] {
        &self.steps
    }

    pub fn max_parallel(&self) -> u8 {
        self.max_parallel
    }

    /// The same plan with each step's host replaced by what `resolve` returns. Two names of one machine then count
    /// as one, so this can refuse a plan that looked fine.
    pub fn with_hosts<E: From<PlanError>>(
        &self,
        mut resolve: impl FnMut(Option<&str>) -> Result<Option<String>, E>,
    ) -> Result<Self, E> {
        let mut steps = self.steps.clone();
        for step in &mut steps {
            step.host = resolve(step.host.as_deref())?;
        }
        Ok(Self::new(steps, self.max_parallel)?)
    }

    /// The highest risk in the plan.
    pub fn highest_risk(&self) -> ControlRiskClass {
        self.risks().max().unwrap_or(R3Destructive)
    }

    fn risks(&self) -> impl Iterator<Item = ControlRiskClass> + '_ {
        self.steps.iter().map(|step| {
            step.action
                .classify()
                .map_or(R4TrustRoot, |class| class.risk)
        })
    }

    /// Which steps run together, by index and in order: at most `maxParallel` at once, and the first sensitive or
    /// destructive step alone, so a bad change shows on one machine before it reaches the next.
    pub fn batches(&self) -> Vec<Vec<usize>> {
        let mut batches: Vec<Vec<usize>> = Vec::new();
        let mut open: Vec<usize> = Vec::new();
        let mut canary_ran = false;
        for (index, risk) in self.risks().enumerate() {
            if risk >= R2Sensitive && !canary_ran {
                canary_ran = true;
                if !open.is_empty() {
                    batches.push(std::mem::take(&mut open));
                }
                batches.push(vec![index]);
                continue;
            }
            open.push(index);
            if open.len() == usize::from(self.max_parallel) {
                batches.push(std::mem::take(&mut open));
            }
        }
        if !open.is_empty() {
            batches.push(open);
        }
        batches
    }

    /// SHA-256 of the plan with sorted keys, so the same plan always has the same hash and any change gives another.
    pub fn plan_hash(&self) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(PLAN_HASH_DOMAIN);
        hasher.update(canonical_json(&json!(self)).as_bytes());
        hasher.finalize().into()
    }

    /// [Self::plan_hash] in lowercase hex.
    pub fn plan_hash_hex(&self) -> String {
        self.plan_hash()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

/// JSON without spaces and with the keys of every object sorted.
fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(fields) => {
            let sorted: BTreeMap<&String, String> = fields
                .iter()
                .map(|(key, value)| (key, canonical_json(value)))
                .collect();
            let fields: Vec<String> = sorted
                .into_iter()
                .map(|(key, value)| format!("{}:{value}", json!(key)))
                .collect();
            format!("{{{}}}", fields.join(","))
        }
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

/// What a step would change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlDiff {
    /// The value now. Absent when it is hidden or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    /// The value now belongs to the person and is not shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before_hidden: bool,
    pub after: Value,
    /// Whether the step changes anything. Absent when the value now is not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<bool>,
}

/// One step as a person or an agent reviews it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlStepReview {
    pub id: String,
    pub control: String,
    /// The other machine it runs on. Absent means this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineRef>,
    pub risk: ControlRiskClass,
    pub expands_access: bool,
    pub undoable: bool,
    pub diff: ControlDiff,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
}

/// A step an undo leaves out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlSkippedStep {
    pub id: String,
    pub reason: String,
}

/// A whole plan as a person or an agent reviews it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlPlanReview {
    pub plan_hash: String,
    pub highest_risk: ControlRiskClass,
    pub needs_human: bool,
    /// The plan the hash belongs to, with every host replaced by its machine id.
    pub plan: ActionPlan,
    /// The ids of the steps that run together, in order.
    pub batches: Vec<Vec<String>>,
    pub steps: Vec<ControlStepReview>,
    /// What an undo left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<ControlSkippedStep>,
}
