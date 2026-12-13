//! This machine's owner name and machine name (Part 10, PRD part10 identity.md): "identity_read" for first run and
//! the account menu, "identity_set" to confirm or change them. The owner name lives in Pen's signed, mesh-wide owner
//! record (control op "owner"); the machine name is this node's Pen name (op "name"). Confirmation is recorded on
//! this machine in "<data dir>/identity-confirmed", so every machine shows first run once even when another one
//! already set the owner name.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{IdentityAccountMode, MachineIdentity, MachineRef};
use goat2_fleet::naming::{self, TailscaleRead};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

/// Written by a successful "identity_set" on this machine.
pub const CONFIRMED_FILE: &str = "identity-confirmed";
const PEN_ANSWER_CAP: u64 = 256 * 1024;
const PEN_READ_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OWNER_NAME: usize = 64;

/// What the host reads about this computer besides Pen (tests replace it; production runs Tailscale's CLI).
pub trait IdentityProbes: Send + Sync {
    fn tailscale(&self) -> TailscaleRead;
    fn system_full_name(&self) -> Option<String>;
    /// The computer's own label (macOS ComputerName, Linux pretty hostname, else the hostname).
    fn machine_label(&self) -> String;
}

/// The real computer.
pub struct SystemProbes;

impl IdentityProbes for SystemProbes {
    fn tailscale(&self) -> TailscaleRead {
        naming::read_tailscale()
    }
    fn system_full_name(&self) -> Option<String> {
        naming::system_full_name()
    }
    fn machine_label(&self) -> String {
        goat2_fleet::label::machine_label()
    }
}

/// Why "identity_set" did not finish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityError {
    /// The request asked for something Pen cannot take (a person can fix it).
    Invalid(String),
    /// Pen is not running here, or is too old for an owner name.
    Unavailable(String),
}

/// One control op on this machine's Pen node: the answer line, or why there is none. An answer carrying
/// "error" is a refusal and comes back as Err with Pen's text.
async fn pen_call(
    data_dir: &Path,
    request: Value,
    deadline: Duration,
) -> Result<Value, IdentityError> {
    let node = goat2_host_peer::pen::pen_node(data_dir);
    let stream = tokio::time::timeout(Duration::from_secs(5), goat2_mesh::pen::connect(&node))
        .await
        .map_err(|_| IdentityError::Unavailable("This machine's Pen did not answer.".into()))?
        .map_err(|_| IdentityError::Unavailable("This machine's Pen is not running.".into()))?;
    let (read, mut write) = tokio::io::split(stream);
    let mut line =
        serde_json::to_vec(&request).map_err(|e| IdentityError::Unavailable(e.to_string()))?;
    line.push(b'\n');
    let answer = tokio::time::timeout(deadline, async {
        write.write_all(&line).await?;
        let mut buf = Vec::new();
        BufReader::new(read)
            .take(PEN_ANSWER_CAP)
            .read_until(b'\n', &mut buf)
            .await?;
        Ok::<_, std::io::Error>(buf)
    })
    .await
    .map_err(|_| IdentityError::Unavailable("This machine's Pen did not answer.".into()))?
    .map_err(|_| IdentityError::Unavailable("This machine's Pen closed the connection.".into()))?;
    let value: Value = serde_json::from_slice(&answer).map_err(|_| {
        IdentityError::Unavailable("This machine's Pen gave an answer GOAT cannot read.".into())
    })?;
    if let Some(err) = value.get("error").and_then(Value::as_str) {
        return Err(IdentityError::Invalid(err.chars().take(300).collect()));
    }
    Ok(value)
}

/// One control op on this machine's Pen node with the read deadline (code_join answers).
pub(crate) async fn pen_request(data_dir: &Path, request: Value) -> Result<Value, IdentityError> {
    pen_call(data_dir, request, PEN_READ_TIMEOUT).await
}

/// One control op on this machine's Pen node with its own deadline (decommission leave and revoke, #4437).
pub async fn pen_request_within(
    data_dir: &Path,
    request: Value,
    deadline: Duration,
) -> Result<Value, IdentityError> {
    pen_call(data_dir, request, deadline).await
}

/// Pen's `ls` on this machine (tailnet_peers_list reads the members' addresses from it).
pub async fn pen_ls(data_dir: &Path) -> Result<Value, IdentityError> {
    pen_call(data_dir, json!({"op": "ls"}), PEN_READ_TIMEOUT).await
}

fn owner_of(status: &Value) -> Option<String> {
    status
        .get("owner")
        .and_then(|o| o.get("ownerName"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|n| !n.trim().is_empty())
}

fn confirmed(data_dir: &Path) -> bool {
    data_dir.join(CONFIRMED_FILE).is_file()
}

/// The machine name a person chose for this machine, as an identity answer tells it (#5795): `Some(Some(name))`
/// once it is confirmed (an owner name and identity_set's marker), `Some(None)` while Pen names the machine but
/// nobody confirmed the name, `None` when Pen did not answer (whatever was known stays).
pub fn chosen_machine_name(identity: &MachineIdentity) -> Option<Option<String>> {
    let name = identity.machine_name.clone()?;
    Some((!identity.needs_confirmation).then_some(name))
}

/// [chosen_machine_name] read straight from Pen with one status call and no probes, for the host's start.
pub async fn confirmed_machine_name(data_dir: &Path) -> Option<Option<String>> {
    let status = pen_call(data_dir, json!({"op": "status"}), PEN_READ_TIMEOUT)
        .await
        .ok()?;
    let name = status
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| naming::valid_machine_name(n))?
        .to_owned();
    Some((owner_of(&status).is_some() && confirmed(data_dir)).then_some(name))
}

/// How long the host's start waits between reads while Pen does not answer yet (about two minutes in all): the host
/// starts Pen itself, so Pen is often not up when the host reads it first.
pub const STARTUP_PEN_WAITS: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(30),
    Duration::from_secs(30),
];

/// [confirmed_machine_name], read again after each of `waits` while Pen does not answer; None when it never did.
pub async fn confirmed_machine_name_once_up(
    data_dir: &Path,
    waits: &[Duration],
) -> Option<Option<String>> {
    let mut waits = waits.iter();
    loop {
        if let Some(chosen) = confirmed_machine_name(data_dir).await {
            return Some(chosen);
        }
        tokio::time::sleep(*waits.next()?).await;
    }
}

/// The machine name a person chose in Pen, shown on this machine's fleet rows instead of the OS label (#5795).
/// Pen reads apply in the order they started: a read that started before an applied one never overwrites it.
#[derive(Debug, Default)]
pub struct ChosenMachineName {
    tickets: AtomicU64,
    held: Mutex<(u64, Option<String>)>,
}

impl ChosenMachineName {
    /// A ticket to take before a Pen read whose answer goes to [Self::apply].
    pub fn ticket(&self) -> u64 {
        self.tickets.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Keeps what a Pen read under `ticket` found ([chosen_machine_name]); a Pen that did not answer changes
    /// nothing. True when the shown name changed.
    pub fn apply(&self, ticket: u64, chosen: Option<Option<String>>) -> bool {
        let Some(name) = chosen else {
            return false;
        };
        let mut held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        if ticket <= held.0 {
            return false;
        }
        held.0 = ticket;
        let changed = held.1 != name;
        held.1 = name;
        changed
    }

    /// `machine` named by the confirmed name, when there is one; the node id never changes.
    pub fn name(&self, machine: MachineRef) -> MachineRef {
        let held = self.held.lock().unwrap_or_else(|p| p.into_inner());
        held.1
            .as_deref()
            .and_then(|name| goat2_fleet::machine_ref(&machine.node_id, name))
            .unwrap_or(machine)
    }
}

/// "identity_read": Pen's status and member list plus the probes. Pen not running reads as no machine name and
/// nothing to confirm (first run cannot save without it, so it never blocks the app).
pub async fn read(data_dir: &Path, probes: Arc<dyn IdentityProbes>) -> MachineIdentity {
    let status = pen_call(data_dir, json!({"op": "status"}), PEN_READ_TIMEOUT)
        .await
        .ok();
    let ls = match status {
        Some(_) => pen_call(data_dir, json!({"op": "ls"}), PEN_READ_TIMEOUT)
            .await
            .ok(),
        None => None,
    };
    let (tailscale, full_name, label) = tokio::task::spawn_blocking(move || {
        (
            probes.tailscale(),
            probes.system_full_name(),
            probes.machine_label(),
        )
    })
    .await
    .unwrap_or_else(|_| (TailscaleRead::missing(), None, String::new()));
    let machine_name = status
        .as_ref()
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
        .filter(|n| naming::valid_machine_name(n))
        .map(str::to_owned);
    let owner_name = status.as_ref().and_then(owner_of);
    let machines = ls
        .as_ref()
        .and_then(|l| l.get("members"))
        .and_then(Value::as_array)
        .map(|m| m.len() as u32)
        .or_else(|| {
            status
                .as_ref()
                .and_then(|s| s.get("members"))
                .and_then(Value::as_u64)
                .map(|n| n as u32)
        })
        .unwrap_or(0);
    let signed_out_marker = data_dir.join("pen").join("account-signed-out").exists();
    let account = if !signed_out_marker
        && ls
            .as_ref()
            .and_then(|l| l.get("account"))
            .is_some_and(|a| !a.is_null())
    {
        IdentityAccountMode::Account
    } else {
        IdentityAccountMode::Anonymous
    };
    let shared_name = machine_name
        .as_deref()
        .and_then(|n| naming::shared_name_reason(n, &tailscale));
    // A better name only when the current one is likely shared and the computer's own label gives a different,
    // unshared one (Cursor Cloud VMs label themselves "cursor" too, so they get none and a person types one).
    let suggested_machine_name = shared_name.and_then(|_| {
        naming::machine_name_from_label(&label)
            .filter(|s| Some(s.as_str()) != machine_name.as_deref())
            .filter(|s| naming::shared_name_reason(s, &tailscale).is_none())
    });
    let suggested_owner_name = naming::suggested_owner_name(&tailscale, full_name)
        .map(|n| n.chars().take(MAX_OWNER_NAME).collect::<String>());
    let needs_confirmation =
        machine_name.is_some() && (owner_name.is_none() || !confirmed(data_dir));
    MachineIdentity {
        owner_name,
        machine_name,
        suggested_owner_name,
        suggested_machine_name,
        shared_name,
        account,
        tailscale: tailscale.state,
        machines,
        needs_confirmation,
    }
}

/// Pen's owner-name rule (CONTRACT.md "owner"): 1 to 64 characters, not blank, no control or format characters.
fn valid_owner_name(name: &str) -> bool {
    let n = name.chars().count();
    (1..=MAX_OWNER_NAME).contains(&n)
        && !name.trim().is_empty()
        && !name.chars().any(|c| c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
}

/// "identity_set": checks both names before writing either, renames this machine, signs the owner name, marks both
/// confirmed here and answers the new state.
pub async fn set(
    data_dir: &Path,
    probes: Arc<dyn IdentityProbes>,
    owner_name: Option<String>,
    machine_name: Option<String>,
) -> Result<MachineIdentity, IdentityError> {
    let owner_name = owner_name.map(|n| n.trim().to_owned());
    if let Some(o) = &owner_name
        && !valid_owner_name(o)
    {
        return Err(IdentityError::Invalid(
            "An owner name is 1 to 64 characters, with no control characters.".into(),
        ));
    }
    if let Some(m) = &machine_name
        && !naming::valid_machine_name(m)
    {
        return Err(IdentityError::Invalid(
            "A machine name is 1 to 32 lowercase letters, digits, dots, dashes or underscores, starting with a letter or digit.".into(),
        ));
    }
    let status = pen_call(data_dir, json!({"op": "status"}), PEN_READ_TIMEOUT).await?;
    if owner_name.is_none() && owner_of(&status).is_none() {
        return Err(IdentityError::Invalid("Enter an owner name.".into()));
    }
    let current = status
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    // Check before writing anything: a name another member holds is refused here.
    let rename = machine_name.as_deref().filter(|m| *m != current);
    if let Some(m) = rename {
        let ls = pen_call(data_dir, json!({"op": "ls"}), PEN_READ_TIMEOUT).await?;
        let taken = ls
            .get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|member| member.get("self").and_then(Value::as_bool) != Some(true))
            .filter_map(|member| member.get("name").and_then(Value::as_str))
            .any(|n| n.eq_ignore_ascii_case(m));
        if taken {
            return Err(IdentityError::Invalid(format!(
                "Another machine in your fleet is already called \"{m}\". Pick a different name."
            )));
        }
    }
    // The owner name first (an older Pen refuses it before anything changed), then the rename; a rename that fails
    // after the owner name was signed says which half took.
    let mut owner_signed = false;
    if let Some(o) = owner_name
        .as_deref()
        .filter(|o| owner_of(&status).as_deref() != Some(*o))
    {
        let answer = match pen_call(
            data_dir,
            json!({"op": "owner", "ownerName": o}),
            PEN_WRITE_TIMEOUT,
        )
        .await
        {
            Err(IdentityError::Invalid(text)) if text.contains("unknown op") => {
                return Err(IdentityError::Unavailable(
                    "This machine's Pen is too old to keep an owner name. Update GOAT and try again.".into(),
                ));
            }
            other => other?,
        };
        if owner_of(&answer).as_deref() != Some(o) {
            return Err(IdentityError::Invalid(
                "Pen did not take the owner name.".into(),
            ));
        }
        owner_signed = true;
    }
    if let Some(m) = rename {
        let partial = |e: IdentityError| {
            if !owner_signed {
                return e;
            }
            match e {
                // Pen answered with a refusal: the rename did not happen.
                IdentityError::Invalid(t) => IdentityError::Invalid(format!(
                    "Your owner name was saved, but this machine was not renamed: {t}"
                )),
                // No answer (timeout, lost connection): Pen may still have taken the rename.
                IdentityError::Unavailable(t) => IdentityError::Unavailable(format!(
                    "Your owner name was saved, but GOAT could not confirm whether this machine was renamed: {t}"
                )),
            }
        };
        let answer = pen_call(
            data_dir,
            json!({"op": "name", "name": m}),
            PEN_WRITE_TIMEOUT,
        )
        .await
        .map_err(partial)?;
        if answer.get("name").and_then(Value::as_str) != Some(m) {
            return Err(partial(IdentityError::Invalid(format!(
                "Pen did not take the name \"{m}\"."
            ))));
        }
    }
    let marker = json!({"confirmedAt": chrono::Utc::now().timestamp_millis()}).to_string();
    let tmp = data_dir.join(format!("{CONFIRMED_FILE}.tmp"));
    std::fs::write(&tmp, marker)
        .and_then(|()| std::fs::rename(&tmp, data_dir.join(CONFIRMED_FILE)))
        .map_err(|e| {
            IdentityError::Unavailable(format!("GOAT could not record the confirmation: {e}"))
        })?;
    Ok(read(data_dir, probes).await)
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
