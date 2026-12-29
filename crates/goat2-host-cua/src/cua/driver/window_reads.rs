//! Two optional ways a driver may answer the host faster: a second socket for control calls, and pictures
//! through a shared frame file.
//!
//! The daemon names the ones it has in `capabilities` of its metadata answer (`0.79.2-goat.8` and
//! `0.87.0-goat.1` advertise `two_lane/1` and `shm_ring_8mib/1` when available; earlier releases
//! such as `0.79.2-goat.7` leave the field out). This is the contract a driver must keep to turn
//! one on:
//!
//! - `two_lane/1`: the daemon also listens at its endpoint with `.ctl` added and speaks the same protocol there.
//!   It answers there without waiting for a read on the first socket. The host sends the calls of
//!   [CONTROL_TOOLS] to it. It uses the first socket for such a call only when no connection to the
//!   second was made, so a call is never sent twice.
//! - `shm_ring_8mib/1`: before it answers metadata, the daemon has written the frame file live_frames/shm_ring.rs
//!   describes into its state folder. For `frame_transport: "shm"` it may leave the picture there and
//!   answer `shm_frame: {slot, generation, len, mime_type}` in place of the image. The host copies the picture
//!   out and checks it. At the first one it cannot use it makes the read again over the socket and
//!   stays there for as long as that daemon runs.
//!
//! Each can only be turned off by its environment variable. The caller gets the ordinary answer in every
//! case, so the privacy checks that follow see what they always saw. Tree differences are another matter
//! (tree_diff.rs).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine as _;
use serde_json::{Value, json};

use super::envelope::{EnvelopeReply, SizedImage, image_size};
use crate::cua::live_frames::shm_ring::{FrameRef, ShmRing};

pub(super) const TWO_LANE: &str = "two_lane/1";
pub(super) const SHM_RING: &str = "shm_ring_8mib/1";
const TWO_LANE_ENV: &str = "CUA_DRIVER_TWO_LANE";
const SHM_ENV: &str = "CUA_DRIVER_SHM_FRAMES";
/// Calls that must not wait behind a large read.
const CONTROL_TOOLS: &[&str] = &[
    "wait_for_window_settle",
    "move_cursor",
    "hover",
    "set_agent_cursor",
    "set_agent_cursor_enabled",
    "set_agent_cursor_motion",
    "set_agent_cursor_theme",
    "set_agent_cursor_badge",
];

fn switched_on(name: &str) -> bool {
    !std::env::var(name).is_ok_and(|v| v.trim() == "0")
}

pub(super) fn is_control_tool(tool: &str) -> bool {
    CONTROL_TOOLS.contains(&tool)
}

/// The control endpoint beside the verified data endpoint. The driver cannot name another one.
pub(super) fn control_endpoint(endpoint: &str) -> String {
    format!("{endpoint}.ctl")
}

/// What one daemon advertised, and the state its optional answers need.
pub(super) struct WindowReads {
    pub(super) two_lane: bool,
    shm: AtomicBool,
    ring: Mutex<Option<ShmRing>>,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl WindowReads {
    pub(super) fn new(advertised: &[String], state_dir: &std::path::Path) -> Self {
        let has = |name: &str| advertised.iter().any(|a| a == name);
        let ring = (has(SHM_RING) && switched_on(SHM_ENV))
            .then(|| ShmRing::open(state_dir))
            .and_then(|opened| {
                opened
                    .inspect_err(|e| tracing::warn!(target: "goat2_host::cua", "{e}; pictures use the socket"))
                    .ok()
            });
        Self {
            two_lane: has(TWO_LANE) && switched_on(TWO_LANE_ENV),
            shm: AtomicBool::new(ring.is_some()),
            ring: Mutex::new(ring),
        }
    }

    pub(super) fn shm(&self) -> bool {
        self.shm.load(Ordering::Acquire)
    }

    /// The request that lets the picture come through the frame file, or None to send it as it is.
    pub(super) fn ask(&self, args: &Value) -> Option<Value> {
        let mut asked = args.as_object()?.clone();
        if !self.shm() || asked.get("include_screenshot") != Some(&Value::Bool(true)) {
            return None;
        }
        asked.insert("frame_transport".into(), json!("shm"));
        Some(Value::Object(asked))
    }

    /// The ordinary answer an optional one stands for, or None when it cannot be trusted and the read
    /// must be made again in the ordinary way.
    pub(super) fn expand(&self, mut reply: EnvelopeReply) -> Option<EnvelopeReply> {
        let state = reply
            .envelope
            .get_mut("result")
            .and_then(|r| r.get_mut("structuredContent"))
            .and_then(Value::as_object_mut);
        let Some(state) = state else {
            return Some(reply);
        };
        let frame = state.remove("shm_frame");
        if let Some(frame) = frame {
            let mime_type = frame.get("mime_type")?.as_str()?.to_owned();
            let read = serde_json::from_value::<FrameRef>(frame)
                .ok()
                .and_then(|frame| lock(&self.ring).as_ref()?.read(frame).ok());
            let Some((picture, (width, height))) =
                read.and_then(|p| image_size(&p).map(|s| (p, s)))
            else {
                self.shm.store(false, Ordering::Release);
                tracing::warn!(target: "goat2_host::cua", "a shared frame was unusable; pictures use the socket");
                return None;
            };
            reply.images.push(SizedImage {
                mime_type,
                data_base64: base64::engine::general_purpose::STANDARD.encode(picture),
                width,
                height,
            });
        }
        Some(reply)
    }
}

#[cfg(test)]
#[path = "window_reads_tests.rs"]
mod tests;
