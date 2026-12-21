//! Wire-level route parsing, `client_ws.zstd/1` decoding, and `PenOpenOptions` validation.

use std::time::Duration;

use goat2_mobile_transport::pen::client::{
    InboundBinaryOutcome, InboundBinaryProcessor, PenDialOptions, ZstdGrantMode,
};
use goat2_mobile_transport::pen::identity::{PenIdentity, decode_b64url};
use goat2_mobile_transport::pen::pathrace::DirectAddrCache;
use zeroize::Zeroizing;

use super::{
    DEFAULT_OPEN_TIMEOUT_MS, MAX_OPEN_TIMEOUT_MS, MIN_OPEN_TIMEOUT_MS, PenOpenOptions,
    PenTransportConfig, PenTransportError,
};

fn percent_decode_route_path(ws_path: &str) -> Option<Vec<u8>> {
    let path = ws_path.split(['?', '#']).next().unwrap_or_default();
    let mut decoded = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            decoded.push(b);
            continue;
        }
        let hex = |c: Option<u8>| c.and_then(|c| (c as char).to_digit(16));
        match (hex(bytes.next()), hex(bytes.next())) {
            (Some(h), Some(l)) => decoded.push((h * 16 + l) as u8),
            _ => return None,
        }
    }
    Some(decoded)
}

/// Whether `ws_path` is a speech route, read as Go reads it (`socket.go:335-352`: the request path, percent-decoded,
/// without its query or fragment): only there may the app send raw PCM16, and inbound binary passes to the app.
pub fn is_speech_route(ws_path: &str) -> bool {
    let Some(decoded) = percent_decode_route_path(ws_path) else {
        return false;
    };
    decoded.starts_with(b"/ws/speech/")
}

/// Whether `ws_path` is a strict Live Voice v2 route (`/ws/speech/live/v2/<session_id>`),
/// rejecting query/fragment, percent escapes, path traversal, or invalid session identifiers.
pub fn is_live_voice_v2_route(ws_path: &str) -> bool {
    if ws_path.contains('?') || ws_path.contains('#') || ws_path.contains('%') {
        return false;
    }
    let Some(session_id) = ws_path.strip_prefix("/ws/speech/live/v2/") else {
        return false;
    };
    !session_id.is_empty()
        && session_id.len() <= 128
        && session_id != "."
        && session_id != ".."
        && session_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Whether `ws_path` is a strict `/ws/device-stream` route (exact `/ws/device-stream` or
/// `/ws/device-stream/<segment>...`, rejecting percent escapes, empty segments, traversal,
/// backslashes, whitespace, and ASCII/Unicode control characters in the path).
pub fn is_device_stream_route(ws_path: &str) -> bool {
    let raw_path = ws_path.split(['?', '#']).next().unwrap_or_default();
    if raw_path.is_empty()
        || raw_path.contains('%')
        || raw_path.contains("//")
        || raw_path.contains('\\')
        || raw_path
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    if raw_path == "/ws/device-stream" {
        return true;
    }
    let Some(rest) = raw_path.strip_prefix("/ws/device-stream/") else {
        return false;
    };
    if rest.is_empty() || rest.ends_with('/') {
        return false;
    }
    rest.split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

/// The production `client_ws.zstd/1` decoder of Rust Pen sockets ([crate::zstd_bridge::decode_z1]): a granted `Z1`
/// frame reaches the app as its JSON text; a bad one closes the socket with the host's code (1002, 1003, 1007, 1009).
/// Without a grant on the socket the transport refuses every `Z1` frame (1003) before this runs.
pub struct Z1Processor;

impl InboundBinaryProcessor for Z1Processor {
    fn supports_zstd(&self) -> bool {
        true
    }

    fn process(
        &self,
        _socket_id: &str,
        mode: ZstdGrantMode,
        payload: &[u8],
    ) -> InboundBinaryOutcome {
        use crate::zstd_bridge::{BridgeError, ClientWsZstdMode, decode_z1};
        let mode = match mode {
            ZstdGrantMode::Off => ClientWsZstdMode::Off,
            ZstdGrantMode::Raw => ClientWsZstdMode::Raw,
            ZstdGrantMode::Dict => ClientWsZstdMode::Dict,
        };
        match decode_z1(payload, mode) {
            Ok(text) => InboundBinaryOutcome::DecodedText(text),
            Err(BridgeError::Refused { close_code, reason }) => {
                InboundBinaryOutcome::Reject { close_code, reason }
            }
        }
    }
}

pub(super) fn parse_open_options(
    options: &PenOpenOptions,
    local_noise_key_b64: &str,
    local_sign_key_b64: &str,
    config: &PenTransportConfig,
    direct_cache: &DirectAddrCache,
    cache_owned_elsewhere: bool,
) -> Result<(PenDialOptions, PenIdentity), PenTransportError> {
    if options.socket_id.is_empty() || options.socket_id.len() > 128 {
        return Err(PenTransportError::InvalidArgument {
            reason: "socket_id must be 1..=128 bytes".into(),
        });
    }
    if options.node_id.is_empty() || options.node_id.len() > 128 {
        return Err(PenTransportError::InvalidArgument {
            reason: "node_id must be 1..=128 bytes".into(),
        });
    }
    if !options.ws_path.starts_with('/') || options.ws_path.starts_with("//") {
        return Err(PenTransportError::InvalidArgument {
            reason: "ws_path must start with single '/'".into(),
        });
    }
    let remote_pub_vec = decode_b64url(&options.remote_noise_pub_b64).map_err(|_| {
        PenTransportError::InvalidArgument {
            reason: "invalid remote_noise_pub_b64".into(),
        }
    })?;
    let remote_noise_pub: [u8; 32] =
        remote_pub_vec
            .try_into()
            .map_err(|_| PenTransportError::InvalidArgument {
                reason: "remote_noise_pub_b64 must decode to 32 bytes".into(),
            })?;
    // Shared routes are read on the blocking pool. A cache-only dial that
    // finds none closes asynchronously with "relay: no relays".
    if !cache_owned_elsewhere
        && options.relays.is_empty()
        && options.direct.is_empty()
        && direct_cache
            .hints(&options.node_id, remote_noise_pub)
            .0
            .is_empty()
    {
        return Err(PenTransportError::InvalidArgument {
            reason: "at least one relay or direct address is required".into(),
        });
    }

    let local_noise_vec = Zeroizing::new(decode_b64url(local_noise_key_b64).map_err(|_| {
        PenTransportError::InvalidArgument {
            reason: "invalid local_noise_key_b64".into(),
        }
    })?);
    if local_noise_vec.len() != 32 {
        return Err(PenTransportError::InvalidArgument {
            reason: "local_noise_key_b64 must decode to 32 bytes".into(),
        });
    }
    let mut local_noise_priv = Zeroizing::new([0u8; 32]);
    local_noise_priv.copy_from_slice(&local_noise_vec);

    let identity = if local_sign_key_b64.is_empty() {
        PenIdentity::from_phone_noise_key(*local_noise_priv).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid local noise key".into(),
            }
        })?
    } else {
        let local_sign_vec = Zeroizing::new(decode_b64url(local_sign_key_b64).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid local_sign_key_b64".into(),
            }
        })?);
        if local_sign_vec.len() != 32 {
            return Err(PenTransportError::InvalidArgument {
                reason: "local_sign_key_b64 must decode to 32 bytes".into(),
            });
        }
        let mut local_sign_seed = Zeroizing::new([0u8; 32]);
        local_sign_seed.copy_from_slice(&local_sign_vec);

        PenIdentity::from_seeds(*local_sign_seed, *local_noise_priv).map_err(|_| {
            PenTransportError::InvalidArgument {
                reason: "invalid local identity keys".into(),
            }
        })?
    };

    let timeout_ms = if options.timeout_ms == 0 {
        DEFAULT_OPEN_TIMEOUT_MS
    } else {
        options
            .timeout_ms
            .clamp(MIN_OPEN_TIMEOUT_MS, MAX_OPEN_TIMEOUT_MS)
    };

    let dial_opts = PenDialOptions {
        channel: config.channel.into(),
        node_id: options.node_id.clone(),
        remote_noise_pub,
        relays: options.relays.clone(),
        direct: options.direct.clone(),
        service: options.service.clone(),
        ws_path: options.ws_path.clone(),
        pq_mode: config.pq_mode.into(),
        offer_rekey: true,
        ask_refusal: true,
        timeout: Duration::from_millis(timeout_ms),
        allow_loopback_direct: config.allow_loopback_direct,
        enforce_relay_allowlist: config.enforce_relay_allowlist,
        fallback_relays: options.fallback_relays.clone(),
    };
    Ok((dial_opts, identity))
}
