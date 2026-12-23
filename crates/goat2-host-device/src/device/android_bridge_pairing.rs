//! Pairing of Android companion phones: the codes a person issues here, and the proof a phone gives
//! with every connection.
//!
//! The token never crosses the socket. The phone proves it with an HMAC over a fresh nonce and this
//! host proves it back in the `101` answer, so neither another app on the phone nor another program
//! on this machine can take either side. Removing a pairing is the revoke: the next connection is
//! refused until a person issues a new code.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use super::DeviceError;

pub const ANDROID_BRIDGE_PATH: &str = "/android-bridge/v1";
pub const HEADER_DEVICE: &str = "x-goat-bridge-device";
pub const HEADER_NONCE: &str = "x-goat-bridge-nonce";
pub const HEADER_PROOF: &str = "x-goat-bridge-proof";

/// How long an unused code works.
const UNUSED_LIFETIME_MS: u64 = 10 * 60 * 1000;
const MAX_PAIRINGS: usize = 16;
/// Nonces remembered per pairing, across restarts.
const MAX_NONCES: usize = 4_096;

/// Prefix of a companion phone's device id. The rest is the pairing's id, chosen by this host.
const DEVICE_ID_PREFIX: &str = "bridge-";

/// Whether `device_id` is a companion phone's. adb serials and simulator ids never look like it.
pub(crate) fn is_android_bridge_id(device_id: &str) -> bool {
    device_id
        .strip_prefix(DEVICE_ID_PREFIX)
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// How a phone reached this host. A pairing keeps the first way it was used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AndroidBridgePeer {
    /// A connection to this host's own local server.
    Direct,
    /// A paired phone over Pen 2, which proved its key. `paired_at` changes when it is paired again.
    Phone {
        id: String,
        noise_pub: String,
        paired_at: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pairing {
    id: String,
    token: String,
    created_at_ms: u64,
    /// The app install that used the code first.
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    peer: Option<AndroidBridgePeer>,
    /// A person let agents control this phone.
    #[serde(default)]
    allow_control: bool,
    #[serde(default)]
    nonces: VecDeque<String>,
}

/// A code for the companion app. `uri` holds the token.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AndroidBridgeInvite {
    pub device_id: String,
    pub uri: String,
    pub expires_at_ms: u64,
}

/// What a phone sent with its connection request.
#[derive(Debug, Clone, Copy)]
pub struct UpgradeProof<'a> {
    pub device: &'a str,
    pub nonce: &'a str,
    pub proof: &'a str,
}

/// A connection that proved its pairing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedAndroidBridge {
    pub device_id: String,
    pub(crate) host_proof: String,
}

pub(crate) struct PairingStore {
    path: PathBuf,
    pairings: StdMutex<Vec<Pairing>>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

fn mac(token: &str, side: &str, device: &str, nonce: &str) -> Option<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).ok()?;
    mac.update(format!("{side}|{device}|{nonce}").as_bytes());
    Some(mac)
}

/// The proof one side sends: hex HMAC-SHA256(token, "<side>|<deviceId>|<nonce>").
pub(crate) fn proof(token: &str, side: &str, device: &str, nonce: &str) -> Option<String> {
    mac(token, side, device, nonce).map(|m| hex(&m.finalize().into_bytes()))
}

/// The address the app dials, ending in [ANDROID_BRIDGE_PATH]. Plain `ws` only to the same machine.
fn endpoint_url(endpoint: &str) -> Result<String, DeviceError> {
    let bad = || {
        DeviceError::invalid_input(
            "The address must be wss://, or ws:// to 127.0.0.1, without a user name or query.",
        )
    };
    let mut url = url::Url::parse(endpoint.trim()).map_err(|_| bad())?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    let scheme_ok = url.scheme() == "wss" || (url.scheme() == "ws" && local);
    if !scheme_ok
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(bad());
    }
    let base = url.path().trim_end_matches('/').to_owned();
    if !base.ends_with(ANDROID_BRIDGE_PATH) {
        url.set_path(&format!("{base}{ANDROID_BRIDGE_PATH}"));
    }
    Ok(url.into())
}

impl PairingStore {
    /// An unreadable file holds no pairing: every phone has to be paired again.
    pub(crate) fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("device").join("android-bridge-pairings.json");
        let pairings = match std::fs::read(&path) {
            Ok(raw) => serde_json::from_slice(&raw).unwrap_or_else(|_| {
                tracing::warn!("android bridge pairings could not be read; phones must pair again");
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self {
            path,
            pairings: StdMutex::new(pairings),
        }
    }

    fn all(&self) -> std::sync::MutexGuard<'_, Vec<Pairing>> {
        self.pairings.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Applies `change` only when it is saved.
    fn update<T>(
        &self,
        change: impl FnOnce(&mut Vec<Pairing>) -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        let mut current = self.all();
        let mut next = current.clone();
        let out = change(&mut next)?;
        let failed = || {
            DeviceError::operation_failed(
                "companion pairing",
                "settings_failed",
                "The companion phone pairings could not be saved.",
                true,
            )
        };
        let bytes = serde_json::to_vec(&next).map_err(|_| failed())?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|_| failed())?;
        }
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(&self.path, &bytes, 0o600)
            .map_err(|_| failed())?;
        *current = next;
        Ok(out)
    }

    pub(crate) fn issue(&self, endpoint: &str) -> Result<AndroidBridgeInvite, DeviceError> {
        let endpoint = endpoint_url(endpoint)?;
        let mut secret = [0u8; 32];
        let mut id = [0u8; 8];
        rand::rng().fill_bytes(&mut secret);
        rand::rng().fill_bytes(&mut id);
        let (id, token, now) = (hex(&id), URL_SAFE_NO_PAD.encode(secret), now_ms());
        let encoded: String = url::form_urlencoded::byte_serialize(endpoint.as_bytes()).collect();
        let invite = AndroidBridgeInvite {
            device_id: format!("{DEVICE_ID_PREFIX}{id}"),
            uri: format!("goat2-bridge://pair?v=1&endpoint={encoded}&token={token}"),
            expires_at_ms: now + UNUSED_LIFETIME_MS,
        };
        self.update(|pairings| {
            pairings.retain(|p| !expired(p, now));
            if pairings.len() >= MAX_PAIRINGS {
                return Err(DeviceError::operation_failed(
                    "companion pairing",
                    "too_many_pairings",
                    "Remove a companion phone before you add another.",
                    false,
                ));
            }
            pairings.push(Pairing {
                id,
                token,
                created_at_ms: now,
                device: None,
                peer: None,
                allow_control: false,
                nonces: VecDeque::new(),
            });
            Ok(())
        })?;
        Ok(invite)
    }

    /// Checks a connection request and records it before anything is answered. `None` for every
    /// refusal, so the phone learns nothing about which check failed.
    pub(crate) fn accept(
        &self,
        request: UpgradeProof<'_>,
        peer: &AndroidBridgePeer,
    ) -> Option<AcceptedAndroidBridge> {
        let UpgradeProof {
            device,
            nonce,
            proof: sent,
        } = request;
        let device_ok = (1..=128).contains(&device.len())
            && device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        let nonce_ok = URL_SAFE_NO_PAD.decode(nonce).is_ok_and(|n| n.len() == 32);
        let sent = unhex(sent)?;
        if !device_ok || !nonce_ok {
            return None;
        }
        let now = now_ms();
        let (id, token) = self
            .all()
            .iter()
            .filter(|p| !expired(p, now))
            .find(|p| {
                mac(&p.token, "device", device, nonce)
                    .is_some_and(|m| m.verify_slice(&sent).is_ok())
            })
            .map(|p| (p.id.clone(), p.token.clone()))?;
        let host_proof = proof(&token, "host", device, nonce)?;
        let accepted = self.update(|pairings| {
            let refused = || DeviceError::permission_denied("not_paired", "Not paired.");
            let at = pairings
                .iter()
                .position(|p| p.id == id)
                .ok_or_else(refused)?;
            let pairing = &mut pairings[at];
            if pairing.device.as_deref().is_some_and(|d| d != device)
                || pairing.nonces.iter().any(|n| n == nonce)
            {
                return Err(refused());
            }
            match &pairing.peer {
                None => pairing.peer = Some(peer.clone()),
                Some(known) if known == peer => {}
                Some(known) if same_phone_paired_again(known, peer) => {
                    // The old pairing ends here, with the control a person gave it.
                    pairings.remove(at);
                    return Ok(false);
                }
                Some(_) => return Err(refused()),
            }
            pairing.device = Some(device.to_owned());
            if pairing.nonces.len() >= MAX_NONCES {
                pairing.nonces.pop_front();
            }
            pairing.nonces.push_back(nonce.to_owned());
            Ok(true)
        });
        matches!(accepted, Ok(true)).then(|| AcceptedAndroidBridge {
            device_id: format!("{DEVICE_ID_PREFIX}{id}"),
            host_proof,
        })
    }

    /// Whether the pairing exists, and whether a person let agents control the phone.
    pub(crate) fn control(&self, device_id: &str) -> Option<bool> {
        self.all()
            .iter()
            .find(|p| is_id(p, device_id))
            .map(|p| p.allow_control)
    }

    /// Keeps a person's choice. Turning control off holds in memory even when it cannot be saved,
    /// and the error says so.
    pub(crate) fn set_control(&self, device_id: &str, allow: bool) -> Result<(), DeviceError> {
        let set = |pairings: &mut Vec<Pairing>| {
            pairings
                .iter_mut()
                .find(|p| is_id(p, device_id))
                .map(|p| p.allow_control = allow)
                .ok_or_else(|| DeviceError::not_found(super::LOCAL_DEVICE_HOST_ID, device_id))
        };
        let saved = self.update(set);
        if saved.is_err() && !allow {
            let _ = set(&mut self.all());
        }
        saved
    }

    /// Ends a pairing. When it cannot be saved it still ends in memory, and the error says so.
    pub(crate) fn remove(&self, device_id: &str) -> Result<bool, DeviceError> {
        let removed = self.update(|pairings| {
            let before = pairings.len();
            pairings.retain(|p| !is_id(p, device_id));
            Ok(pairings.len() != before)
        });
        if removed.is_err() {
            self.all().retain(|p| !is_id(p, device_id));
        }
        removed
    }
}

fn is_id(pairing: &Pairing, device_id: &str) -> bool {
    device_id.strip_prefix(DEVICE_ID_PREFIX) == Some(pairing.id.as_str())
}

fn expired(pairing: &Pairing, now: u64) -> bool {
    pairing.device.is_none() && now.saturating_sub(pairing.created_at_ms) >= UNUSED_LIFETIME_MS
}

/// The phone was removed from this host and paired again, or changed its key.
fn same_phone_paired_again(known: &AndroidBridgePeer, now: &AndroidBridgePeer) -> bool {
    use AndroidBridgePeer::Phone;
    match (known, now) {
        (
            Phone {
                id: a,
                noise_pub: ak,
                ..
            },
            Phone {
                id: b,
                noise_pub: bk,
                ..
            },
        ) => a == b || ak == bk,
        _ => false,
    }
}

#[cfg(test)]
#[path = "android_bridge_pairing_tests.rs"]
mod tests;
