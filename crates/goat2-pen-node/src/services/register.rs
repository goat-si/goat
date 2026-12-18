//! Op `service.register`: a registration lives until its holder's control connection ends, the daemon stops, the
//! node fails closed, or a newer registration of its name replaces it. The connection keeps its control slot until
//! its last line is drained (Go's rule), and every later line on it is an op on the registration (`ops`).
//!
//! A replaced registration's deliveries start closing before anything is written to either holder; the new holder
//! gets its `registered` answer, then the old one its `replaced` notice (after its own `registered` answer, which
//! [`Reg::wmu`] orders), and the old connection is half-closed and drained.
//!
//! Owner: lane P2-E (services). Ports `controlRegister` (`pen/internal/daemon/services.go:494-561`) and
//! `serveOps` (`clientops.go:190-226`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::holder::OP_LINE_CAP;
use goat2_pen_proto::control::reply::{registered_line, replaced_line};
use goat2_pen_proto::tokens::service::{decode_secret32, valid_service_name};

use super::book::{Abort, Reg, RegState};
use super::holder::HolderQueue;
use super::lane::Services;
use super::ops;
use crate::control::{ConnParts, ConnReader, OpCall};
use crate::runtime::{Core, Live};

/// The refusal of a bad service name (`services.go:496`, `servicedial.go:70`).
pub const SERVICE_NAME_RULE: &str =
    "a service name is 1 to 32 of a-z 0-9 -, starts with a letter, and is not pen";

/// Closes deliveries a registration's end handed over.
pub(crate) fn abort_all(doomed: Vec<Abort>) {
    for a in doomed {
        a.close(());
    }
}

/// 16 random bytes as lowercase unpadded base32 (`regIDs`): 26 characters.
fn registration_id() -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let bytes: [u8; 16] = rand::random();
    let mut out = String::with_capacity(26);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in bytes {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((acc >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((acc << (5 - bits)) & 31) as usize]));
    }
    out
}

/// Serves `service.register`.
pub(crate) async fn serve(svc: Arc<Services>, call: OpCall) {
    let OpCall {
        core,
        request: req,
        mut conn,
        ..
    } = call;
    if !valid_service_name(&req.name) {
        let _ = conn.write(&error_line(SERVICE_NAME_RULE)).await;
        return;
    }
    let Some(port) = u16::try_from(req.port).ok().filter(|p| *p >= 1) else {
        let _ = conn.write(&error_line("the port must be 1 to 65535")).await;
        return;
    };
    let Some(key) = decode_secret32(&req.key) else {
        let _ = conn
            .write(&error_line(
                "the key must be 32 bytes, base64url without padding",
            ))
            .await;
        return;
    };
    let reg = Arc::new(Reg {
        id: registration_id(),
        name: req.name.clone(),
        port,
        key,
        queue: HolderQueue::new(),
        wmu: tokio::sync::Mutex::new(()),
        st: Mutex::new(RegState::default()),
    });
    let wguard = reg.wmu.lock().await;
    // The fail-closed state and shutdown end the registration at once, under the gate's sweep: it stops being
    // current, its deliveries are aborted, and its holder may not mutate after them.
    let (gate_svc, gate_reg) = (Arc::clone(&svc), Arc::clone(&reg));
    let live = match core.admit(Live {
        keep: Box::new(|_| true),
        close: Box::new(move |_| {
            gate_reg.queue.fail();
            abort_all(gate_svc.book.end(&gate_reg));
        }),
    }) {
        Ok(k) => k,
        Err(e) => {
            let _ = conn.write(&error_line(&e.to_string())).await;
            return;
        }
    };
    let old = match svc.book.add(&reg) {
        Ok(old) => old,
        Err(e) => {
            core.release(live);
            let _ = conn.write(&error_line(&e)).await;
            return;
        }
    };
    let old = old.map(|(old, doomed)| {
        abort_all(doomed);
        old
    });
    if let (Some(old), Some(ev)) = (&old, svc.client_events()) {
        // The old registration's client sessions start closing before anything is written to either holder
        // (`services.go:533-537`, `d.spawn(func() { d.endRegistration(old) })`).
        let id = old.id.clone();
        tokio::spawn(async move { ev.registration_ended(&id).await });
    }
    if reg.queue.failed() {
        // the gate closed between the admission and the book's add: the registration never serves
        abort_all(svc.book.end(&reg));
    }
    let ConnParts {
        mut reader,
        mut writer,
        slot,
        dial: _,
    } = conn.into_parts();
    let line = registered_line(&reg.id, &reg.name, i64::from(port), true);
    if writer.write(&line).await.is_err() {
        reg.queue.fail();
    }
    reg.queue.attach(writer).await;
    tokio::spawn(Arc::clone(&reg.queue).run());
    drop(wguard);
    if let Some(old) = old {
        // the old holder is told beside its teardown, after its own registered answer
        tokio::spawn(async move {
            let _g = old.wmu.lock().await;
            old.queue.fail_with(Some(replaced_line(&old.id)));
        });
    }
    serve_ops(&svc, &core, &reg, &mut reader).await;
    reg.queue.fail();
    abort_all(svc.book.end(&reg));
    // `endRegistration` (`services.go:549-556`) beside the holder's close-out (Go's `discardAndClose` runs on its own).
    let ended = async {
        if let Some(ev) = svc.client_events() {
            ev.registration_ended(&reg.id).await;
        }
    };
    let closed_out = reg
        .queue
        .close_out(&mut reader, svc.limits.holder_drain, core.stop_signal());
    tokio::join!(ended, closed_out);
    core.release(live);
    core.poke_reach();
    drop(slot);
}

/// Reads the holder's ops one at a time until the connection ends, the daemon stops or the queue fails; each answer
/// is written before the next line is read.
async fn serve_ops(svc: &Arc<Services>, core: &Arc<Core>, reg: &Arc<Reg>, reader: &mut ConnReader) {
    let mut stop = core.stop_signal();
    loop {
        let line = tokio::select! {
            r = reader.read_line(OP_LINE_CAP, Duration::MAX) => match r {
                Ok(l) => l,
                Err(_) => return,
            },
            () = reg.queue.dead() => return,
            _ = stop.stopped() => return,
        };
        let Some(e) = ops::handle(svc, core, reg, &line).await else {
            return;
        };
        // a phone listed or dropped, a pairing invite made or cancelled
        core.poke_reach();
        let written = tokio::select! {
            ok = reg.queue.wait(&e) => ok,
            _ = stop.stopped() => false,
        };
        if !written {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn registration_ids_are_26_base32_characters() {
        let id = super::registration_id();
        assert_eq!(id.len(), 26);
        assert!(goat2_pen_proto::tokens::service::valid_id(&id));
        assert_ne!(id, super::registration_id());
    }
}
