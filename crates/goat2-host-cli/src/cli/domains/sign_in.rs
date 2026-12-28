//! One provider sign-in, followed until the host says how it ended.
//!
//! The host answers verifying as soon as the provider accepted a sign-in, and checks in the background which account it
//! is. The end, also a refusal as a second entry of one account, comes on the providers feed of the machine that runs
//! the sign-in, where this flow is found by its flowId.

use std::collections::BTreeMap;

use futures_util::FutureExt as _;
use goat2_contracts::{
    ClientFrame, HostFrame, MachineRef, ProviderAuthBrowserAction, ProviderAuthFailureReason,
    ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState,
    ProviderCredentialField, ServerProviderEntry, SignInCallbackUrl,
};
use goat2_engine_api::terminal_text::strip_ansi;

use super::console::Console;
use super::sign_in_page;
use crate::cli::CliOutcome;
use crate::cli::args::SignInHandoff;
use crate::cli::client::{HostClient, describe_account, map_command_error, scrub_text};

const CANCEL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// A sign-in flow paused for a human outside an agent thread shell, left active on the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NeedsPersonHandoff {
    pub(super) flow_id: Option<String>,
    pub(super) origin: Option<String>,
    pub(super) reason: String,
}

/// Outcome of following a sign-in flow until it succeeds or hands off to a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SignInResult {
    SignedIn,
    NeedsPerson(NeedsPersonHandoff),
}

/// What a typed line answers.
#[derive(Clone)]
enum Asked {
    Field {
        step: String,
        fields: Vec<ProviderCredentialField>,
        typed: BTreeMap<String, String>,
    },
    TerminalLine {
        step: String,
    },
    Callback,
    Consent {
        step: String,
    },
}

struct SignIn<'a> {
    machine: Option<&'a MachineRef>,
    account: &'a ServerProviderEntry,
    handoff: Option<SignInHandoff>,
    console: Console,
    asked: Option<Asked>,
    /// The step last asked about, so one shown again on the feed is not asked again.
    asked_step: Option<String>,
    page_shown: Option<String>,
    printed: usize,
    /// This command began the sign-in. One begun in the app is only followed: it is not this command's to cancel.
    begun_here: bool,
}

/// Text of a provider for the terminal: one that could move the cursor or change its colors is taken out.
fn plain(text: &str) -> String {
    strip_ansi(text)
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

fn step_of(state: &ProviderAuthState) -> Option<&ProviderAuthInteraction> {
    state.interaction.as_ref().and_then(Option::as_ref)
}

fn step_id(step: &ProviderAuthInteraction) -> &str {
    match step {
        ProviderAuthInteraction::Browser { id, .. }
        | ProviderAuthInteraction::DeviceCode { id, .. }
        | ProviderAuthInteraction::Terminal { id, .. }
        | ProviderAuthInteraction::Credentials { id, .. } => id,
    }
}

fn page_of(state: &ProviderAuthState) -> Option<&str> {
    match step_of(state) {
        Some(
            ProviderAuthInteraction::Browser { url, .. }
            | ProviderAuthInteraction::DeviceCode { url, .. },
        ) => Some(url),
        _ => state.authorization_url.as_deref(),
    }
}

/// How the flow ended, None while it goes on.
fn end_of(
    state: &ProviderAuthState,
    providers: &[ServerProviderEntry],
) -> Option<Result<(), CliOutcome>> {
    let said = |fallback: &str| {
        let message = state.message.as_deref().map(str::trim);
        plain(message.filter(|m| !m.is_empty()).unwrap_or(fallback))
    };
    match state.phase {
        ProviderAuthPhase::Starting | ProviderAuthPhase::Waiting | ProviderAuthPhase::Verifying => {
            None
        }
        ProviderAuthPhase::Succeeded => Some(Ok(())),
        ProviderAuthPhase::Cancelled | ProviderAuthPhase::Idle => Some(Err(CliOutcome::error(
            "sign_in_cancelled",
            said("The sign-in was cancelled."),
        ))),
        ProviderAuthPhase::Failed => Some(Err(match &state.failure {
            Some(why) if why.reason == ProviderAuthFailureReason::DuplicateAccount => {
                let id = why.instance_id.as_str();
                let other = providers.iter().find(|p| p.instance_id.as_str() == id);
                let other = other.map(describe_account).unwrap_or_else(|| {
                    let alias = why.alias.as_deref().map(|alias| format!("{alias} ({id})"));
                    alias.unwrap_or_else(|| id.to_owned())
                });
                CliOutcome::error(
                    why.reason.as_str(),
                    // The host's words say whether this entry was signed out again.
                    format!(
                        "{} The entry that uses it is {}.",
                        said("This account is already signed in."),
                        plain(&other)
                    ),
                )
            }
            _ => CliOutcome::error("sign_in_failed", said("The sign-in failed.")),
        })),
    }
}

/// Signs account in on machine (or resumes `resume_flow`) and returns when the host has checked
/// the sign-in, when an agent thread shell must hand off non-destructively to a person, or with
/// the reason it failed.
pub(super) async fn run(
    client: &mut HostClient,
    machine: Option<&MachineRef>,
    account: &ServerProviderEntry,
    handoff: Option<SignInHandoff>,
    resume_flow: Option<ProviderAuthState>,
    console: Console,
) -> Result<SignInResult, CliOutcome> {
    let sub_id = client.next_id("sign-in");
    // Before the start, so no state of the flow is missed.
    let subscribe = ClientFrame::SubscribeProviders {
        sub_id: sub_id.clone(),
        machine: machine.cloned(),
    };
    client.send_frame(&subscribe).await?;
    let (start_id, mut flow, mut on_feed, begun_here) = match resume_flow {
        Some(existing) => (None, Some(existing), true, false),
        None => {
            let start_id = client.next_id("sign-in-start");
            let start = ClientFrame::ProviderAuthStart {
                req_id: start_id.clone(),
                client_request_id: client.next_id("req"),
                instance_id: account.instance_id.clone(),
                method_id: None,
                machine: machine.cloned(),
            };
            client.send_frame(&start).await?;
            (Some(start_id), None, false, true)
        }
    };

    let mut sign_in = SignIn {
        machine,
        account,
        handoff,
        console,
        asked: None,
        asked_step: None,
        page_shown: None,
        printed: 0,
        begun_here,
    };
    let mut providers: Vec<ServerProviderEntry> = Vec::new();
    let mut answer_id: Option<String> = None;
    // From the first wait on, Ctrl-C ends the sign-in here: by default it would end the process with the terminal's
    // echo off and the sign-in still open. Polled first, so it is set up before anything is asked.
    let mut interrupt = std::pin::pin!(tokio::signal::ctrl_c().fuse());
    loop {
        if let Some(state) = &flow {
            if let Some(end) = end_of(state, &providers) {
                return end.map(|()| SignInResult::SignedIn);
            }
            match sign_in.show(state).await {
                Ok(Some(handoff)) => return Ok(SignInResult::NeedsPerson(handoff)),
                Ok(None) => {}
                Err(why) => {
                    sign_in.cancel(client, state).await;
                    return Err(why);
                }
            }
        }
        let frame = tokio::select! {
            biased;
            Ok(()) = &mut interrupt => {
                if !sign_in.begun_here {
                    return Err(CliOutcome::error(
                        "sign_in_left",
                        "Stopped following. The sign-in goes on in GOAT, where it was begun.",
                    ));
                }
                let Some(state) = &flow else {
                    return Err(CliOutcome::error(
                        "sign_in_cancelled",
                        "Stopped before the host answered. If the sign-in still begins, cancel it in Settings > Providers.",
                    ));
                };
                let ended = sign_in.cancel(client, state).await;
                return ended
                    .and_then(|state| end_of(&state, &providers))
                    .map(|res| res.map(|()| SignInResult::SignedIn))
                    .unwrap_or_else(|| {
                        Err(CliOutcome::error("sign_in_cancelled", "The sign-in was cancelled."))
                    });
            }
            frame = client.next_host_frame_opt(None) => frame?,
            line = sign_in.console.line() => {
                let sent = match (line, &flow) {
                    (Ok(line), Some(state)) => sign_in.answer(client, state, line).await,
                    (Ok(_), None) => Ok(None),
                    (Err(why), _) => Err(why),
                };
                match sent {
                    Ok(sent) => answer_id = sent.or(answer_id),
                    Err(why) => {
                        if let Some(state) = &flow {
                            sign_in.cancel(client, state).await;
                        }
                        return Err(why);
                    }
                }
                continue;
            }
        };
        match frame {
            HostFrame::Providers {
                sub_id: sid,
                providers: listed,
                ..
            } if sid == sub_id => {
                providers = listed;
                let row = providers
                    .iter()
                    .find(|p| p.instance_id == account.instance_id);
                let Some(row) = row else {
                    return Err(CliOutcome::error(
                        "provider_not_found",
                        "The account was removed while it was signing in.",
                    ));
                };
                let Some(ours) = &mut flow else { continue };
                match &row.auth_flow {
                    Some(shown) if shown.flow_id == ours.flow_id => {
                        *ours = shown.clone();
                        on_feed = true;
                    }
                    // Until the feed shows this flow, what it shows is the one before.
                    _ if !on_feed => {}
                    _ => {
                        return Err(CliOutcome::error(
                            "sign_in_replaced",
                            "Another sign-in of this account took the place of this one. goat2 provider list shows its state.",
                        ));
                    }
                }
            }
            HostFrame::CommandResult {
                req_id,
                ok,
                value,
                error,
            } if start_id.as_deref() == Some(req_id.as_str()) => {
                if !ok {
                    return Err(map_command_error(error, client.secrets()));
                }
                let value = value.unwrap_or_default();
                if value.auth_flow_created == Some(false) {
                    sign_in.begun_here = false;
                    sign_in
                        .console
                        .say("A sign-in of this account is already running. Following it.");
                }
                let Some(started) = value.auth_state else {
                    return Err(CliOutcome::error(
                        "protocol_error",
                        "goat2-host started a sign-in without its state",
                    ));
                };
                // The feed can be ahead of this answer.
                let row = providers
                    .iter()
                    .find(|p| p.instance_id == account.instance_id);
                let shown = row
                    .and_then(|p| p.auth_flow.as_ref())
                    .filter(|shown| shown.flow_id == started.flow_id);
                on_feed = shown.is_some();
                flow = Some(shown.cloned().unwrap_or(*started));
            }
            HostFrame::CommandResult {
                req_id,
                ok: false,
                error,
                ..
            } if Some(&req_id) == answer_id.as_ref() => {
                // The step still waits (a mistyped key): say why and ask again.
                if let CliOutcome::Error { message, .. } =
                    map_command_error(error, client.secrets())
                {
                    sign_in.console.say(&plain(&message));
                }
                sign_in.asked_step = None;
            }
            HostFrame::Error {
                sub_id: sub,
                req_id: req,
                code,
                message,
            } if sub.as_ref().is_none_or(|s| *s == sub_id)
                && req.as_ref().is_none_or(|r| {
                    start_id.as_deref() == Some(r.as_str()) || Some(r) == answer_id.as_ref()
                }) =>
            {
                return Err(CliOutcome::error(
                    code,
                    scrub_text(&message, client.secrets()),
                ));
            }
            _ => {}
        }
    }
}

impl SignIn<'_> {
    fn needs_person_handoff(
        &self,
        state: &ProviderAuthState,
        page: Option<&str>,
        why: &str,
    ) -> NeedsPersonHandoff {
        NeedsPersonHandoff {
            flow_id: state.flow_id.clone(),
            origin: page.map(origin_of),
            reason: why.to_owned(),
        }
    }

    /// Tells the person what the flow waits for. What was said already is not said again.
    async fn show(
        &mut self,
        state: &ProviderAuthState,
    ) -> Result<Option<NeedsPersonHandoff>, CliOutcome> {
        if state.phase != ProviderAuthPhase::Waiting {
            // A provider that refused what was typed can wait on the same step again.
            self.asked_step = None;
            return Ok(None);
        }
        let page = page_of(state).map(str::to_owned);
        let Some(step) = step_of(state) else {
            return match page {
                Some(page) => self.show_page(&page, None).await.map(|()| None),
                None => Ok(None),
            };
        };
        let id = step_id(step).to_owned();
        let can_type = self.console.can_type();
        match step {
            ProviderAuthInteraction::Browser {
                url,
                requires_consent: true,
                ..
            } => {
                if !self.is_new_step(&id) {
                    return Ok(None);
                }
                if !can_type {
                    if self.console.in_thread() {
                        return Ok(Some(self.needs_person_handoff(
                            state,
                            Some(url.as_str()),
                            "to allow the sign-in page",
                        )));
                    }
                    return Err(needs_terminal("to allow the sign-in page"));
                }
                let origin = origin_of(url);
                let prompt =
                    format!("Allow this provider to open its sign-in page on {origin}? [y/N] ");
                self.asked = Some(Asked::Consent { step: id });
                self.console.ask(&prompt, false)?;
                Ok(None)
            }
            ProviderAuthInteraction::Browser {
                accepts_callback, ..
            } => {
                if accepts_callback == &Some(true) && can_type && self.is_new_step(&id) {
                    self.asked = Some(Asked::Callback);
                    self.console.ask("", true)?;
                    self.show_page_of(page, None).await?;
                    self.console.say(
                        "If the browser ends on an address it cannot open, paste that address here (it is not shown).",
                    );
                    return Ok(None);
                }
                self.show_page_of(page, None).await?;
                Ok(None)
            }
            ProviderAuthInteraction::DeviceCode { user_code, .. } => {
                let code = plain(user_code);
                self.show_page_of(page, Some(&code)).await?;
                Ok(None)
            }
            ProviderAuthInteraction::Terminal { output, .. } => {
                // Hidden before the first prompt: what is typed here may be a sign-in code.
                let ask = can_type && self.is_new_step(&id);
                if ask {
                    self.asked = Some(Asked::TerminalLine { step: id });
                    self.console.ask("", true)?;
                }
                if page.is_some() {
                    let first = self.page_shown.is_none();
                    self.show_page_of(page, None).await?;
                    if first && can_type {
                        self.console.say(
                            "If the page shows a code, paste it here and press Enter (it is not shown).",
                        );
                    }
                } else if can_type {
                    let text = output.get(self.printed..).unwrap_or(output);
                    let text = plain(text);
                    if !text.trim().is_empty() {
                        self.console.say(text.trim_end());
                    }
                    self.printed = output.len();
                }
                Ok(None)
            }
            ProviderAuthInteraction::Credentials { fields, .. } => {
                if !self.is_new_step(&id) {
                    return Ok(None);
                }
                // Open/display any sign-in page before checking whether this terminal can type,
                // so operators still get the browser/Aside tab opened on credential/code flows.
                self.show_page_of(page.clone(), None).await?;
                if !can_type {
                    if self.console.in_thread() {
                        return Ok(Some(self.needs_person_handoff(
                            state,
                            page.as_deref(),
                            "to type the key",
                        )));
                    }
                    return Err(needs_terminal("to type the key"));
                }
                self.ask_field(id, fields.clone(), BTreeMap::new())?;
                Ok(None)
            }
        }
    }

    /// Whether step was not asked about yet. It counts as asked from now on.
    fn is_new_step(&mut self, step: &str) -> bool {
        let new = self.asked_step.as_deref() != Some(step);
        self.asked_step = Some(step.to_owned());
        new
    }

    fn ask_field(
        &mut self,
        step: String,
        fields: Vec<ProviderCredentialField>,
        typed: BTreeMap<String, String>,
    ) -> Result<(), CliOutcome> {
        if let Some(next) = fields.get(typed.len()) {
            let hidden = if next.secret { " (not shown)" } else { "" };
            let prompt = format!("{}{hidden}: ", plain(&next.label));
            self.console.ask(&prompt, next.secret)?;
            self.asked = Some(Asked::Field {
                step,
                fields,
                typed,
            });
        }
        Ok(())
    }

    async fn show_page_of(
        &mut self,
        page: Option<String>,
        code: Option<&str>,
    ) -> Result<(), CliOutcome> {
        match page {
            Some(page) => self.show_page(&page, code).await,
            None => Ok(()),
        }
    }

    async fn show_page(&mut self, page: &str, code: Option<&str>) -> Result<(), CliOutcome> {
        if self.page_shown.as_deref() == Some(page) {
            return Ok(());
        }
        self.page_shown = Some(page.to_owned());
        let mut opened = false;
        if let Some(handoff) = self.handoff {
            let is_remote = self.machine.is_some();
            match sign_in_page::open(handoff, &self.account.driver, page, is_remote).await {
                Ok(()) => opened = true,
                Err(why) => self.console.say(&why),
            }
        }
        let place = match self.handoff {
            Some(SignInHandoff::Aside) => "Aside",
            _ => "your browser",
        };
        // The whole address belongs to this one sign-in. A thread keeps its output, so it gets the origin only.
        let address = if self.console.in_thread() {
            origin_of(page)
        } else {
            plain(page)
        };
        self.console.say(&if opened {
            format!("Finish the sign-in in {place}: {address}")
        } else if self.console.in_thread() {
            format!(
                "The sign-in waits for its page on {address}. Open it from Settings > Providers in GOAT, or run this command with --handoff browser or --handoff aside."
            )
        } else {
            format!("Open this address to sign in:\n  {address}")
        });
        if let Some(code) = code {
            self.console.say(&format!("Enter this code there: {code}"));
        }
        Ok(())
    }

    /// Sends what a typed line answers. Returns the request to watch for a refusal.
    async fn answer(
        &mut self,
        client: &mut HostClient,
        state: &ProviderAuthState,
        line: String,
    ) -> Result<Option<String>, CliOutcome> {
        let Some(asked) = self.asked.take() else {
            return Ok(None);
        };
        let (step, response) = match asked {
            Asked::Field {
                step,
                fields,
                mut typed,
            } => {
                if line.trim().is_empty() {
                    self.ask_field(step, fields, typed)?;
                    return Ok(None);
                }
                if let Some(field) = fields.get(typed.len()) {
                    typed.insert(field.name.clone(), line);
                }
                if typed.len() < fields.len() {
                    self.ask_field(step, fields, typed)?;
                    return Ok(None);
                }
                (step, ProviderAuthResponse::Credentials { values: typed })
            }
            Asked::TerminalLine { step } => {
                // The terminal may ask for more than one line.
                self.asked = Some(Asked::TerminalLine { step: step.clone() });
                self.console.ask("", true)?;
                let data = format!("{line}\r");
                (step, ProviderAuthResponse::Terminal { data, size: None })
            }
            Asked::Consent { step } => {
                let allowed = matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes");
                if allowed && let Some(page) = page_of(state) {
                    let page = page.to_owned();
                    self.show_page(&page, None).await?;
                }
                let action = if allowed {
                    ProviderAuthBrowserAction::Accept
                } else {
                    ProviderAuthBrowserAction::Decline
                };
                (step, ProviderAuthResponse::Browser { action })
            }
            Asked::Callback => return self.complete(client, state, &line).await,
        };
        let req_id = client.next_id("sign-in-answer");
        let frame = ClientFrame::ProviderAuthRespond {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            instance_id: self.account.instance_id.clone(),
            flow_id: state.flow_id.clone().unwrap_or_default(),
            interaction_id: step,
            response,
            machine: self.machine.cloned(),
        };
        client.send_frame(&frame).await?;
        Ok(Some(req_id))
    }

    /// The address the person's browser ended on, which finishes a browser sign-in.
    async fn complete(
        &mut self,
        client: &mut HostClient,
        state: &ProviderAuthState,
        line: &str,
    ) -> Result<Option<String>, CliOutcome> {
        // Asked for again below: the sign-in can still end in the browser, or a wrong address be pasted anew.
        self.asked = Some(Asked::Callback);
        self.console.ask("", true)?;
        let Ok(callback_url) =
            serde_json::from_value::<SignInCallbackUrl>(serde_json::Value::from(line))
        else {
            return Ok(None);
        };
        let req_id = client.next_id("sign-in-complete");
        let frame = ClientFrame::ProviderAuthComplete {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            instance_id: self.account.instance_id.clone(),
            flow_id: state.flow_id.clone().unwrap_or_default(),
            callback_url,
            machine: self.machine.cloned(),
        };
        client.send_frame(&frame).await?;
        Ok(Some(req_id))
    }

    /// Cancels the flow this command began, on the machine that runs it. Returns the state it ended in, when the host
    /// said.
    async fn cancel(
        &self,
        client: &mut HostClient,
        state: &ProviderAuthState,
    ) -> Option<ProviderAuthState> {
        if !self.begun_here {
            return None;
        }
        let req_id = client.next_id("sign-in-cancel");
        let frame = ClientFrame::ProviderAuthCancel {
            req_id: req_id.clone(),
            client_request_id: client.next_id("req"),
            instance_id: self.account.instance_id.clone(),
            flow_id: state.flow_id.clone()?,
            machine: self.machine.cloned(),
        };
        let answer = client.send_command(&req_id, &frame, CANCEL_TIMEOUT).await;
        Some(*answer.ok()??.auth_state?)
    }
}

fn needs_terminal(why: &str) -> CliOutcome {
    CliOutcome::error(
        "interactive_terminal_required",
        format!(
            "this sign-in needs a person at a terminal {why}. Run it in your own terminal without --json, or sign in from Settings > Providers in GOAT"
        ),
    )
}

fn origin_of(page: &str) -> String {
    url::Url::parse(page).map_or_else(
        |_| "its own site".to_owned(),
        |url| url.origin().ascii_serialization(),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;

    fn test_account() -> ServerProviderEntry {
        serde_json::from_value(json!({
            "instanceId": "claudeAgent",
            "driver": "claudeAgent",
            "enabled": true,
            "capabilities": goat2_host_engines::engine::codex::codex_capabilities(),
            "probe": {
                "installed": true,
                "version": "1.0.0",
                "status": "ready",
                "auth": {"status": "unauthenticated"},
                "models": [],
                "checkedAt": "2026-12-28T00:00:00Z",
            },
        }))
        .unwrap()
    }

    fn credentials_state(url: Option<&str>) -> ProviderAuthState {
        serde_json::from_value(json!({
            "instanceId": "claudeAgent",
            "phase": "waiting",
            "flowId": "flow-cred-1",
            "authorizationUrl": url,
            "expiresAt": null,
            "message": null,
            "interaction": {
                "type": "credentials",
                "id": "cred-step-1",
                "fields": [{"name": "code", "label": "Authorization code", "secret": true}],
            },
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn credentials_branch_shows_page_before_can_type_check() {
        let account = test_account();
        let said = Arc::new(Mutex::new(Vec::new()));
        let console = Console::for_test(false, false, Some(said.clone()), None);
        let mut sign_in = SignIn {
            machine: None,
            account: &account,
            handoff: None,
            console,
            asked: None,
            asked_step: None,
            page_shown: None,
            printed: 0,
            begun_here: true,
        };
        let url = "https://claude.ai/oauth/authorize?client_id=goat&state=s1";
        let state = credentials_state(Some(url));
        let res = sign_in.show(&state).await;
        assert_eq!(
            sign_in.page_shown.as_deref(),
            Some(url),
            "Credentials branch must call show_page_of before can_type check"
        );
        let output = said.lock().unwrap().join("\n");
        assert!(
            output.contains(url),
            "expected sign-in URL to be displayed before can_type failure, got: {output}"
        );
        assert!(
            matches!(
                res,
                Err(CliOutcome::Error { ref code, .. }) if code == "interactive_terminal_required"
            ),
            "non-thread non-TTY must still fail with interactive_terminal_required, got: {res:?}"
        );
    }

    #[tokio::test]
    async fn credentials_branch_in_thread_returns_needs_person_with_origin_only() {
        let account = test_account();
        let said = Arc::new(Mutex::new(Vec::new()));
        let console = Console::for_test(false, true, Some(said.clone()), None);
        let mut sign_in = SignIn {
            machine: None,
            account: &account,
            handoff: None,
            console,
            asked: None,
            asked_step: None,
            page_shown: None,
            printed: 0,
            begun_here: true,
        };
        let url = "https://claude.ai/oauth/authorize?client_id=goat&state=secret-state-token";
        let state = credentials_state(Some(url));
        let handoff = sign_in
            .show(&state)
            .await
            .expect("agent thread shell must return non-destructive handoff")
            .expect("expected NeedsPersonHandoff");
        assert_eq!(sign_in.page_shown.as_deref(), Some(url));
        assert_eq!(handoff.flow_id.as_deref(), Some("flow-cred-1"));
        assert_eq!(handoff.origin.as_deref(), Some("https://claude.ai"));
        let output = said.lock().unwrap().join("\n");
        assert!(output.contains("https://claude.ai"), "{output}");
        assert!(
            !output.contains("secret-state-token"),
            "thread output must never leak full OAuth URL: {output}"
        );
    }

    #[tokio::test]
    async fn browser_consent_in_thread_returns_needs_person_without_opening_page() {
        let account = test_account();
        let said = Arc::new(Mutex::new(Vec::new()));
        let console = Console::for_test(false, true, Some(said.clone()), None);
        let mut sign_in = SignIn {
            machine: None,
            account: &account,
            handoff: None,
            console,
            asked: None,
            asked_step: None,
            page_shown: None,
            printed: 0,
            begun_here: true,
        };
        let state: ProviderAuthState = serde_json::from_value(json!({
            "instanceId": "claudeAgent",
            "phase": "waiting",
            "flowId": "flow-consent-1",
            "authorizationUrl": "https://consent.example.com/auth?token=secret-tok",
            "expiresAt": null,
            "message": null,
            "interaction": {
                "type": "browser",
                "id": "consent-step",
                "url": "https://consent.example.com/auth?token=secret-tok",
                "requiresConsent": true,
            },
        }))
        .unwrap();
        let handoff = sign_in
            .show(&state)
            .await
            .expect("agent thread shell must return non-destructive handoff")
            .expect("expected NeedsPersonHandoff");
        assert_eq!(
            sign_in.page_shown, None,
            "must not open page before human consent"
        );
        assert_eq!(handoff.flow_id.as_deref(), Some("flow-consent-1"));
        assert_eq!(
            handoff.origin.as_deref(),
            Some("https://consent.example.com")
        );
    }
}
