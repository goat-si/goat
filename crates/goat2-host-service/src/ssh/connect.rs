//! Add a machine over SSH: check the host, review and pin its key, check key sign-in, install GOAT there and join it
//! to this fleet (`ssh_connect`), list the hosts to pick from (`ssh_hosts_list`) and forget GOAT's alias
//! (`ssh_forget`).
//!
//! Adapted from GOAT 1 `apps/server/src/sshRemote/SshDeviceAdd.ts:131-447` and `SshHostSetup.ts:311-836` @ 916b5ccc1b2:
//! a configured alias whose key the person's known_hosts already trusts is used as is; an address, or an alias whose
//! key nobody approved, gets a GOAT alias pinned to the key the person approved. Approval is a single-use review
//! token bound to the request, the resolved endpoint and the key (v1's probe id, sshHost.ts:283-286); on approval
//! GOAT resolves and collects again and pins only when all three still match. A changed key is refused, never re-pinned.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    MachineRef, SshConnectFailure, SshConnectOutcome, SshConnectResult, SshConnectStep,
    SshForgetResult, SshHostKey, SshHostList, SshHostPrepareResult, SshHostPrepareStatus,
    SshHostSource,
};
use tokio::time::Instant;

use super::config_hosts::{ResolvedSsh, list_ssh_hosts};
use super::destination::{SshDestination, parse_ssh_destination};
use super::host_key::{
    CollectedKey, HostKeyState, SignIn, SshRunner, check_sign_in, collect_host_key,
    destination_args, probe_host_key, resolve,
};
use super::pin::{PinError, check_effective, forget, managed_alias, pinned_key, write_pin};

/// How long a review token stays usable (the person reads a fingerprint and decides).
pub const TRUST_TOKEN_TTL: Duration = Duration::from_secs(10 * 60);
/// Pending reviews held at most (oldest dropped first).
const MAX_PENDING: usize = 64;
/// How long GOAT waits for the host to show up in this fleet after its install.
pub const JOIN_WAIT: Duration = Duration::from_secs(90);
const JOIN_POLL: Duration = Duration::from_secs(1);

/// The fleet side of a connect: a Pen invite, the install, and this fleet's members. Injectable for tests.
#[async_trait]
pub trait FleetJoin: Send + Sync {
    /// A single-use Pen join code for a new member (never logged or returned).
    async fn invite(&self) -> Result<String, String>;
    /// Installs or upgrades GOAT on `alias` and joins it with `join_code` (None: it is already a Pen member).
    async fn prepare(&self, alias: &str, join_code: Option<String>) -> SshHostPrepareResult;
    /// This fleet's bound machines now: (Pen node id, machine).
    fn members(&self) -> Vec<(String, MachineRef)>;
}

/// Where the resolved host is, as `ssh -G` says: what a review binds.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Endpoint {
    hostname: String,
    port: u16,
    user: String,
    proxy_jump: Option<String>,
    proxy_command: Option<String>,
    host_key_alias: Option<String>,
}

impl From<&ResolvedSsh> for Endpoint {
    fn from(r: &ResolvedSsh) -> Self {
        Self {
            hostname: r.hostname.clone(),
            port: r.port,
            user: r.user.clone(),
            proxy_jump: r.proxy_jump.clone(),
            proxy_command: r.proxy_command.clone(),
            host_key_alias: r.host_key_alias.clone(),
        }
    }
}

struct Pending {
    request: (String, Option<String>, Option<u16>),
    endpoint: Endpoint,
    key: CollectedKey,
    alias: String,
    expires: Instant,
}

/// One per host: the ssh runner, the person's home, a private scratch folder and the pending reviews.
pub struct SshConnector {
    runner: Arc<dyn SshRunner>,
    home: PathBuf,
    scratch: PathBuf,
    pending: Mutex<HashMap<String, Pending>>,
}

fn result(
    target: &str,
    alias: Option<&str>,
    outcome: SshConnectOutcome,
    step: SshConnectStep,
) -> SshConnectResult {
    SshConnectResult {
        target: target.to_owned(),
        alias: alias.map(str::to_owned),
        outcome,
        step,
        host_key: None,
        trust_token: None,
        failure: None,
        message: None,
        fix: None,
        machine: None,
        prepare: None,
    }
}

fn failed(
    target: &str,
    alias: Option<&str>,
    step: SshConnectStep,
    failure: SshConnectFailure,
    message: impl Into<String>,
) -> SshConnectResult {
    SshConnectResult {
        failure: Some(failure),
        message: Some(message.into()),
        ..result(target, alias, SshConnectOutcome::Failed, step)
    }
}

fn new_token() -> String {
    use ring::rand::SecureRandom as _;
    let mut bytes = [0u8; 16];
    ring::rand::SystemRandom::new()
        .fill(&mut bytes)
        .expect("system random");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const CHANGED_FIX: &str = "Verify the new fingerprint with the host's owner. To trust a new key, forget the host in GOAT (or remove its line from known_hosts) and add it again.";

impl SshConnector {
    pub fn new(runner: Arc<dyn SshRunner>, home: PathBuf, scratch: PathBuf) -> Self {
        Self {
            runner,
            home,
            scratch,
            pending: Mutex::new(HashMap::new()),
        }
    }

    /// The hosts to pick from (`ssh_hosts_list`).
    pub fn list(&self) -> SshHostList {
        SshHostList {
            hosts: list_ssh_hosts(&self.home),
        }
    }

    /// Removes GOAT's alias and pin (`ssh_forget`).
    pub fn forget(&self, alias: &str) -> Result<SshForgetResult, String> {
        let removed = forget(&self.home, alias).map_err(|e| match e {
            PinError::Conflict(m) | PinError::Io(m) => m,
            PinError::KeyChanged => "The pinned key changed.".into(),
        })?;
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|_, p| p.alias != alias);
        Ok(SshForgetResult {
            alias: alias.to_owned(),
            removed,
        })
    }

    fn scratch_dir(&self) -> Result<tempfile_dir::Dir, String> {
        tempfile_dir::Dir::new(&self.scratch)
    }

    fn take_pending(&self, token: &str) -> Option<Pending> {
        let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, p| p.expires > now);
        map.remove(token)
    }

    fn hold_pending(&self, pending: Pending) -> String {
        let token = new_token();
        let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, p| p.expires > now);
        while map.len() >= MAX_PENDING {
            let Some(oldest) = map
                .iter()
                .min_by_key(|(_, p)| p.expires)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest);
        }
        map.insert(token.clone(), pending);
        token
    }

    /// `ssh_connect`.
    pub async fn connect(
        &self,
        join: &dyn FleetJoin,
        target: &str,
        user: Option<&str>,
        port: Option<u16>,
        trust_token: Option<&str>,
    ) -> SshConnectResult {
        let dest = match parse_ssh_destination(target, user, port) {
            Ok(d) => d,
            Err(message) => {
                return failed(
                    target,
                    None,
                    SshConnectStep::Address,
                    SshConnectFailure::InvalidTarget,
                    message,
                );
            }
        };
        let listed = list_ssh_hosts(&self.home);
        let source = dest
            .is_plain_name()
            .then(|| {
                listed
                    .iter()
                    .find(|e| e.target == dest.hostname)
                    .map(|e| e.source)
            })
            .flatten()
            .filter(|s| *s != SshHostSource::KnownHosts);
        let dest_args = destination_args(&dest);
        let resolved = match resolve(self.runner.as_ref(), dest_args.clone()).await {
            Ok(r) => r,
            Err(message) => {
                return failed(
                    target,
                    None,
                    SshConnectStep::Address,
                    SshConnectFailure::InvalidTarget,
                    message,
                );
            }
        };
        let request = (target.to_owned(), user.map(str::to_owned), port);

        let alias = if let Some(token) = trust_token {
            match self.approve(token, &request, &dest_args, &resolved).await {
                Ok(alias) => alias,
                Err(r) => return *r,
            }
        } else {
            match self
                .check_key(target, source, &dest, dest_args, &resolved, request)
                .await
            {
                Ok(alias) => alias,
                Err(r) => return *r,
            }
        };
        self.join(join, target, &alias, source == Some(SshHostSource::Pen))
            .await
    }

    /// First call: the key state decides between using the alias, using GOAT's existing pin, or asking for review.
    async fn check_key(
        &self,
        target: &str,
        source: Option<SshHostSource>,
        dest: &SshDestination,
        dest_args: Vec<String>,
        resolved: &ResolvedSsh,
        request: (String, Option<String>, Option<u16>),
    ) -> Result<String, Box<SshConnectResult>> {
        if source == Some(SshHostSource::Goat) {
            return self
                .probe_pinned(target, &dest.hostname)
                .await
                .map(|()| dest.hostname.clone());
        }
        let state = probe_host_key(self.runner.as_ref(), dest_args.clone()).await;
        match state {
            HostKeyState::Unreachable(why) => {
                return Err(Box::new(failed(
                    target,
                    None,
                    SshConnectStep::Reachability,
                    SshConnectFailure::Unreachable,
                    why,
                )));
            }
            HostKeyState::Changed => {
                let mut r = failed(
                    target,
                    None,
                    SshConnectStep::HostKey,
                    SshConnectFailure::HostKeyChanged,
                    "The SSH host key changed.",
                );
                r.fix = Some(CHANGED_FIX.into());
                return Err(Box::new(r));
            }
            HostKeyState::Trusted if source.is_some() => return Ok(dest.hostname.clone()),
            HostKeyState::Trusted | HostKeyState::Unknown => {}
        }
        // An address, or an alias whose key nobody approved: GOAT's alias for where it resolves.
        let named = SshDestination {
            user: (!resolved.user.is_empty()).then(|| resolved.user.clone()),
            hostname: resolved.hostname.clone(),
            port: Some(resolved.port),
        };
        let alias = managed_alias(&named);
        if pinned_key(&self.home, &alias).is_some() {
            return self.probe_pinned(target, &alias).await.map(|()| alias);
        }
        let scratch = self.scratch_dir().map_err(|m| {
            Box::new(failed(
                target,
                None,
                SshConnectStep::HostKey,
                SshConnectFailure::HostKeyUnverified,
                m,
            ))
        })?;
        let key = collect_host_key(
            self.runner.as_ref(),
            dest_args,
            scratch.path(),
            &resolved.known_hosts_name(),
        )
        .await
        .map_err(|m| {
            Box::new(failed(
                target,
                None,
                SshConnectStep::HostKey,
                SshConnectFailure::HostKeyUnverified,
                m,
            ))
        })?;
        let Some(fingerprint) = key.fingerprint() else {
            return Err(Box::new(failed(
                target,
                None,
                SshConnectStep::HostKey,
                SshConnectFailure::HostKeyUnverified,
                "The host showed a key GOAT cannot read.",
            )));
        };
        let algorithm = key.algorithm.clone();
        let token = self.hold_pending(Pending {
            request,
            endpoint: Endpoint::from(resolved),
            key,
            alias: alias.clone(),
            expires: Instant::now() + TRUST_TOKEN_TTL,
        });
        Err(Box::new(SshConnectResult {
            host_key: Some(SshHostKey {
                fingerprint,
                algorithm,
            }),
            trust_token: Some(token),
            message: Some(if state == HostKeyState::Trusted {
                "This address is already in known_hosts. Approve its key once so GOAT can pin it."
                    .into()
            } else {
                "Check that this is the key of the machine you meant. If your server provider shows a host key, check that it matches.".into()
            }),
            ..result(
                target,
                Some(&alias),
                SshConnectOutcome::NeedsTrust,
                SshConnectStep::HostKey,
            )
        }))
    }

    /// GOAT's own alias: ssh enforces the pin; a changed key is refused.
    async fn probe_pinned(&self, target: &str, alias: &str) -> Result<(), Box<SshConnectResult>> {
        match probe_host_key(self.runner.as_ref(), vec!["--".into(), alias.to_owned()]).await {
            HostKeyState::Trusted => Ok(()),
            HostKeyState::Unreachable(why) => Err(Box::new(failed(
                target,
                Some(alias),
                SshConnectStep::Reachability,
                SshConnectFailure::Unreachable,
                why,
            ))),
            HostKeyState::Changed | HostKeyState::Unknown => {
                let mut r = failed(
                    target,
                    Some(alias),
                    SshConnectStep::HostKey,
                    SshConnectFailure::HostKeyChanged,
                    "The SSH host key changed since you approved it.",
                );
                r.fix = Some(CHANGED_FIX.into());
                Err(Box::new(r))
            }
        }
    }

    /// Approval: the token must be live, for this request and endpoint, and the host must show the same key.
    async fn approve(
        &self,
        token: &str,
        request: &(String, Option<String>, Option<u16>),
        dest_args: &[String],
        resolved: &ResolvedSsh,
    ) -> Result<String, Box<SshConnectResult>> {
        let target = request.0.as_str();
        let unverified = |m: &str| {
            Box::new(failed(
                target,
                None,
                SshConnectStep::HostKey,
                SshConnectFailure::HostKeyUnverified,
                m,
            ))
        };
        let Some(pending) = self.take_pending(token) else {
            return Err(unverified(
                "This approval expired or was already used. Check the host again.",
            ));
        };
        if pending.request != *request || pending.endpoint != Endpoint::from(resolved) {
            return Err(unverified(
                "The host's address or ssh settings changed since you reviewed its key. Check it again.",
            ));
        }
        let scratch = self.scratch_dir().map_err(|m| unverified(&m))?;
        let key = collect_host_key(
            self.runner.as_ref(),
            dest_args.to_vec(),
            scratch.path(),
            &resolved.known_hosts_name(),
        )
        .await
        .map_err(|m| unverified(&m))?;
        if key != pending.key {
            return Err(unverified(
                "The host showed a different key than the one you approved. Check it again.",
            ));
        }
        let alias = pending.alias;
        let conflict = |e: PinError| {
            Box::new(match e {
                PinError::KeyChanged => {
                    let mut r = failed(
                        target,
                        Some(&alias),
                        SshConnectStep::HostKey,
                        SshConnectFailure::HostKeyChanged,
                        "GOAT already pinned a different key for this host.",
                    );
                    r.fix = Some(CHANGED_FIX.into());
                    r
                }
                PinError::Conflict(m) | PinError::Io(m) => failed(
                    target,
                    Some(&alias),
                    SshConnectStep::HostKey,
                    SshConnectFailure::SshConfigConflict,
                    m,
                ),
            })
        };
        write_pin(&self.home, &alias, resolved, &key).map_err(conflict)?;
        let effective = resolve(self.runner.as_ref(), vec!["--".into(), alias.clone()]).await;
        let checked = match &effective {
            Ok(eff) => check_effective(&self.home, &alias, eff).and_then(|()| {
                if same_place(eff, resolved) {
                    Ok(())
                } else {
                    Err(PinError::Conflict("~/.ssh/config changes where GOAT's alias for this host connects; GOAT removed it again.".into()))
                }
            }),
            Err(m) => Err(PinError::Conflict(m.clone())),
        };
        if let Err(e) = checked {
            let _ = forget(&self.home, &alias);
            return Err(conflict(e));
        }
        Ok(alias)
    }

    /// Sign-in, install and join.
    async fn join(
        &self,
        join: &dyn FleetJoin,
        target: &str,
        alias: &str,
        pen_alias: bool,
    ) -> SshConnectResult {
        match check_sign_in(self.runner.as_ref(), alias).await {
            SignIn::Ok => {}
            SignIn::Refused => {
                let mut r = failed(
                    target,
                    Some(alias),
                    SshConnectStep::SignIn,
                    SshConnectFailure::AuthFailed,
                    format!(
                        "{target} refused this computer's SSH key. Add your public key to the server, then try again. GOAT signs in with SSH keys or ssh-agent only."
                    ),
                );
                r.fix = Some(format!("ssh-copy-id {alias}"));
                return r;
            }
            SignIn::HostKey(_) => {
                let mut r = failed(
                    target,
                    Some(alias),
                    SshConnectStep::HostKey,
                    SshConnectFailure::HostKeyChanged,
                    "The SSH host key changed.",
                );
                r.fix = Some(CHANGED_FIX.into());
                return r;
            }
            SignIn::Unreachable(why) => {
                return failed(
                    target,
                    Some(alias),
                    SshConnectStep::Reachability,
                    SshConnectFailure::Unreachable,
                    why,
                );
            }
        }
        let before: HashSet<String> = join.members().into_iter().map(|(pen, _)| pen).collect();
        let join_code = if pen_alias {
            None
        } else {
            match join.invite().await {
                Ok(code) => Some(code),
                Err(why) => {
                    return failed(
                        target,
                        Some(alias),
                        SshConnectStep::Join,
                        SshConnectFailure::PenUnavailable,
                        format!("GOAT could not invite the host into this fleet: {why}"),
                    );
                }
            }
        };
        let prepared = join.prepare(alias, join_code).await;
        if prepared.status != SshHostPrepareStatus::Ready {
            let message = prepared
                .error
                .clone()
                .unwrap_or_else(|| "Installing GOAT on the host failed.".into());
            let mut r = failed(
                target,
                Some(alias),
                SshConnectStep::Install,
                SshConnectFailure::InstallFailed,
                message,
            );
            r.prepare = Some(prepared);
            return r;
        }
        // The host's own Pen node id names the machine, also when it was in this fleet before.
        let remote_node = remote_pen_node(self.runner.as_ref(), alias).await;
        let deadline = Instant::now() + JOIN_WAIT;
        loop {
            let members = join.members();
            let found = match &remote_node {
                Some(node) => members.into_iter().find(|(pen, _)| pen == node),
                None => members.into_iter().find(|(pen, _)| !before.contains(pen)),
            }
            .map(|(_, machine)| machine);
            if let Some(machine) = found {
                return SshConnectResult {
                    machine: Some(machine),
                    prepare: Some(prepared),
                    ..result(
                        target,
                        Some(alias),
                        SshConnectOutcome::Connected,
                        SshConnectStep::Done,
                    )
                };
            }
            if Instant::now() >= deadline {
                let mut r = failed(
                    target,
                    Some(alias),
                    SshConnectStep::Join,
                    SshConnectFailure::JoinTimedOut,
                    "GOAT runs on the host, but it did not join this fleet within 90 seconds. Check Pen on that machine, then try again.",
                );
                r.prepare = Some(prepared);
                return r;
            }
            tokio::time::sleep(JOIN_POLL).await;
        }
    }
}

/// Both resolve to the same host, port, user and route (GOAT's alias only adds the key pin).
fn same_place(a: &ResolvedSsh, b: &ResolvedSsh) -> bool {
    let strip = |r: &ResolvedSsh| Endpoint {
        host_key_alias: None,
        ..Endpoint::from(r)
    };
    strip(a) == strip(b)
}

/// The host's Pen node id (`goat2-pen identity --json`), or None when it cannot be read.
async fn remote_pen_node(runner: &dyn SshRunner, alias: &str) -> Option<String> {
    let mut args: Vec<String> = super::host_key::PROBE_FLOOR
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    args.extend([
        "-o".into(),
        "StrictHostKeyChecking=yes".into(),
        "--".into(),
        alias.to_owned(),
    ]);
    args.push(r#"PATH="$HOME/.local/bin:$PATH" goat2-pen identity --json"#.into());
    let out = runner
        .ssh(args, super::host_key::PROBE_TIMEOUT)
        .await
        .ok()?;
    if out.exit_code != 0 {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(out.stdout.lines().next()?.trim()).ok()?;
    let node = value.get("nodeId")?.as_str()?;
    (!node.is_empty()
        && node.len() <= 128
        && node
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
    .then(|| node.to_owned())
}

/// A private scratch folder removed when dropped.
mod tempfile_dir {
    use std::path::{Path, PathBuf};

    pub struct Dir(PathBuf);

    impl Dir {
        pub fn new(root: &Path) -> Result<Self, String> {
            std::fs::create_dir_all(root)
                .map_err(|e| format!("could not create GOAT's ssh scratch folder: {e}"))?;
            let path = root.join(format!("collect-{}", super::new_token()));
            std::fs::create_dir(&path)
                .map_err(|e| format!("could not create GOAT's ssh scratch folder: {e}"))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                    .map_err(|e| format!("could not protect GOAT's ssh scratch folder: {e}"))?;
            }
            Ok(Self(path))
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
#[path = "connect_tests.rs"]
mod tests;
