//! Opt-in encrypted carrier for the Chrome bridge: a browser paired once with a six-character code reaches the
//! broker over any message transport, without a Native Messaging manifest.
//!
//! Safety invariants:
//! - Off until a person turns it on. Nothing reaches the broker before the browser proved a paired key.
//! - The code only feeds CPace (draft-irtf-cfrg-cpace-14, Ristretto255 with SHA-512) and is spent before any arithmetic,
//!   so a peer gets one guess and nothing to test offline. The CPace key is then the psk of Noise IKpsk2.
//! - A paired key belongs to one extension id and one `instanceId`, because the broker names a profile by the first eight
//!   characters of `instanceId`.
//! - Turning off and removing act on open sessions first and are the last to write the settings file.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use curve25519_dalek::scalar::Scalar;
use goat2_pen_proto::identity::{PenIdentity, fill_random};
use goat2_pen_proto::noise::MAX_PLAINTEXT;
use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, watch};
use zeroize::Zeroizing;

use super::auth::BridgeSecret;
use super::ipc::ensure_secure_run_dir;

mod cpace;
mod session;

use cpace::Cpace;

/// The WebSocket subprotocol, and the CPace channel identifier.
pub const PROTOCOL: &str = "goat2-chrome.1";
/// The largest message of the protocol: a full Noise record.
pub const MAX_MESSAGE_BYTES: usize = MAX_PLAINTEXT + 16;
/// From accepting a connection to its first frame for the broker.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long an unused code works.
pub const CODE_TTL: Duration = Duration::from_secs(180);
/// Pen's client list limit, so that every paired browser also fits a relay registration.
pub const MAX_BROWSERS: usize = 8;

const MAX_SESSIONS: usize = 16;
/// 32 characters without I, O, 0 and 1.
const CODE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Why a connection ended, as its WebSocket close code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Closed {
    Ended = 1000,
    Protocol = 4400,
    NotPaired = 4401,
    NoCode = 4403,
    Timeout = 4408,
    Removed = 4410,
    Version = 4426,
    Busy = 4429,
    BridgeDown = 4503,
}

/// What a transport sends for [WsBridge::serve].
#[derive(Debug)]
pub enum Outgoing {
    Message(Vec<u8>),
    Close(Closed),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedBrowser {
    pub id: String,
    pub extension_id: String,
    pub noise_pub: String,
    pub instance_id: String,
    pub paired_at_ms: u64,
}

/// What a person set, as [WsBridge::watch] shows it.
#[derive(Debug, Clone, Default)]
pub struct State {
    enabled: bool,
    /// Paired browsers may also come over Pen. Ends with `enabled`, so turning on never opens both.
    remote: bool,
    /// Counts removals and turn-offs. A grant that began before one of them is refused.
    epoch: u64,
    /// Counts turn-offs, each of which ends every session.
    run: u64,
    /// The same for sessions over Pen, which end with either switch.
    remote_run: u64,
    browsers: Vec<PairedBrowser>,
}

impl PairedBrowser {
    /// The same key in the same extension and profile.
    fn is(&self, other: &Self) -> bool {
        self.id == other.id
            && self.extension_id == other.extension_id
            && self.instance_id == other.instance_id
    }
}

impl State {
    /// The list id and Noise key of each browser that may come over Pen now.
    pub fn listed(&self) -> Vec<(String, String)> {
        let browsers = self.browsers.iter().filter(|_| self.remote);
        browsers
            .map(|b| (b.id.clone(), b.noise_pub.clone()))
            .collect()
    }

    /// Which time the carrier is on since the host started, or None while it is off.
    pub fn turn(&self) -> Option<u64> {
        self.enabled.then_some(self.run)
    }

    fn run(&self, relayed: bool) -> u64 {
        if relayed { self.remote_run } else { self.run }
    }

    fn admits(&self, run: u64, browser: &PairedBrowser, relayed: bool) -> bool {
        self.enabled
            && (self.remote || !relayed)
            && self.run(relayed) == run
            && self.browsers.iter().any(|b| b.is(browser))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    enabled: bool,
    #[serde(default)]
    remote: bool,
    host_key: String,
    browsers: Vec<PairedBrowser>,
}

pub struct WsBridge {
    data_dir: PathBuf,
    host_key: BridgeSecret,
    identity: PenIdentity,
    state: watch::Sender<State>,
    /// What a browser needs to come back over Pen, as the JSON it is sent, or why it cannot.
    route: watch::Sender<Result<String, String>>,
    /// Held for every write of the settings file.
    saving: Mutex<()>,
    code: Mutex<Option<(Zeroizing<String>, Instant)>>,
    /// For each browser that came over Pen, and None for this machine.
    failures: Mutex<HashMap<Option<String>, (Instant, u32)>>,
    sessions: Semaphore,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn settings_path(data_dir: &Path) -> PathBuf {
    data_dir.join("chrome-bridge").join("ws.json")
}

impl WsBridge {
    /// Reads the settings. A file that is shared, unreadable or invalid is an error and stays as it is.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let path = settings_path(data_dir);
        let saved = match std::fs::read(&path) {
            Ok(_) if !goat2_engine_api::private_fs::is_private(&path)? => {
                return Err(io::Error::other("the file can be read by other users"));
            }
            Ok(raw) => Some(serde_json::from_slice::<Saved>(&raw)?),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        let host_key = match &saved {
            Some(saved) => BridgeSecret::from_base64url(&saved.host_key),
            None => Ok(BridgeSecret::generate()),
        }
        .map_err(io::Error::other)?;
        let identity =
            PenIdentity::from_phone_noise_key(*host_key.as_bytes()).map_err(io::Error::other)?;
        let state = saved.map_or_else(State::default, |saved| State {
            enabled: saved.enabled,
            remote: saved.remote && saved.enabled,
            epoch: 0,
            run: 0,
            remote_run: 0,
            browsers: saved.browsers,
        });
        Ok(Self {
            data_dir: data_dir.to_owned(),
            host_key,
            identity,
            state: watch::Sender::new(state),
            route: watch::Sender::new(Err(String::new())),
            saving: Mutex::new(()),
            code: Mutex::new(None),
            failures: Mutex::default(),
            sessions: Semaphore::new(MAX_SESSIONS),
        })
    }

    pub fn enabled(&self) -> bool {
        self.state.borrow().enabled
    }

    pub fn browsers(&self) -> Vec<PairedBrowser> {
        self.state.borrow().browsers.clone()
    }

    pub fn watch(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }

    pub fn set_route(&self, route: Result<String, String>) {
        self.route
            .send_if_modified(|now| std::mem::replace(now, route.clone()) != route);
    }

    /// Whether browsers may come over Pen, and why they cannot now.
    pub fn remote(&self) -> (bool, Option<String>) {
        // One lock at a time: [Self::set_remote] takes them the other way round.
        let remote = self.state.borrow().remote;
        (remote, self.route.borrow().clone().err())
    }

    /// False while the carrier is off.
    pub fn set_remote(&self, remote: bool) -> io::Result<bool> {
        if !remote {
            let saved = self.restrict(|state| {
                state.remote = false;
                state.remote_run += 1;
            });
            // Tells the browsers that are here to forget the address.
            self.route.send_if_modified(|route| {
                let off = !self.state.borrow().remote;
                if off {
                    *route = Err(String::new());
                }
                off
            });
            return saved.map(|()| true);
        }
        let since = self.state.borrow().epoch;
        self.extend(since, |state| {
            state.remote = state.enabled;
            state.enabled
        })
    }

    pub fn set_enabled(&self, enabled: bool) -> io::Result<()> {
        if enabled {
            let since = self.state.borrow().epoch;
            return self
                .extend(since, |state| !std::mem::replace(&mut state.enabled, true))
                .map(drop);
        }
        let saved = self.restrict(|state| {
            state.enabled = false;
            state.remote = false;
            state.run += 1;
            state.remote_run += 1;
        });
        // After the state changed: a code made meanwhile saw the carrier on.
        *lock(&self.code) = None;
        saved
    }

    /// Forgets a browser and ends its sessions. False when it was not paired.
    pub fn remove(&self, id: &str) -> io::Result<bool> {
        let known = self.state.borrow().browsers.iter().any(|b| b.id == id);
        self.restrict(|state| state.browsers.retain(|b| b.id != id))?;
        Ok(known)
    }

    pub fn remove_all(&self) -> io::Result<()> {
        *lock(&self.code) = None;
        let saved = self.restrict(|state| state.browsers.clear());
        // And one that was made while the list was still there.
        *lock(&self.code) = None;
        saved
    }

    /// A new pairing code, in place of any earlier one. None while off or with [MAX_BROWSERS] paired.
    pub fn new_code(&self) -> Option<String> {
        let mut random = [0u8; 6];
        fill_random(&mut random).ok()?;
        let code: String = random
            .iter()
            .map(|b| char::from(CODE_ALPHABET[usize::from(b % 32)]))
            .collect();
        let mut armed = lock(&self.code);
        let state = self.state.borrow();
        if !state.enabled || state.browsers.len() >= MAX_BROWSERS {
            return None;
        }
        *armed = Some((Zeroizing::new(code.clone()), Instant::now()));
        Some(code)
    }

    /// Whether a code that still works waits for a browser.
    pub fn code_waits(&self) -> bool {
        let armed = lock(&self.code);
        armed
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() <= CODE_TTL)
    }

    /// Spends the code on one CPace run. `start` is the browser's session id (16 bytes) and share. Answers with this
    /// host's share and Noise key, and the psk that only a browser with the same code can also have.
    pub fn answer_pairing(
        &self,
        extension_id: &str,
        start: &[u8],
    ) -> Result<(Vec<u8>, Zeroizing<[u8; 32]>), Closed> {
        let (code, armed) = lock(&self.code).take().ok_or(Closed::NoCode)?;
        if armed.elapsed() > CODE_TTL {
            return Err(Closed::NoCode);
        }
        let (sid, ya) = start.split_at_checked(16).ok_or(Closed::Protocol)?;
        let mut wide = Zeroizing::new([0u8; 64]);
        fill_random(wide.as_mut()).map_err(|_| Closed::Protocol)?;
        let secret = Zeroizing::new(Scalar::from_bytes_mod_order_wide(&wide));
        let host_pub = self.identity.noise_pub();
        let input = Cpace {
            code: code.as_bytes(),
            channel: PROTOCOL.as_bytes(),
            sid,
            ada: extension_id.as_bytes(),
            adb: host_pub,
        };
        let (share, key) = cpace::respond(&input, &secret, ya).ok_or(Closed::Protocol)?;
        let mut psk = Zeroizing::new([0u8; 32]);
        psk.copy_from_slice(&key[..32]);
        Ok(([share, *host_pub].concat(), psk))
    }

    /// Takes access away in memory first. Its write waits for one in progress, so it is the later one on disk.
    fn restrict(&self, change: impl FnOnce(&mut State)) -> io::Result<()> {
        self.state.send_modify(|state| {
            state.epoch += 1;
            change(state);
        });
        let _saving = lock(&self.saving);
        let state = self.state.borrow().clone();
        self.save(&state)
    }

    /// Adds access: saved first, then applied. False when `change` refused, or when access was taken away after epoch
    /// `since`, also during the write. That removal then saves the state without this change.
    fn extend(&self, since: u64, change: impl Fn(&mut State) -> bool) -> io::Result<bool> {
        let change = |state: &mut State| state.epoch == since && change(state);
        let _saving = lock(&self.saving);
        let mut next = self.state.borrow().clone();
        if !change(&mut next) {
            return Ok(false);
        }
        self.save(&next)?;
        Ok(self.state.send_if_modified(change))
    }

    fn save(&self, state: &State) -> io::Result<()> {
        ensure_secure_run_dir(&self.data_dir.join("chrome-bridge")).map_err(io::Error::other)?;
        let saved = Saved {
            enabled: state.enabled,
            remote: state.remote,
            host_key: self.host_key.to_base64url(),
            browsers: state.browsers.clone(),
        };
        goat2_host_kit::durable_fs::write_json_atomic_private(
            &settings_path(&self.data_dir),
            &saved,
            false,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn browser(id: &str) -> PairedBrowser {
        PairedBrowser {
            id: id.into(),
            extension_id: "e".into(),
            noise_pub: "k".into(),
            instance_id: "i".into(),
            paired_at_ms: 1,
        }
    }

    #[test]
    fn it_starts_off_and_a_late_save_never_brings_a_removed_browser_back() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = WsBridge::open(dir.path()).unwrap();
        assert!(!bridge.enabled() && bridge.new_code().is_none());
        bridge.set_enabled(true).unwrap();
        assert!(bridge.new_code().is_some_and(|code| code.len() == 6));
        // A share that is no point still spends the code.
        for expected in [Closed::Protocol, Closed::NoCode] {
            assert_eq!(bridge.answer_pairing("e", &[0; 48]).unwrap_err(), expected);
        }
        bridge
            .extend(0, |state| {
                state.browsers.push(browser("old"));
                true
            })
            .unwrap();
        // A person removes a browser while a pairing that still lists it is being saved.
        let begun = std::cell::Cell::new(false);
        std::thread::scope(|threads| {
            let paired = bridge.extend(0, |state| {
                if !begun.replace(true) {
                    threads.spawn(|| bridge.remove("old").unwrap());
                    while !bridge.browsers().is_empty() {
                        std::thread::yield_now();
                    }
                }
                state.browsers.push(browser("new"));
                true
            });
            assert!(!paired.unwrap());
        });
        assert!(bridge.browsers().is_empty());
        let again = WsBridge::open(dir.path()).unwrap();
        assert!(again.enabled());
        assert!(again.browsers().is_empty());
        again.set_enabled(false).unwrap();
        assert!(!WsBridge::open(dir.path()).unwrap().enabled());

        let path = settings_path(dir.path());
        std::fs::write(&path, "{").unwrap();
        assert!(WsBridge::open(dir.path()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{");
    }
}
