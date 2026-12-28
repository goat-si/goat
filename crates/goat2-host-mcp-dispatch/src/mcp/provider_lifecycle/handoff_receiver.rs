//! Takes the callback of a sign-in on another machine whose page Aside opens here.
//!
//! Such a page sends the browser back to a loopback address of the machine the browser runs on, which is this one, while the
//! provider waits on the other. [Receivers::listen] opens the single-use listener of [SignInHandoffDriver] before Aside
//! starts. A task of the host serves it, so a tool call that is dropped does not end a delivery that began.
//!
//! A sign-in on this machine gets none. The provider's own program listens at that address (accepts_callback is only set
//! for a port its process owns), and a second listener could take its callback away.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use goat2_contracts::{MachineRef, ProviderAuthInteraction, ProviderAuthState};
use goat2_engine_api::loopback_callback::{LoopbackHostFamily, parse_loopback_callback};
use goat2_host_ports::mcp::provider_lifecycle::ValidatedAuthUrl;
use goat2_host_secrets::ZeroizingString;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::handoff_driver::{
    HandoffDeliveryTarget, HandoffOutcome, HandoffRegisterError, HandoffRejectReason,
    HandoffSessionSpec, HostProviderAuthSink, SignInHandoffDriver,
};
use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::providers::Providers;

/// How long a new listener waits for an older one of the same account to let go of its port.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

/// Where the callback of a sign-in page stands. It carries nothing secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Callback {
    /// This machine waits for it.
    Listening,
    /// It arrived and is on its way to the other machine.
    Delivering,
    /// This machine cannot take it, mostly because another program holds the port.
    Unavailable,
    Ended(HandoffOutcome),
}

impl Callback {
    /// The page would come back with a callback that is never sent on.
    pub(super) fn is_replay(self) -> bool {
        self == Self::Ended(HandoffOutcome::Rejected {
            reason: HandoffRejectReason::Replayed,
        })
    }

    /// Adds it to the answer of a sign-in.
    pub(super) fn note(self, answer: &mut Value) {
        answer["callbackHandoff"] = match self {
            Self::Listening => json!({ "outcome": "listening" }),
            Self::Delivering => json!({ "outcome": "delivering" }),
            Self::Unavailable => json!({ "outcome": "unavailable" }),
            Self::Ended(outcome) => json!(outcome),
        };
        // Once the sign-in moved on, its phase says more than the callback does.
        if !matches!(answer["phase"].as_str(), Some("starting" | "waiting")) {
            return;
        }
        answer["message"] = json!(match self {
            Self::Listening =>
                "Finish the sign-in in the opened page within 2 minutes. This machine takes its callback. Look at the result with action 'status'.",
            Self::Delivering | Self::Ended(HandoffOutcome::Accepted) =>
                "The callback of the sign-in page was sent to the remote host. Look at the result with action 'status'.",
            Self::Unavailable =>
                "This machine could not listen for the callback of the sign-in page. If the page does not finish the sign-in, collect its address with handoff.create kind 'code' and pass it to provider.auth_respond.",
            Self::Ended(HandoffOutcome::Expired) =>
                "The sign-in page did not come back within 2 minutes. Call provider.login again with a new clientRequestId to open it once more.",
            Self::Ended(HandoffOutcome::UnknownOutcome) =>
                "The callback was sent to the remote host, but its answer was lost. It is not sent again. Look at the sign-in with action 'status', or cancel it and start a new one.",
            Self::Ended(HandoffOutcome::Rejected {
                reason: HandoffRejectReason::Replayed,
            }) =>
                "The callback of this sign-in was already used, so its page was not opened again. Look at the sign-in with action 'status', or cancel it and start a new one.",
            Self::Ended(HandoffOutcome::Rejected {
                reason: HandoffRejectReason::HostUnreachable,
            }) =>
                "The remote host could not be reached, so the callback was not sent. Cancel the sign-in and start a new one once the host is back.",
            Self::Ended(HandoffOutcome::Rejected { .. }) =>
                "The callback of the sign-in page was not accepted. Cancel the sign-in and start a new one.",
        });
    }
}

/// The listener of one sign-in, open or over, or that it could not be opened.
struct Run {
    flow_id: String,
    /// None if this machine could not listen.
    outcome: Option<watch::Receiver<Option<HandoffOutcome>>>,
    /// It took over from a listener that still waited, so an earlier page of the sign-in can come back to it.
    earlier_page: bool,
    /// Ended by a cancel, a sign-out or a callback given by hand, so its outcome says nothing.
    stopped: bool,
}

/// The machine and the provider instance on it.
type Account = (String, String);

fn account(machine: &MachineRef, instance_id: &str) -> Account {
    (machine.node_id.clone(), instance_id.to_owned())
}

/// The callback listeners of one host, at most one for each account.
pub(super) struct Receivers {
    driver: Arc<SignInHandoffDriver>,
    runs: Mutex<HashMap<Account, Run>>,
    /// Held while a listener is opened, so two starts do not fight over a port.
    opening: tokio::sync::Mutex<()>,
}

static HOSTS: Mutex<Vec<(Weak<Providers>, Arc<Receivers>)>> = Mutex::new(Vec::new());

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The listeners of host. They live as long as it does and do not keep it alive.
pub(super) fn for_host(host: &Host) -> Arc<Receivers> {
    for_host_with(host, |sink| SignInHandoffDriver::new(sink))
}

fn for_host_with(
    host: &Host,
    driver: impl FnOnce(Arc<HostProviderAuthSink>) -> SignInHandoffDriver,
) -> Arc<Receivers> {
    let own = Arc::downgrade(host.provider_registry());
    let mut hosts = lock(&HOSTS);
    hosts.retain(|(of, _)| of.strong_count() > 0);
    if let Some((_, receivers)) = hosts.iter().find(|(of, _)| of.ptr_eq(&own)) {
        return Arc::clone(receivers);
    }
    let receivers = Arc::new(Receivers {
        driver: Arc::new(driver(Arc::new(HostProviderAuthSink::new(host)))),
        runs: Mutex::default(),
        opening: tokio::sync::Mutex::default(),
    });
    hosts.push((own, Arc::clone(&receivers)));
    receivers
}

/// Gives host listeners that read the time from clock. Call it before the first sign-in.
#[cfg(test)]
pub(super) fn use_clock(host: &Host, clock: super::handoff_driver::MonotonicClock) {
    for_host_with(host, |sink| SignInHandoffDriver::with_clock(sink, clock));
}

/// Whether a sign-in is finished with the address its page comes back to.
pub(super) fn takes_callback_url(state: &ProviderAuthState) -> bool {
    matches!(
        state.interaction.as_ref().and_then(Option::as_ref),
        Some(
            ProviderAuthInteraction::Browser {
                accepts_callback: Some(true),
                ..
            } | ProviderAuthInteraction::Terminal {
                accepts_callback: Some(true),
                ..
            }
        )
    )
}

/// What the callback of a sign-in is given to, None if it takes none. provider.auth_respond has the same rule.
fn target(machine: &MachineRef, state: &ProviderAuthState) -> Option<HandoffDeliveryTarget> {
    let (instance_id, machine) = (state.instance_id.clone(), Some(machine.clone()));
    if takes_callback_url(state) {
        return Some(HandoffDeliveryTarget::CallbackUrl {
            instance_id,
            machine,
        });
    }
    match state.interaction.as_ref()?.as_ref()? {
        ProviderAuthInteraction::Credentials { id, fields }
            if fields.len() == 1 && fields[0].name == "code" =>
        {
            Some(HandoffDeliveryTarget::CredentialCode {
                instance_id,
                interaction_id: id.clone(),
                field_name: "code".to_owned(),
                machine,
            })
        }
        _ => None,
    }
}

/// ChatGPT's onboarding adds a suffix to the state it was given. Codex and the window's relay allow it as well.
fn may_add_state_suffix(page: &ValidatedAuthUrl) -> bool {
    let host = page.origin.strip_prefix("https://").unwrap_or_default();
    ["openai.com", "chatgpt.com"].iter().any(|site| {
        host.strip_suffix(site)
            .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
    })
}

impl Receivers {
    /// Opens the listener for the callback of page, which the sign-in state of an account on machine shows and which is
    /// opened next. None if the page does not come back to a loopback address or the sign-in takes no callback.
    pub(super) async fn listen(
        &self,
        host: &Host,
        caller: &Caller,
        machine: &MachineRef,
        state: &ProviderAuthState,
        page: &ValidatedAuthUrl,
    ) -> Option<Callback> {
        let flow_id = state.flow_id.clone().filter(|id| !id.is_empty())?;
        let target = target(machine, state)?;
        let suffix = may_add_state_suffix(page);
        let back = parse_loopback_callback(&page.full_url, suffix)?;
        let (name, ip) = match back.host_family {
            LoopbackHostFamily::Localhost => ("localhost", IpAddr::V4(Ipv4Addr::LOCALHOST)),
            LoopbackHostFamily::Ipv4Only => ("127.0.0.1", IpAddr::V4(Ipv4Addr::LOCALHOST)),
            LoopbackHostFamily::Ipv6Only => ("[::1]", IpAddr::V6(Ipv6Addr::LOCALHOST)),
        };
        let account = account(machine, state.instance_id.as_str());

        let _opening = self.opening.lock().await;
        let earlier_page = self.end_older(&account, &flow_id).await;
        // From here to the task there is no await, so a dropped call leaves no listener that nobody serves.
        let registered = self.driver.register_session(HandoffSessionSpec {
            flow_id: flow_id.clone(),
            expected_state: ZeroizingString::new(back.state),
            allow_state_suffix: suffix,
            expected_origin: format!("http://{name}:{}", back.port),
            expected_path: back.path,
            target,
        });
        match registered {
            Ok(()) => {}
            Err(HandoffRegisterError::DuplicateFlow) if self.driver.is_claimed(&flow_id) => {
                return Some(Callback::Ended(HandoffOutcome::Rejected {
                    reason: HandoffRejectReason::Replayed,
                }));
            }
            Err(_) => return Some(self.unavailable(account, flow_id)),
        }
        let at = SocketAddr::new(ip, back.port);
        let Ok(receiver) = self.driver.bind_loopback_receiver(&flow_id, at) else {
            self.driver.cancel_session(&flow_id);
            return Some(self.unavailable(account, flow_id));
        };
        let (ended, outcome) = watch::channel(None);
        let run = Run {
            flow_id,
            outcome: Some(outcome),
            earlier_page,
            stopped: false,
        };
        lock(&self.runs).insert(account, run);
        let (weak, caller, machine) = (host.downgrade(), caller.clone(), machine.clone());
        let instance_id = state.instance_id.clone();
        let task = tokio::spawn(async move {
            let outcome = receiver.run_until_terminal().await;
            ended.send_replace(Some(outcome));
            if let Some(host) = weak.upgrade() {
                super::audit_lifecycle(
                    &host,
                    &caller,
                    "provider.login",
                    Some(&machine),
                    instance_id.as_str(),
                    "callback_handoff",
                    json!({ "callbackHandoff": outcome }),
                );
            }
        });
        // Only the end of the host ends it early.
        host.track(&task);
        Some(Callback::Listening)
    }

    fn unavailable(&self, account: Account, flow_id: String) -> Callback {
        let run = Run {
            flow_id,
            outcome: None,
            earlier_page: false,
            stopped: false,
        };
        lock(&self.runs).insert(account, run);
        Callback::Unavailable
    }

    /// Ends the account's listener that still waits, and returns when its port is free. True if it waited for flow_id.
    async fn end_older(&self, account: &Account, flow_id: &str) -> bool {
        let older = lock(&self.runs)
            .get(account)
            .and_then(|run| Some((run.flow_id.clone(), run.outcome.clone()?)));
        let Some((older, mut outcome)) = older else {
            return false;
        };
        let waited = self.driver.cancel_session(&older);
        let over = outcome.wait_for(Option::is_some);
        let _ = tokio::time::timeout(RELEASE_WAIT, over).await;
        waited && older == flow_id
    }

    /// Aside did not open the page that a listener was just opened for. An earlier page of the sign-in keeps the listener,
    /// and so does a page that Aside may have opened before it took too long.
    pub(super) fn launch_failed(
        &self,
        machine: &MachineRef,
        state: &ProviderAuthState,
        failure: &SurfaceResult,
    ) {
        let instance_id = state.instance_id.as_str();
        let may_be_open =
            matches!(failure, SurfaceResult::Error { error } if error.code == ErrorCode::Timeout);
        let earlier_page = lock(&self.runs)
            .get(&account(machine, instance_id))
            .is_some_and(|run| run.earlier_page);
        if !may_be_open && !earlier_page {
            self.stop(machine, instance_id, state.flow_id.as_deref());
        }
    }

    /// Ends the listener of an account, or only of the sign-in flow_id. A callback that arrived is still delivered.
    pub(super) fn stop(&self, machine: &MachineRef, instance_id: &str, flow_id: Option<&str>) {
        let mut runs = lock(&self.runs);
        if let Some(run) = runs.get_mut(&account(machine, instance_id))
            && flow_id.is_none_or(|id| id == run.flow_id)
            && (run.outcome.is_none() || self.driver.cancel_session(&run.flow_id))
        {
            run.stopped = true;
        }
    }

    /// Where the callback of a sign-in stands, None if this machine never listened for it.
    pub(super) fn seen(&self, machine: &MachineRef, state: &ProviderAuthState) -> Option<Callback> {
        let runs = lock(&self.runs);
        let run = runs.get(&account(machine, state.instance_id.as_str()))?;
        if run.stopped || state.flow_id.as_deref() != Some(run.flow_id.as_str()) {
            return None;
        }
        let Some(outcome) = &run.outcome else {
            return Some(Callback::Unavailable);
        };
        let ended = *outcome.borrow();
        Some(match ended {
            Some(outcome) => Callback::Ended(outcome),
            None if self.driver.is_claimed(&run.flow_id) => Callback::Delivering,
            None => Callback::Listening,
        })
    }
}
