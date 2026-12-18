//! Persisted device-code start fence. Port of `pen/internal/daemon/login_flight.go:25-165, 239-269`.
//! The mutex serializes fence changes and disk writes; it is never held across an await.

use std::collections::HashMap;
use std::sync::Mutex;

use goat2_pen_store::dirs::Home;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FILE: &str = "login-starts.json";
const CAP: usize = 64;
pub(super) const FORGOTTEN: &str = "login cancelled by sign-out or account deletion";

#[derive(Default)]
struct State {
    fence: u64,
    started: HashMap<[u8; 32], i64>,
}

#[derive(Default, Serialize, Deserialize)]
struct Wire {
    #[serde(default)]
    codes: Vec<Entry>,
}
#[derive(Serialize, Deserialize)]
struct Entry {
    #[serde(default)]
    key: String,
    #[serde(rename = "expiresAtMs", default)]
    expires_at: i64,
}

/// The durable half of the login flight fence. Flight cancellation must also be wired by the integrator.
pub(super) struct Starts {
    home: Home,
    state: Mutex<State>,
}

impl std::fmt::Debug for Starts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Starts").finish_non_exhaustive()
    }
}

fn key(code: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"goat2-pen-login-start\0");
    h.update(code.as_bytes());
    h.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

fn decode(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut result = [0; 32];
    for (i, pair) in s.as_bytes().chunks_exact(2).enumerate() {
        result[i] =
            (pair[0] as char).to_digit(16)? as u8 * 16 + (pair[1] as char).to_digit(16)? as u8;
    }
    Some(result)
}

impl Starts {
    pub(super) fn load(home: Home, now_ms: i64) -> Self {
        let mut state = State::default();
        match home.read_bytes(FILE) {
            Ok(Some(bytes)) => match serde_json::from_slice::<Wire>(&bytes) {
                Ok(wire) => {
                    for entry in wire.codes {
                        if let Some(k) = decode(&entry.key)
                            && entry.expires_at > now_ms
                            && state.started.len() < CAP
                        {
                            state.started.insert(k, entry.expires_at);
                        }
                    }
                }
                Err(e) => tracing::warn!(
                    "{FILE} unreadable, sign-ins started before this restart cannot finish: {e}"
                ),
            },
            Ok(None) => (),
            Err(e) => tracing::warn!(
                "{FILE} unreadable, sign-ins started before this restart cannot finish: {e}"
            ),
        }
        Self {
            home,
            state: Mutex::new(state),
        }
    }

    fn persist(&self, state: &State) -> Result<(), String> {
        let mut codes: Vec<_> = state
            .started
            .iter()
            .map(|(k, at)| Entry {
                key: hex(k),
                expires_at: *at,
            })
            .collect();
        codes.sort_unstable_by_key(|e| e.expires_at);
        let mut bytes = serde_json::to_vec_pretty(&Wire { codes }).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        self.home
            .write_atomic(FILE, &bytes, 0o600)
            .map_err(|e| e.to_string())
    }

    pub(super) fn fence_now(&self) -> u64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).fence
    }

    pub(super) fn note_start(
        &self,
        code: &str,
        fence: u64,
        expires_ms: i64,
        now_ms: i64,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.fence != fence {
            return Err(FORGOTTEN.into());
        }
        state.started.retain(|_, at| *at > now_ms);
        while state.started.len() >= CAP {
            let first = *state.started.iter().min_by_key(|(_, at)| *at).unwrap().0;
            state.started.remove(&first);
        }
        state.started.insert(key(code), expires_ms);
        self.persist(&state)
    }

    pub(super) fn contains(&self, code: &str, now_ms: i64) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .started
            .get(&key(code))
            .is_some_and(|at| *at > now_ms)
    }

    pub(super) fn forget_starts(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.fence = state.fence.wrapping_add(1);
        state.started.clear();
        if let Err(write_error) = self.persist(&state) {
            match std::fs::remove_file(self.home.path(FILE)) {
                Ok(()) => (),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(format!("{FILE}: {write_error}\n{e}")),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_pen_store::ChannelTag;

    #[test]
    fn durable_starts_and_fence_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Dev, dir.path(), None).unwrap();
        let starts = Starts::load(home.clone(), 100);
        let fence = starts.fence_now();
        starts.note_start("secret-code", fence, 200, 100).unwrap();
        let bytes = std::fs::read(home.path(FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("secret-code"));
        assert!(Starts::load(home.clone(), 199).contains("secret-code", 199));
        assert!(!Starts::load(home.clone(), 200).contains("secret-code", 200));
        starts.forget_starts().unwrap();
        assert_eq!(
            starts.note_start("late", fence, 300, 100).unwrap_err(),
            FORGOTTEN
        );
        assert!(!Starts::load(home, 100).contains("secret-code", 100));
    }

    #[test]
    fn earliest_expiry_is_evicted_at_cap() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Dev, dir.path(), None).unwrap();
        let starts = Starts::load(home, 0);
        for i in 0..=CAP {
            starts
                .note_start(&i.to_string(), 0, 100 + i as i64, 0)
                .unwrap();
        }
        assert!(!starts.contains("0", 0));
        assert!(starts.contains(&CAP.to_string(), 0));
    }

    #[test]
    fn corrupt_file_does_not_authorize_a_code() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Dev, dir.path(), None).unwrap();
        std::fs::write(home.path(FILE), b"{invalid").unwrap();
        assert!(!Starts::load(home, 0).contains("secret", 0));
    }
}
