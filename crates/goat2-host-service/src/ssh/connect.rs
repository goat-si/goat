//! Add a machine over SSH: check the host, review and pin its key, check key sign-in, install GOAT there and join it
//! to this fleet (`ssh_connect`), list the hosts to pick from (`ssh_hosts_list`) and forget GOAT's alias
//! (`ssh_forget`).
//!
//! Adapted from GOAT 1 `apps/server/src/sshRemote/SshDeviceAdd.ts:131-447`, `SshHostSetup.ts:311-836` and
//! `packages/ssh/src/managedTrust.ts` @ 916b5ccc1b2: a configured alias whose key the person's known_hosts already
//! trusts is used as is; an address, or an alias whose key nobody approved, gets a GOAT alias pinned to the key the
//! person approved. Approval is a single-use review token bound to the request, the resolved endpoint and the key
//! (v1's probe id, sshHost.ts:283-286); on approval GOAT resolves and collects again and pins only when all three
//! still match. Every later use of a GOAT alias re-checks its files and endpoint and passes the pin on the command
//! line. Jump routes are flattened so every hop checks its key strictly. A changed key is refused, never re-pinned.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    MachineRef, SshConnectFailure, SshConnectOutcome, SshConnectResult, SshConnectStep,
    SshForgetResult, SshHostKey, SshHostList, SshHostPrepareResult, SshHostPrepareStage,
    SshHostPrepareStatus, SshHostSource,
};
use tokio::time::Instant;

use super::config_hosts::{ResolvedSsh, list_ssh_hosts};
use super::destination::{SshDestination, parse_ssh_destination};
use super::host_key::{
    CollectedKey, HostKeyState, SignIn, SshRunner, check_sign_in, collect_host_key,
    destination_args, jump_options, pin_options, probe_host_key, resolve,
};
use super::pin::{
    PinError, PinLock, check_effective, forget, has_managed_files, managed_alias, pin_path,
    pinned_key, publish_pin, rollback, secure_all, secure_managed, verify_managed,
};

/// How long a review token stays usable (the person reads a fingerprint and decides).
pub const TRUST_TOKEN_TTL: Duration = Duration::from_secs(10 * 60);
/// Pending reviews held at most (oldest dropped first).
const MAX_PENDING: usize = 64;
/// How long GOAT waits for the host to show up in this fleet after its install.
pub const JOIN_WAIT: Duration = Duration::from_secs(90);
const JOIN_POLL: Duration = Duration::from_secs(1);

/// One writer of `~/.ssh/goat2-hosts` and `~/.ssh/config` at a time in this process (approve, check, rollback).
static PIN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The fleet side of a connect: a Pen invite, the install, and this fleet's members. Injectable for tests.
#[async_trait]
pub trait FleetJoin: Send + Sync {
    /// A single-use Pen join code for a new member (never logged or returned).
    async fn invite(&self) -> Result<String, String>;
    /// Installs or upgrades GOAT on `alias` (with `options` on every ssh and scp: the pin and the jump route) and
    /// joins it with `join_code` (None: it is already a Pen member).
    async fn prepare(
        &self,
        alias: &str,
        options: Vec<String>,
        join_code: Option<String>,
    ) -> SshHostPrepareResult;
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

/// The alias GOAT uses for a host and the options every ssh to it takes.
struct Route {
    alias: String,
    options: Vec<String>,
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

fn new_token() -> Result<String, String> {
    use ring::rand::SecureRandom as _;
    token_with(|bytes| {
        ring::rand::SystemRandom::new()
            .fill(bytes)
            .map_err(|_| "system random")
    })
}

fn token_with(fill: impl FnOnce(&mut [u8]) -> Result<(), &'static str>) -> Result<String, String> {
    let mut bytes = [0u8; 16];
    fill(&mut bytes).map_err(str::to_owned)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

const CHANGED_FIX: &str = "Verify the new fingerprint with the host's owner. To trust a new key, forget the host in GOAT (or remove its line from known_hosts) and add it again.";

fn changed(target: &str, alias: Option<&str>, message: &str) -> Box<SshConnectResult> {
    let mut r = failed(
        target,
        alias,
        SshConnectStep::HostKey,
        SshConnectFailure::HostKeyChanged,
        message,
    );
    r.fix = Some(CHANGED_FIX.into());
    Box::new(r)
}

fn pin_failure(target: &str, alias: &str, e: PinError) -> Box<SshConnectResult> {
    match e {
        PinError::KeyChanged => changed(
            target,
            Some(alias),
            "GOAT already saved a different key for this host.",
        ),
        PinError::Conflict(m) | PinError::Io(m) => Box::new(failed(
            target,
            Some(alias),
            SshConnectStep::HostKey,
            SshConnectFailure::SshConfigConflict,
            m,
        )),
    }
}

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
        // Blocking (callers use a blocking thread): waits for any other GOAT process publishing a pin.
        let _lock = PinLock::acquire(&self.home).map_err(|e| match e {
            PinError::Conflict(m) | PinError::Io(m) => m,
            PinError::KeyChanged => "The pinned key changed.".into(),
        })?;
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

    /// Drops a pending review (a caller that cannot show it to a person, such as an agent).
    pub fn withdraw_review(&self, token: &str) {
        self.pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(token);
    }

    fn take_pending(&self, token: &str) -> Option<Pending> {
        let mut map = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, p| p.expires > now);
        map.remove(token)
    }

    fn hold_pending(&self, pending: Pending) -> Result<String, String> {
        let token = new_token()?;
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
        Ok(token)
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
        // Before the first ssh: ~/.ssh/config's Include makes every ssh read all of GOAT's confs, so they are made
        // owner-only (or refused with GOAT's reason) first, never left for OpenSSH to refuse or read (R2 P1-a).
        if let Err(PinError::Conflict(m) | PinError::Io(m)) = secure_all(&self.home) {
            return failed(
                target,
                None,
                SshConnectStep::HostKey,
                SshConnectFailure::SshConfigConflict,
                m,
            );
        }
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
        // A GOAT alias with GOAT's files is GOAT's even when an earlier Host stanza shadows it (review R2 P1).
        let source = if dest.is_plain_name() && has_managed_files(&self.home, &dest.hostname) {
            Some(SshHostSource::Goat)
        } else {
            source
        };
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
        let route = if let Some(token) = trust_token {
            self.approve(token, &request, &dest_args, &resolved).await
        } else {
            self.check_key(target, source, &dest, dest_args, &resolved, request)
                .await
        };
        match route {
            Ok(route) => {
                self.join(join, target, &route, source == Some(SshHostSource::Pen))
                    .await
            }
            Err(r) => *r,
        }
    }

    /// The route to a GOAT alias, after checking its files, its endpoint and the host's key against the pin.
    async fn use_pinned(&self, target: &str, alias: &str) -> Result<Route, Box<SshConnectResult>> {
        // The files are made trustworthy (or refused) before the pin is read (Windows: see pin::secure_managed).
        secure_managed(&self.home, alias).map_err(|e| pin_failure(target, alias, e))?;
        let Some(key) = pinned_key(&self.home, alias) else {
            return Err(pin_failure(
                target,
                alias,
                PinError::Conflict(format!(
                    "The saved key for {alias} is missing or unreadable; add the host again."
                )),
            ));
        };
        let pin = pin_options(alias, &pin_path(&self.home, alias), &key.algorithm);
        let mut args = pin.clone();
        args.extend(["--".to_owned(), alias.to_owned()]);
        let effective = resolve(self.runner.as_ref(), args).await.map_err(|m| {
            Box::new(failed(
                target,
                Some(alias),
                SshConnectStep::Address,
                SshConnectFailure::InvalidTarget,
                m,
            ))
        })?;
        verify_managed(&self.home, alias, &effective).map_err(|e| pin_failure(target, alias, e))?;
        let jump = jump_options(self.runner.as_ref(), effective.proxy_jump.as_deref())
            .await
            .map_err(|m| {
                Box::new(failed(
                    target,
                    Some(alias),
                    SshConnectStep::Reachability,
                    SshConnectFailure::Unreachable,
                    m,
                ))
            })?;
        let mut options = pin;
        options.extend(jump);
        match probe_host_key(
            self.runner.as_ref(),
            &options,
            vec!["--".into(), alias.to_owned()],
        )
        .await
        {
            HostKeyState::Trusted => Ok(Route {
                alias: alias.to_owned(),
                options,
            }),
            HostKeyState::Unreachable(why) => Err(Box::new(failed(
                target,
                Some(alias),
                SshConnectStep::Reachability,
                SshConnectFailure::Unreachable,
                why,
            ))),
            HostKeyState::Changed | HostKeyState::Unknown => Err(changed(
                target,
                Some(alias),
                "The SSH host key changed since you approved it.",
            )),
        }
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
    ) -> Result<Route, Box<SshConnectResult>> {
        if source == Some(SshHostSource::Goat) {
            return self.use_pinned(target, &dest.hostname).await;
        }
        let jump = jump_options(self.runner.as_ref(), resolved.proxy_jump.as_deref())
            .await
            .map_err(|m| {
                Box::new(failed(
                    target,
                    None,
                    SshConnectStep::Reachability,
                    SshConnectFailure::Unreachable,
                    m,
                ))
            })?;
        let state = probe_host_key(self.runner.as_ref(), &jump, dest_args.clone()).await;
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
                return Err(changed(target, None, "The SSH host key changed."));
            }
            HostKeyState::Trusted if source.is_some() => {
                return Ok(Route {
                    alias: dest.hostname.clone(),
                    options: jump,
                });
            }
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
            return self.use_pinned(target, &alias).await;
        }
        let unverified = |m: String| {
            Box::new(failed(
                target,
                None,
                SshConnectStep::HostKey,
                SshConnectFailure::HostKeyUnverified,
                m,
            ))
        };
        let scratch = self.scratch_dir().map_err(unverified)?;
        let key = collect_host_key(
            self.runner.as_ref(),
            &jump,
            dest_args,
            scratch.path(),
            &resolved.known_hosts_name(),
        )
        .await
        .map_err(unverified)?;
        let Some(fingerprint) = key.fingerprint() else {
            return Err(unverified("The host showed a key GOAT cannot read.".into()));
        };
        let algorithm = key.algorithm.clone();
        let token = self
            .hold_pending(Pending {
                request,
                endpoint: Endpoint::from(resolved),
                key,
                alias: alias.clone(),
                expires: Instant::now() + TRUST_TOKEN_TTL,
            })
            .map_err(unverified)?;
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

    /// Approval: the token must be live, for this request and endpoint, and the host must show the same key.
    async fn approve(
        &self,
        token: &str,
        request: &(String, Option<String>, Option<u16>),
        dest_args: &[String],
        resolved: &ResolvedSsh,
    ) -> Result<Route, Box<SshConnectResult>> {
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
        let jump = jump_options(self.runner.as_ref(), resolved.proxy_jump.as_deref())
            .await
            .map_err(|m| unverified(&m))?;
        let scratch = self.scratch_dir().map_err(|m| unverified(&m))?;
        let key = collect_host_key(
            self.runner.as_ref(),
            &jump,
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
        {
            // This process's writers queue here; publish_pin's file lock then shuts out other GOAT processes.
            let _local = PIN_LOCK.lock().await;
            let (home, pin_alias, pin_resolved, pin_key) = (
                self.home.clone(),
                alias.clone(),
                resolved.clone(),
                key.clone(),
            );
            let (_file_lock, txn) = tokio::task::spawn_blocking(move || {
                publish_pin(&home, &pin_alias, &pin_resolved, &pin_key)
            })
            .await
            .map_err(|e| PinError::Io(format!("could not write the pin: {e}")))
            .and_then(|r| r)
            .map_err(|e| pin_failure(target, &alias, e))?;
            let effective = resolve(self.runner.as_ref(), vec!["--".into(), alias.clone()]).await;
            let checked = match &effective {
                Ok(eff) => check_effective(&self.home, &alias, eff).and_then(|()| {
                    if same_place(eff, resolved) {
                        Ok(())
                    } else {
                        Err(PinError::Conflict(
                            "~/.ssh/config changes where GOAT's alias for this host connects."
                                .into(),
                        ))
                    }
                }),
                Err(m) => Err(PinError::Conflict(m.clone())),
            };
            if let Err(e) = checked {
                rollback(&txn);
                return Err(pin_failure(target, &alias, e));
            }
        }
        self.use_pinned(target, &alias).await
    }

    /// Sign-in, install and join.
    async fn join(
        &self,
        join: &dyn FleetJoin,
        target: &str,
        route: &Route,
        pen_alias: bool,
    ) -> SshConnectResult {
        let alias = route.alias.as_str();
        match check_sign_in(self.runner.as_ref(), &route.options, alias).await {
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
                return *changed(target, Some(alias), "The SSH host key changed.");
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
        let existing_member = if pen_alias {
            None
        } else {
            self.existing_fleet_member(join, &route.options, alias)
                .await
        };
        let join_code = if pen_alias || existing_member.is_some() {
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
        let mut prepared = join.prepare(alias, route.options.clone(), join_code).await;
        // GOAT stopped waiting for a command although the host is up: whether it also joined is asked below, before the
        // timeout is reported (goat2-releases#3).
        let unconfirmed =
            prepared.server_healthy && super::host_prepare::ended_in_timeout(&prepared);
        if prepared.status != SshHostPrepareStatus::Ready && !unconfirmed {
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
        // Only the host's own Pen node id names the machine: never guess from who joined meanwhile.
        // A native Windows host (cmd.exe or PowerShell as its OpenSSH shell) is asked through PowerShell.
        let windows = prepared.os.as_deref() == Some("windows");
        let deadline = Instant::now() + JOIN_WAIT;
        let mut remote_node = None;
        loop {
            // The last look starts after the wait and reads the identity again: the one read first may be from before
            // the join finished.
            let last_look = Instant::now() >= deadline;
            if (remote_node.is_none() || last_look)
                && let Some(node) =
                    remote_pen_node(self.runner.as_ref(), &route.options, alias, windows).await
            {
                remote_node = Some(node);
            }
            if let Some(node) = &remote_node
                && existing_member
                    .as_deref()
                    .is_none_or(|expected| expected == node)
                && let Some((_, machine)) = join.members().into_iter().find(|(pen, _)| pen == node)
            {
                if unconfirmed {
                    tracing::info!(
                        stage = ?prepared.stage,
                        "the host is healthy and joined although an ssh command of its setup timed out"
                    );
                    // Health and the join prove an install or a join that timed out. They say nothing about the
                    // provider CLIs, so a diagnosis that timed out stays in the result as it ended.
                    if prepared.stage == SshHostPrepareStage::Install {
                        prepared.status = SshHostPrepareStatus::Ready;
                        prepared.stage = SshHostPrepareStage::Complete;
                        prepared.error = None;
                    }
                }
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
            if last_look {
                if let Some(timeout) = prepared.error.clone().filter(|_| unconfirmed) {
                    let mut r = failed(
                        target,
                        Some(alias),
                        SshConnectStep::Install,
                        SshConnectFailure::InstallFailed,
                        format!(
                            "{timeout}. GOAT runs on the host, but it did not join this fleet within {} more seconds. Try again.",
                            JOIN_WAIT.as_secs()
                        ),
                    );
                    r.prepare = Some(prepared);
                    return r;
                }
                let message = if remote_node.is_none() {
                    "GOAT runs on the host, but GOAT could not read the host's Pen identity to find it in this fleet. Check Pen on that machine, then try again."
                } else {
                    "GOAT runs on the host, but it did not join this fleet within 90 seconds. Check Pen on that machine, then try again."
                };
                let mut r = failed(
                    target,
                    Some(alias),
                    SshConnectStep::Join,
                    SshConnectFailure::JoinTimedOut,
                    message,
                );
                r.prepare = Some(prepared);
                return r;
            }
            tokio::time::sleep(JOIN_POLL).await;
        }
    }

    /// Reads the remote host's supervised Pen node id on the verified/pinned route and returns it
    /// only when it matches an authenticated member of this fleet. Checks POSIX first and still
    /// tries the Windows PowerShell read whenever POSIX does not match a local member (e.g. a
    /// Windows host whose DefaultShell is cmd.exe, PowerShell or Git Bash).
    async fn existing_fleet_member(
        &self,
        join: &dyn FleetJoin,
        options: &[String],
        alias: &str,
    ) -> Option<String> {
        let members = join.members();
        if members.is_empty() {
            return None;
        }
        for windows in [false, true] {
            if let Some(node) = remote_pen_node(self.runner.as_ref(), options, alias, windows).await
                && members.iter().any(|(pen, _)| pen == &node)
            {
                return Some(node);
            }
        }
        None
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

/// The host's Pen node id (`goat2-pen identity --json`, through PowerShell on a native Windows host), or None when
/// it cannot be read.
async fn remote_pen_node(
    runner: &dyn SshRunner,
    options: &[String],
    alias: &str,
    windows: bool,
) -> Option<String> {
    let mut args = super::host_key::probe_floor_args(&runner.auth_mode());
    args.extend(["-o".into(), "StrictHostKeyChecking=yes".into()]);
    args.extend(options.iter().cloned());
    args.extend(["--".into(), alias.to_owned()]);
    args.push(if windows {
        super::host_prepare::windows_pen_identity_command(super::host_prepare::DEFAULT_DATA_DIR).ok()?
    } else {
        // The node goat2-host supervises (<data dir>/pen, default data dir), never an inherited GOAT2_PEN_HOME.
        // Guard on identity.json so reading an unjoined host never mints a stray identity file.
        r#"[ -f "$HOME/.goat2/pen/identity.json" ] && PATH="$HOME/.local/bin:$PATH" GOAT2_PEN_HOME="$HOME/.goat2/pen" goat2-pen identity --json"#.into()
    });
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
            let path = root.join(format!("collect-{}", super::new_token()?));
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
