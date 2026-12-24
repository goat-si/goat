//! The phones feed of the local UI socket: linked phones, waiting pairings and the digits of a machine check.

use super::*;

/// This machine's phones (R-D phones slice 3b): the whole list on subscribe and on every change, then a
/// phone_pairing for every pairing still waiting (so a reconnect mid-pairing shows it again, R-E), then each
/// pairing as it starts and ends, and phone_invite_ended when this machine's live invite stops pairing (#5642). Local
/// UI socket only (the peer router refuses the frame; the phone router never allows it).
///
/// The digits of a machine check go only to a window that is proven to be on this computer (local_window): this feed is
/// also open to a browser with the UI token.
pub(super) async fn phones_feed(
    phones: Arc<crate::phones::Phones>,
    tx: Tx,
    sub_id: String,
    local_window: bool,
) {
    use crate::phones::{InviteEnd, PairingEvent, PairingView};
    use goat2_host_mesh::machine_check::{MachineCheckEvent, ShownCode};
    let pairing = |v: PairingView| HostFrame::PhonePairing {
        sub_id: sub_id.clone(),
        pairing_id: v.pairing_id,
        invite_id: v.invite_id,
        code: v.code,
        name: v.name,
        platform: v.platform,
        expires_at: v.expires_at,
    };
    let invite_ended = |end: InviteEnd| HostFrame::PhoneInviteEnded {
        sub_id: sub_id.clone(),
        invite_id: end.invite_id,
        reason: end.reason,
    };
    let shown_code = |code: ShownCode| HostFrame::MachineCheckCode {
        sub_id: sub_id.clone(),
        run_id: code.run_id,
        phone_name: code.phone_name,
        code: code.code,
        expires_at: code.expires_at,
    };
    let checks = phones.machine_checks().filter(|_| local_window);
    let mut window = checks.map(goat2_host_mesh::machine_check::MachineChecks::window);
    let mut rx = phones.subscribe();
    // before the snapshot of the waiting pairings, so none starts or ends unseen in between
    let mut events = phones.pairing_events();
    let mut shown = std::collections::BTreeSet::new();
    let rows = rx.borrow_and_update().clone();
    send(
        &tx,
        HostFrame::Phones {
            sub_id: sub_id.clone(),
            phones: rows,
        },
    );
    for view in phones.waiting() {
        shown.insert(view.pairing_id.clone());
        send(&tx, pairing(view));
    }
    if let Some(code) = checks.and_then(goat2_host_mesh::machine_check::MachineChecks::shown) {
        send(&tx, shown_code(code));
    }
    loop {
        tokio::select! {
            check = async {
                match window.as_mut() {
                    Some(window) => window.events.recv().await,
                    None => std::future::pending().await,
                }
            } => match check {
                Ok(MachineCheckEvent::Shown(code)) => send(&tx, shown_code(code)),
                Ok(MachineCheckEvent::Ended { run_id }) => {
                    send(&tx, HostFrame::MachineCheckEnded { sub_id: sub_id.clone(), run_id });
                }
                // The window closes a dialog at its own end time as well.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if let Some(code) = checks.and_then(goat2_host_mesh::machine_check::MachineChecks::shown) {
                        send(&tx, shown_code(code));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => window = None,
            },
            changed = rx.changed() => {
                if changed.is_err() {
                    return;
                }
                let rows = rx.borrow_and_update().clone();
                send(&tx, HostFrame::Phones { sub_id: sub_id.clone(), phones: rows });
            }
            event = events.recv() => match event {
                Ok(PairingEvent::Started(view)) => {
                    if shown.insert(view.pairing_id.clone()) {
                        send(&tx, pairing(view));
                    }
                }
                Ok(PairingEvent::Ended { pairing_id, outcome }) => {
                    shown.remove(&pairing_id);
                    send(&tx, HostFrame::PhonePairingEnded { sub_id: sub_id.clone(), pairing_id, outcome });
                }
                Ok(PairingEvent::InviteEnded(end)) => send(&tx, invite_ended(end)),
                // fell behind: show what waits now; one shown that no longer waits has ended (how is not known
                // any more, and the list feed shows an accepted phone); every invite end the host still keeps is sent
                // again, so a QR whose end was lost leaves the screen (the client ignores one it already has)
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let waiting = phones.waiting();
                    let gone: Vec<String> = shown
                        .iter()
                        .filter(|id| !waiting.iter().any(|v| &v.pairing_id == *id))
                        .cloned()
                        .collect();
                    for pairing_id in gone {
                        shown.remove(&pairing_id);
                        send(&tx, HostFrame::PhonePairingEnded {
                            sub_id: sub_id.clone(),
                            pairing_id,
                            outcome: goat2_contracts::PhonePairingOutcome::Expired,
                        });
                    }
                    for view in waiting {
                        if shown.insert(view.pairing_id.clone()) {
                            send(&tx, pairing(view));
                        }
                    }
                    for end in phones.recent_invite_ends() {
                        send(&tx, invite_ended(end));
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}
