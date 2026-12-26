//! Ops `service.dial`, `service.dial.direct` and `service.dial.primary` (contract "Service dial"): a program on this
//! machine opens a service stream to a member through the running node. The control connection becomes the stream:
//! after the `ready` answer the node writes the member's bytes raw and half-closes at the member's FIN; the program
//! writes length-prefixed frames (4-byte big-endian length, at most [`MAX_DIAL_FRAME`]), a zero-length frame being its
//! FIN, after which the socket must stay open and quiet. A socket that ends without that frame, a byte after it, or an
//! oversized frame aborts the session, as a pipe whose process is killed does.
//!
//! A dial takes a slot of the separate dial pool (512) and gives its control slot back before any network work
//! (`ControlConn::take_dial_slot`), so streams never starve `status`, watches or `stop`; a full pool answers `busy`.
//! While the session opens, the node keeps reading (up to [`MAX_EARLY`] bytes, handed to the frame reader) so a program
//! that hangs up cancels the dial. A live stream is admitted with [`Core::admit`]: a view that drops the member or
//! this node, the fail-closed state and shutdown close it at once.
//!
//! Owner: lane P2-E (services). Ports `controlServiceDial`, `exactMember`, `sameRelay`, `selfMember`, `handoff`
//! and `frameReader` (`pen/internal/daemon/servicedial.go`).

use std::sync::{Arc, Mutex};

use goat2_pen_net::conn::Link;
use goat2_pen_net::splice::splice;
use goat2_pen_proto::control::reply::{DialReply, NO_BETTER_PATH_CODE, NO_DIRECT_PATH_CODE};
use goat2_pen_proto::control::{error_line, unknown_op};
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::mesh::view::{Member, View};
use goat2_pen_proto::tokens::invite::relay_origin;
use goat2_pen_proto::tokens::service::{decode_key32, valid_service_name};
use goat2_pen_proto::wire::close_code;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};

use super::gate::{Gate, Gated, GatedLink, close_link_now};
use super::lane::Services;
use super::opener::{OpenRequest, Target, dial_error, direct_urls, path_line};
use super::register::SERVICE_NAME_RULE;
use crate::control::{ConnParts, ConnReader, OpCall};
use crate::runtime::{AdmitError, CloseWhy, Core, Live, LiveKey};

/// Bytes a program may send before `ready` that the node keeps while it dials (`maxEarly`).
pub const MAX_EARLY: usize = 64 << 10;
/// One frame from the program at most (`maxDialFrame`).
pub const MAX_DIAL_FRAME: usize = 1 << 20;

/// Which dial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Every path: direct candidates, the configured relays.
    Any,
    /// Only the member's direct candidates, never a relay (v1.20).
    Direct,
    /// Only this node's primary relay, its first configured one.
    Primary,
}

/// `exactMember`: exactly the member with `node_id` and exactly the Noise key text `noise`.
pub fn exact_member(v: &View, node_id: &str, noise: &str) -> Result<Member, String> {
    let Some(m) = v.member_by_node_id(node_id) else {
        return Err(format!("node {node_id} is not a member"));
    };
    if m.noise_pub != noise {
        return Err(format!(
            "node {node_id} has a different Noise key in this machine's view than noisePub"
        ));
    }
    Ok(m.clone())
}

/// `sameRelay`: the same relay origin; unparsable URLs are the same only when equal as text.
pub fn same_relay(a: &str, b: &str) -> bool {
    match (relay_origin(a), relay_origin(b)) {
        (Ok(oa), Ok(ob)) => oa == ob,
        _ => a == b,
    }
}

fn self_member(core: &Core) -> bool {
    core.view().members.contains_key(&core.keys().sign_pub)
}

/// Releases an admitted stream when the dial ends.
struct Admitted(Arc<Core>, LiveKey);

impl Drop for Admitted {
    fn drop(&mut self) {
        self.0.release(self.1);
    }
}

/// Reads what the program sends while the dial runs; returns once it hung up or sent more than [`MAX_EARLY`].
async fn watch_early(r: &mut ConnReader, early: &mut Vec<u8>) {
    let mut buf = [0u8; 4096];
    loop {
        match r.inner().read(&mut buf).await {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                early.extend_from_slice(&buf[..n]);
                if early.len() > MAX_EARLY {
                    return;
                }
            }
        }
    }
}

/// Decodes the program's frames into `out` (its end is the program's FIN); any broken frame, an end without the FIN
/// frame, or a byte or end after it aborts the stream. It never ends `out` on an abort, so a broken program is never
/// taken for a clean FIN.
async fn frame_pump(
    early: Vec<u8>,
    mut reader: ConnReader,
    mut out: DuplexStream,
    gate: Arc<Gate<End>>,
) {
    let mut src = std::io::Cursor::new(early).chain(reader.inner());
    let mut buf = vec![0u8; 32 << 10];
    'frames: loop {
        let mut hdr = [0u8; 4];
        if src.read_exact(&mut hdr).await.is_err() {
            break;
        }
        let n = u32::from_be_bytes(hdr) as usize;
        if n == 0 {
            let _ = out.shutdown().await;
            let mut one = [0u8; 1];
            let _ = src.read(&mut one).await;
            break;
        }
        if n > MAX_DIAL_FRAME {
            break;
        }
        let mut left = n;
        while left > 0 {
            let want = left.min(buf.len());
            match src.read(&mut buf[..want]).await {
                Ok(0) | Err(_) => break 'frames,
                Ok(k) => {
                    if out.write_all(&buf[..k]).await.is_err() {
                        break 'frames;
                    }
                    left -= k;
                }
            }
        }
    }
    gate.close(End::Program);
    std::future::pending::<()>().await;
}

/// Serves one `service.dial*` op.
pub(crate) async fn serve(svc: Arc<Services>, call: OpCall, mode: Mode) {
    let OpCall {
        core,
        request: req,
        mut conn,
        ..
    } = call;
    let Some(opener) = svc.opener.clone() else {
        let _ = conn.write(&unknown_op(&req.op)).await;
        return;
    };
    let invalid = if !valid_service_name(&req.name) {
        Some(SERVICE_NAME_RULE)
    } else if !valid_node_id(&req.node_id) {
        Some("bad nodeId")
    } else if decode_key32(&req.noise_pub).is_none() {
        Some("the noisePub must be 32 bytes, base64url without padding")
    } else {
        None
    };
    if let Some(e) = invalid {
        let _ = conn.write(&error_line(e)).await;
        return;
    }
    let loopback = svc.limits.direct_loopback;
    // A direct-only dial with nothing to dial is answered before it takes a stream place, so a full pool still says
    // no_direct_path and the host stops asking for that member.
    if mode == Mode::Direct
        && let Ok(m) = exact_member(&core.view(), &req.node_id, &req.noise_pub)
        && direct_urls(&m, loopback).is_empty()
    {
        let r = DialReply::Failed {
            code: Some(NO_DIRECT_PATH_CODE.into()),
            error: format!("node {} publishes no direct address", m.node_id),
        };
        let _ = conn.write(&r.line(true)).await;
        return;
    }
    let primary = core
        .config()
        .relay_list()
        .into_iter()
        .next()
        .unwrap_or_default();
    if mode == Mode::Primary
        && (primary.is_empty() || req.relay.is_empty() || same_relay(&primary, &req.relay))
    {
        let r = DialReply::Failed {
            code: Some(NO_BETTER_PATH_CODE.into()),
            error: "the session already runs on this node's primary relay".into(),
        };
        let _ = conn.write(&r.line(true)).await;
        return;
    }
    if !conn.take_dial_slot(core.dial_slots()) {
        let _ = conn.write(&DialReply::Busy.line(true)).await;
        return;
    }
    let m = match exact_member(&core.view(), &req.node_id, &req.noise_pub) {
        Ok(m) => m,
        Err(error) => {
            let _ = conn.write(&DialReply::Refused { error }.line(true)).await;
            return;
        }
    };
    let ConnParts {
        mut reader,
        mut writer,
        slot: _,
        dial: _dial_slot,
    } = conn.into_parts();
    // The stream is admitted before the dial, so a revoke, the fail-closed state or shutdown cancels a dial in
    // progress too, and a session opened after one is closed at once.
    let gate: Arc<Gate<End>> = Gate::new();
    let link_slot: Arc<Mutex<Option<Arc<dyn Link>>>> = Arc::new(Mutex::new(None));
    let (noise, me) = (m.noise_pub.clone(), core.keys().sign_pub.clone());
    let (on_close, closing, rt) = (
        Arc::clone(&gate),
        Arc::clone(&link_slot),
        tokio::runtime::Handle::current(),
    );
    let admitted = core.admit(Live {
        keep: Box::new(move |v: &View| {
            v.member_by_noise(&noise).is_some() && v.members.contains_key(&me)
        }),
        close: Box::new(move |why| {
            let code = gate_code(&why);
            // nothing more reaches the program or the member once this returns, and the session is told to close
            // (4401) before the transition that called this returns, as Go closes it before the abort
            on_close.close(End::Gate(why));
            if let Some(l) = closing.lock().unwrap_or_else(|e| e.into_inner()).take() {
                close_link_now(l, code, &rt);
            }
        }),
    });
    let _admitted = match admitted {
        Ok(k) => Admitted(Arc::clone(&core), k),
        Err(e) => {
            let why = match e {
                AdmitError::NotMember => CloseWhy::NotMember,
                AdmitError::FailClosed(r) => CloseWhy::FailClosed(r),
                AdmitError::Stopping => CloseWhy::Shutdown,
            };
            let _ = writer.write(&refused(&core, &m, &why)).await;
            return;
        }
    };
    let (relays, fallback) = match mode {
        Mode::Any => match &svc.relay_plan {
            Some(plan) => plan(&core),
            None => (core.config().relay_list(), Vec::new()),
        },
        Mode::Direct => (Vec::new(), Vec::new()),
        Mode::Primary => (vec![primary], Vec::new()),
    };
    let request = OpenRequest {
        node_id: m.node_id.clone(),
        noise_pub: m.noise_pub.clone(),
        target: Target::Service(req.name.clone()),
        direct: if mode == Mode::Primary {
            Vec::new()
        } else {
            direct_urls(&m, loopback)
        },
        relays,
        fallback,
    };
    let mut early = Vec::new();
    let mut stop = core.stop_signal();
    let opened = tokio::select! {
        biased;
        () = gate.closed() => None,
        _ = stop.stopped() => return,
        // the program left while the dial ran (or sent more than the node keeps): nobody takes the stream
        () = watch_early(&mut reader, &mut early) => return,
        r = opener.open_with_offline(request, mode == Mode::Any) => Some(r),
    };
    let opened = match opened {
        Some(Ok(o)) => o,
        None => {
            if let Some(End::Gate(why)) = gate.reason() {
                let _ = writer.write(&refused(&core, &m, &why)).await;
            }
            return;
        }
        Some(Err(f)) => {
            let r = DialReply::Failed {
                code: None,
                error: dial_error(&f, &m, &req.name),
            };
            let _ = writer.write(&r.line(true)).await;
            return;
        }
    };
    let link = Arc::clone(&opened.link);
    *link_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::clone(&link));
    if let Some(End::Gate(why)) = gate.reason() {
        // the gate closed while the session opened, before it could take the link
        link.close(gate_code(&why)).await;
        let _ = writer.write(&refused(&core, &m, &why)).await;
        return;
    }
    let ready = DialReply::Ready {
        node_id: m.node_id.clone(),
        noise_pub: m.noise_pub.clone(),
        path: path_line(&opened.used, &opened.winner),
    };
    if writer.write(&ready.line(true)).await.is_err() {
        link.close(close_code::NORMAL).await;
        return;
    }
    let (from_program, frames) = tokio::io::duplex(64 << 10);
    let _pump = AbortOnDrop(tokio::spawn(frame_pump(
        early,
        reader,
        frames,
        Arc::clone(&gate),
    )));
    // Every write to the program and every send to the member passes the gate, so nothing crosses once it closed,
    // even inside a poll of the splice that began before.
    let ended = {
        let to_member = GatedLink {
            inner: &*link,
            gate: &gate,
        };
        let to_program = Gated {
            inner: writer.inner(),
            gate: &*gate,
        };
        tokio::select! {
            biased;
            () = gate.closed() => None,
            _ = stop.stopped() => None,
            r = splice(&to_member, ReadOnly(from_program), to_program, true) => Some(r),
        }
    };
    let gated = gate.reason();
    if ended.is_none() || gated.is_some() {
        gate.close(End::Program);
        let code = match gate.reason() {
            Some(End::Gate(why)) => gate_code(&why),
            _ => close_code::OFFLINE,
        };
        link.close(code).await;
    }
}

/// Why a stream ends from outside the splice.
#[derive(Debug, Clone)]
enum End {
    /// The admission gate closed it (a revoke, the fail-closed state, shutdown).
    Gate(CloseWhy),
    /// The program broke the frame rules or dropped the stream.
    Program,
}

/// The session's close code when the gate ends a stream: 4401 when admission ended, 4404 on shutdown.
fn gate_code(why: &CloseWhy) -> u16 {
    match why {
        CloseWhy::NotMember | CloseWhy::FailClosed(_) => close_code::NOT_ADMITTED,
        CloseWhy::Shutdown => close_code::OFFLINE,
    }
}

/// The `refused` answer of a dial the gate did not admit (or stopped admitting).
fn refused(core: &Core, m: &Member, why: &CloseWhy) -> Vec<u8> {
    let error = match why {
        CloseWhy::NotMember if !self_member(core) => {
            "this node left the mesh or was revoked".to_owned()
        }
        CloseWhy::NotMember => format!("node {} is no longer a member", m.node_id),
        CloseWhy::FailClosed(r) => format!("this node failed closed: {r}"),
        CloseWhy::Shutdown => "the daemon is stopping".to_owned(),
    };
    DialReply::Refused { error }.line(true)
}

/// Ends the frame pump with the stream, whichever way the dial returns.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The frame pump's output as the splice's reader.
struct ReadOnly(DuplexStream);

impl AsyncRead for ReadOnly {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.0).poll_read(cx, buf)
    }
}
