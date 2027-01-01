//! `ClientFrame::MachineCheck`, answered by the WebSocket layer: only the connection knows whether a paired phone or this
//! computer's own window sent it. The frame never enters the command path, its cache or its log.

use goat2_contracts::{AgentSurfaceErrorCode as Code, CommandError, CommandValue};
use goat2_contracts::{ClientFrame, MachineCheckRequest};
use goat2_host_mesh::machine_check::MachineCheckError;
use goat2_host_mesh::phones::Phones;

use crate::api::{CommandReply, Reason, SealedSender, command_error};

fn refused(error: MachineCheckError) -> CommandError {
    let (code, reason) = match error {
        MachineCheckError::NoWindow => (Code::FailedPrecondition, "window_not_open"),
        MachineCheckError::Busy => (Code::Conflict, "machine_check_busy"),
        MachineCheckError::TooMany => (Code::ResourceExhausted, "machine_check_limit"),
        MachineCheckError::NotAvailable => (Code::Unavailable, "not_available"),
        MachineCheckError::NotOpen => (Code::FailedPrecondition, "machine_check_over"),
        MachineCheckError::Malformed => (Code::InvalidRequest, "invalid_request"),
    };
    CommandError {
        code,
        reason: reason.to_owned(),
        message: error.to_string(),
        retryable: false,
        details: None,
    }
}

/// start and reveal: the phone on its own session. end: that phone, or this computer's window.
#[allow(clippy::result_large_err)] // reason: the reply type of every command, built once per request
pub(crate) fn command(
    phones: Option<&Phones>,
    sender: &SealedSender,
    frame: ClientFrame,
) -> CommandReply {
    let ClientFrame::MachineCheck { request, .. } = frame else {
        return Err(command_error(Reason::Internal, "not a machine_check frame"));
    };
    let not_allowed = || {
        command_error(
            Reason::NotAllowed,
            "only a phone that is paired with this computer can check it",
        )
    };
    let checks = phones.and_then(Phones::machine_checks).ok_or_else(|| {
        command_error(
            Reason::NotAvailable,
            "this computer cannot be checked from a phone",
        )
    })?;
    let phone = match sender {
        SealedSender::Phone { id, noise_pub } => Some((id, noise_pub.as_str())),
        SealedSender::LocalWindow => None,
        SealedSender::WebSession | SealedSender::Browser | SealedSender::AccountBrowser => {
            return Err(not_allowed());
        }
    };
    let reply = match request {
        MachineCheckRequest::Start => {
            let (id, noise_pub) = phone.ok_or_else(not_allowed)?;
            let name = phones
                .and_then(|phones| phones.name_for(id, noise_pub))
                .ok_or_else(not_allowed)?;
            checks.start(noise_pub, &name, goat2_host_ports::thread_rules::now_ms())
        }
        MachineCheckRequest::Reveal { run_id, nonce } => {
            let (_, noise_pub) = phone.ok_or_else(not_allowed)?;
            checks.reveal(noise_pub, &run_id, &nonce)
        }
        MachineCheckRequest::End { run_id } => {
            checks.end(phone.map(|(_, noise_pub)| noise_pub), &run_id)
        }
    };
    reply
        .map(|reply| CommandValue {
            machine_check: Some(Box::new(reply)),
            ..CommandValue::default()
        })
        .map_err(refused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::MachineCheckReply;
    use goat2_host_mesh::machine_check::MachineChecks;
    use goat2_pen_proto::{identity::PenIdentity, machine_check::MachineKeys};
    use serde_json::json;

    const KEY_A: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    const KEY_B: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";

    fn phones() -> Phones {
        let phones = Phones::in_memory();
        phones.add_phone_for_test("a", KEY_A);
        phones.serve_machine_checks(MachineChecks::new(Box::new(|| {
            let id = PenIdentity::from_seeds([1; 32], [2; 32]).ok()?;
            Some(MachineKeys {
                sign_pub: *id.sign_pub(),
                noise_pub: *id.noise_pub(),
            })
        })));
        phones
    }

    fn phone(id: &str, noise_pub: &str) -> SealedSender {
        SealedSender::Phone {
            id: id.into(),
            noise_pub: noise_pub.into(),
        }
    }

    #[allow(clippy::result_large_err)] // reason: the reply type of every command
    fn send(phones: &Phones, sender: &SealedSender, request: serde_json::Value) -> CommandReply {
        let frame = json!({"type": "machine_check", "reqId": "r", "clientRequestId": "c", "request": request});
        command(Some(phones), sender, serde_json::from_value(frame).unwrap())
    }

    fn reason(reply: CommandReply) -> String {
        reply.unwrap_err().reason
    }

    #[test]
    fn only_a_listed_phone_starts_a_check() {
        let phones = phones();
        let _window = phones.machine_checks().unwrap().window();
        for sender in [
            SealedSender::Browser,
            SealedSender::WebSession,
            SealedSender::AccountBrowser,
            SealedSender::LocalWindow,
            phone("removed", KEY_B),
            phone("a", KEY_B),
        ] {
            let reply = send(&phones, &sender, json!({"op": "start"}));
            assert_eq!(reason(reply), "not_allowed");
        }
        let reply = send(&phones, &phone("a", KEY_A), json!({"op": "start"})).unwrap();
        let opened = matches!(
            reply.machine_check.as_deref(),
            Some(MachineCheckReply::Opened { .. })
        );
        assert!(opened);
    }

    #[test]
    fn the_window_ends_a_check_and_a_browser_does_not() {
        let phones = phones();
        let _window = phones.machine_checks().unwrap().window();
        let own = phone("a", KEY_A);
        let start = send(&phones, &own, json!({"op": "start"})).unwrap();
        let Some(MachineCheckReply::Opened { run_id, .. }) = start.machine_check.as_deref() else {
            panic!("{start:?}")
        };
        let end = json!({"op": "end", "runId": run_id});
        let reveal = json!({"op": "reveal", "runId": run_id, "nonce": KEY_B});
        for sender in [SealedSender::Browser, SealedSender::WebSession] {
            assert_eq!(reason(send(&phones, &sender, end.clone())), "not_allowed");
        }
        let by_window = send(&phones, &SealedSender::LocalWindow, reveal.clone());
        assert_eq!(reason(by_window), "not_allowed");
        assert!(send(&phones, &own, reveal.clone()).is_ok());
        assert!(send(&phones, &SealedSender::LocalWindow, end).is_ok());
        assert_eq!(reason(send(&phones, &own, reveal)), "machine_check_over");
    }

    #[test]
    fn a_host_without_checks_says_so() {
        let reply = send(
            &Phones::in_memory(),
            &phone("a", KEY_A),
            json!({"op": "start"}),
        );
        assert_eq!(reason(reply), "not_available");
    }
}
