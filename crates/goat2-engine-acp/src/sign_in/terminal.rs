//! Interactive PTY/ConPTY terminal sign-in runner, typed-input masking wrapper, and transcript
//! bounds.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_engine_api::ProviderTarget;
use tokio::sync::oneshot;

use crate::engine::AcpEngineFactory;
use crate::probe::registry::ProbeAuthMethod;
use crate::process::Launch;

use super::flow::FlowHandle;
use super::operations::{discover_program, run_on_agent};
use super::redaction::{Secrets, inherited_secrets, stderr_sign_in_url};
use super::run::{SignInAction, SignInRun};
use super::{NOT_ACTIVE, START_FAILED};

pub(super) const TERMINAL_INTERACTION_ID: &str = "terminal";
const TRANSCRIPT_CHARS: usize = 16_384;

/// What the person typed into a sign-in terminal, masked wherever it shows up in the terminal's
/// output ([goat2_engine_api::terminal_text::TypedInput]): the Windows console echoes a line a
/// command reads in cooked mode, and a command may print a pasted value itself.
#[derive(Default)]
struct Typed(Mutex<goat2_engine_api::terminal_text::TypedInput>);

impl Typed {
    fn remember(&self, data: &str, at: u64) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(data, at);
    }

    fn mask(&self, transcript: &str, end: u64) -> String {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mask(transcript, end)
    }

    fn is_empty(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }
}

/// Platform sign-in terminal paired with its typed-input masking state (shared by Unix PTY and
/// Windows ConPTY so neither duplicates masking boilerplate).
pub(super) struct LoginTerminal {
    inner: super::pty::Terminal,
    typed: Typed,
}

impl LoginTerminal {
    pub(super) fn spawn(launch: &Launch) -> std::io::Result<Self> {
        Ok(Self {
            inner: super::pty::Terminal::spawn(launch)?,
            typed: Typed::default(),
        })
    }

    pub(super) fn remember_typed(&self, data: &str, at: u64) {
        self.typed.remember(data, at);
    }

    pub(super) fn masked(&self, transcript: &str, end: u64) -> String {
        self.typed.mask(transcript, end)
    }

    /// Nothing typed yet (output is scanned for a sign-in link only until then).
    pub(super) fn nothing_typed(&self) -> bool {
        self.typed.is_empty()
    }

    pub(super) fn reader(&self) -> super::pty::Reader {
        self.inner.reader()
    }

    pub(super) fn pid(&self) -> u32 {
        self.inner.pid()
    }

    pub(super) fn write(&self, data: &[u8]) -> std::io::Result<()> {
        self.inner.write(data)
    }

    pub(super) fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        self.inner.resize(cols, rows)
    }

    pub(super) fn try_wait(&self) -> Option<Option<i32>> {
        self.inner.try_wait()
    }

    pub(super) fn kill(&self) {
        self.inner.kill();
    }
}

/// v1 `runTerminal` + post-login verification (`auth.ts:204-232, 287-304`,
/// `providerLoginTerminal.ts:8-95`): confirm the method on a fresh `initialize` (then close that
/// ACP process), run the agent's command + `method.args` + `method.env` inside a PTY/ConPTY,
/// stream output and surface any login URL, retain terminal output if the login command exits
/// non-zero, and reconnect on exit 0 to verify a session opens with the persisted credentials.
pub(super) async fn run_terminal_sign_in(
    factory: &AcpEngineFactory,
    target: &ProviderTarget,
    cwd: &Path,
    method: &ProbeAuthMethod,
    flow: &FlowHandle,
) -> Result<(), String> {
    // Re-check advertised methods on a fresh initialize and close that ACP process before running
    // the terminal login command so it holds no locks (v1 auth.ts:277-289).
    let (fresh_methods, program) = discover_program(factory, target, cwd).await?;
    let mut pinned = target.clone();
    pinned.launch.get_or_insert_with(Default::default).binary = Some(program.clone());
    let target = &pinned;
    let fresh = fresh_methods
        .into_iter()
        .find(|m| m.id == method.id && m.kind == "terminal")
        .ok_or_else(|| "The agent no longer advertises this sign-in method.".to_owned())?;
    let inst_factory =
        crate::probe::instance_factory(factory, target).map_err(|_| START_FAILED.to_owned())?;
    let command = crate::probe::effective_command(&inst_factory, inst_factory.probe_config(), cwd)
        .map_err(|_| START_FAILED.to_owned())?;
    let mut launch = Launch::new(program).without_host_identity();
    launch.args = command
        .args
        .iter()
        .chain(fresh.terminal_args.iter())
        .map(Into::into)
        .collect();
    launch.cwd = Some(cwd.to_path_buf());
    launch.remove_env(command.env_remove.iter().cloned());
    launch.env_set = command
        .env
        .iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    for (k, v) in &fresh.terminal_env {
        launch.env_set.retain(|(name, _)| name != k.as_str());
        launch.env_set.push((k.into(), v.into()));
    }
    let child_env = launch.child_environment();
    let mut secrets = Secrets::default();
    secrets.add_plausible(
        target
            .launch
            .iter()
            .flat_map(|l| l.env.values().cloned())
            .chain(inherited_secrets(child_env.clone())),
    );
    let secrets = Arc::new(secrets);

    struct KillTerminalOnDrop(Option<Arc<LoginTerminal>>);
    impl Drop for KillTerminalOnDrop {
        fn drop(&mut self) {
            if let Some(terminal) = self.0.take() {
                terminal.kill();
            }
        }
    }
    let terminal = Arc::new(
        LoginTerminal::spawn(&launch)
            .map_err(|_| "Could not open the provider sign-in terminal.".to_owned())?,
    );
    let mut terminal_guard = KillTerminalOnDrop(Some(Arc::clone(&terminal)));
    if !flow.set_terminal_waiting(Arc::clone(&terminal)) {
        return Err(NOT_ACTIVE.to_owned());
    }

    let reader = terminal.reader();
    let output_flow = flow.clone();
    let output_terminal = Arc::clone(&terminal);
    let url_secrets = Arc::clone(&secrets);
    let (output_done, output_closed) = oneshot::channel::<(String, u64)>();
    std::thread::spawn(move || {
        let mut transcript = String::new();
        let mut offset: u64 = 0;
        let mut pending: Vec<u8> = Vec::new();
        let mut line_buf = String::new();
        let mut seen_url: Option<String> = None;
        let mut buffer = [0u8; 4096];
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            pending.extend_from_slice(&buffer[..read]);
            let valid = match std::str::from_utf8(&pending) {
                Ok(_) => pending.len(),
                Err(error) if error.error_len().is_none() => error.valid_up_to(),
                Err(_) => pending.len(),
            };
            let chunk = String::from_utf8_lossy(&pending[..valid]).into_owned();
            pending.drain(..valid);
            if chunk.is_empty() {
                continue;
            }
            offset += append_terminal_output(&mut transcript, &chunk);
            // Once the person typed, an echoed paste (a callback URL with its code) is never taken
            // for the sign-in link.
            if seen_url.is_none() && output_terminal.nothing_typed() {
                line_buf.push_str(&chunk);
                while let Some(pos) = line_buf.find(['\n', '\r']) {
                    let line = line_buf[..pos].to_owned();
                    line_buf.drain(..=pos);
                    if let Some(url) = pty_sign_in_url(&line, &url_secrets) {
                        seen_url = Some(url);
                        break;
                    }
                }
                if seen_url.is_none() && line_buf.len() > 4096 {
                    let keep = line_buf.len() - 2048;
                    let cut = line_buf.ceil_char_boundary(keep);
                    line_buf.drain(..cut);
                }
            }
            output_flow.update_terminal_output(
                output_terminal.masked(&transcript, offset),
                offset,
                seen_url.clone(),
            );
        }
        if seen_url.is_none()
            && output_terminal.nothing_typed()
            && !line_buf.is_empty()
            && let Some(url) = pty_sign_in_url(&line_buf, &url_secrets)
        {
            seen_url = Some(url);
            output_flow.update_terminal_output(
                output_terminal.masked(&transcript, offset),
                offset,
                seen_url,
            );
        }
        let _ = output_done.send((output_terminal.masked(&transcript, offset), offset));
    });

    let code = loop {
        if let Some(code) = terminal.try_wait() {
            break code;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    terminal_guard.0 = None;
    let final_output = tokio::time::timeout(Duration::from_secs(5), output_closed)
        .await
        .ok()
        .and_then(Result::ok);
    flow.clear_terminal_waiting();

    if code != Some(0) {
        if let Some((output, offset)) = final_output {
            flow.retain_terminal_output(output, offset);
        } else {
            flow.retain_current_terminal_output();
        }
        return Err("The provider login command did not finish successfully.".to_owned());
    }

    flow.verifying();
    let verifying = flow.clone();
    let run = Arc::new(
        SignInRun::new(SignInAction::VerifySession).on_verifying(move || verifying.verifying()),
    );
    run_on_agent(factory, target, cwd, &BTreeMap::new(), run, None).await?;
    Ok(())
}

/// Extract a usable https login URL from one terminal output line, never leaking secrets.
fn pty_sign_in_url(raw_line: &str, secrets: &Secrets) -> Option<String> {
    let line = goat2_engine_api::terminal_text::strip_ansi(raw_line);
    let url = stderr_sign_in_url(&line)?;
    (!secrets.found_in(&url)).then_some(url)
}

/// Append terminal output and keep the last [TRANSCRIPT_CHARS] UTF-16 code units (matching v1
/// `providerLoginTerminal.ts` and `goat2-engine-claude/src/auth.rs`).
fn append_terminal_output(transcript: &mut String, chunk: &str) -> u64 {
    transcript.push_str(chunk);
    let excess = transcript
        .encode_utf16()
        .count()
        .saturating_sub(TRANSCRIPT_CHARS);
    if excess > 0 {
        let mut dropped = 0;
        let cut = transcript
            .char_indices()
            .find(|(_, c)| {
                let enough = dropped >= excess;
                dropped += c.len_utf16();
                enough
            })
            .map_or(transcript.len(), |(i, _)| i);
        transcript.drain(..cut);
    }
    chunk.encode_utf16().count() as u64
}
