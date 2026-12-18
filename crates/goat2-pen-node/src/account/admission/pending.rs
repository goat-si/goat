//! Pending account requests. Port of `pen/internal/daemon/pending.go:23-254,335-409` and
//! `pen/internal/daemon/shared.go:110-136`. Times are Unix milliseconds.
#![allow(dead_code)]

use goat2_pen_store::dirs::Home;
use goat2_pen_store::pending::{Pending, PendingBook as StoredBook};
use std::sync::Mutex;

const TTL: i64 = 24 * 60 * 60 * 1000;
const QR_WINDOW: i64 = 5 * 60 * 1000;
const QR_LIMIT: usize = 5;
const MAX_PENDING: usize = 32;
const QR_RATE_LIMITED: &str = "qr_rate_limited: too many QR challenges issued; try again shortly";

#[derive(Debug)]
struct State {
    book: StoredBook,
    qr_issued: Vec<i64>,
}

/// Serializes the Go book's in-memory state and file writes. No lock is held across an await.
#[derive(Debug)]
pub(crate) struct PendingBook {
    home: Home,
    state: Mutex<State>,
}

impl PendingBook {
    pub(crate) fn load(home: &Home) -> Result<Self, String> {
        Ok(Self {
            home: home.clone(),
            state: Mutex::new(State {
                book: home.load_pending().map_err(|e| e.to_string())?,
                qr_issued: Vec::new(),
            }),
        })
    }

    fn prune(state: &mut State, now: i64) {
        if let Some(list) = &mut state.book.list {
            list.retain(|p| now.saturating_sub(p.at) < TTL);
        }
        state.book.denied.retain(|(_, until)| now < *until);
    }

    fn rate_limit(state: &mut State, now: i64) -> Result<(), String> {
        state
            .qr_issued
            .retain(|ts| *ts > now.saturating_sub(QR_WINDOW));
        if state.qr_issued.len() >= QR_LIMIT {
            return Err(QR_RATE_LIMITED.into());
        }
        state.qr_issued.push(now);
        Ok(())
    }

    fn save(&self, state: &State) -> Result<(), String> {
        self.home
            .save_pending(&state.book)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn add(&self, p: Pending, now: i64, limit_qr: bool) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        Self::prune(&mut state, now);
        if limit_qr {
            Self::rate_limit(&mut state, now)?;
        }
        let list = state.book.list.get_or_insert_with(Vec::new);
        list.retain(|x| x.sign_pub != p.sign_pub);
        list.push(p);
        list.sort_by_key(|x| x.at);
        if list.len() > MAX_PENDING {
            list.drain(..list.len() - MAX_PENDING);
        }
        self.save(&state)
    }

    pub(crate) fn all(&self, now: i64) -> Vec<Pending> {
        let mut state = self.state.lock().unwrap();
        Self::prune(&mut state, now);
        state.book.list.clone().unwrap_or_default()
    }

    pub(crate) fn is_denied(&self, key: &str, now: i64) -> bool {
        self.state
            .lock()
            .unwrap()
            .book
            .denied
            .iter()
            .any(|(k, until)| k == key && now < *until)
    }

    pub(crate) fn deny_key(&self, key: &str, now: i64) -> Result<(), String> {
        if key.is_empty() {
            return Ok(());
        }
        let mut state = self.state.lock().unwrap();
        Self::prune(&mut state, now);
        set_denied(&mut state.book, key, now);
        self.save(&state)
    }

    pub(crate) fn remove(&self, p: &Pending, deny: bool, now: i64) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if let Some(list) = &mut state.book.list {
            list.retain(|x| x.sign_pub != p.sign_pub);
        }
        if deny {
            set_denied(&mut state.book, &p.sign_pub, now);
        }
        self.save(&state)
    }

    pub(crate) fn clear_all(&self) -> Result<usize, String> {
        let mut state = self.state.lock().unwrap();
        let n = state.book.list.as_ref().map_or(0, Vec::len);
        if n == 0 && state.book.denied.is_empty() {
            return Ok(0);
        }
        state.book.list = None;
        state.book.denied.clear();
        self.save(&state)?;
        Ok(n)
    }

    pub(crate) fn clear_qr_challenges(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let mut changed = false;
        for p in state.book.list.iter_mut().flatten() {
            if !p.qr_challenge.is_empty() || !p.verify_code.is_empty() || !p.qr_used {
                p.qr_challenge.clear();
                p.verify_code.clear();
                p.qr_expires_at = 0;
                p.qr_used = true;
                changed = true;
            }
        }
        if changed {
            self.save(&state)?;
        }
        Ok(())
    }
}

fn set_denied(book: &mut StoredBook, key: &str, now: i64) {
    book.denied.retain(|(k, _)| k != key);
    book.denied.push((key.to_owned(), now.saturating_add(TTL)));
    book.denied
        .sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
}

/// `clampQRTTL` (`pending.go:101-112`), in milliseconds.
pub(crate) fn clamp_qr_ttl(ttl: i64) -> i64 {
    if ttl <= 0 {
        90_000
    } else {
        ttl.clamp(60_000, 120_000)
    }
}

/// `sanitizeDeviceOS` (`pending.go:132-143`).
pub(crate) fn sanitize_device_os(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_.".contains(*c))
        .take(32)
        .collect()
}

/// `NormalizeFingerprint` (`shared.go:112-114`).
pub(crate) fn normalize_fingerprint(s: &str) -> String {
    s.trim().replace(' ', "").to_uppercase()
}

/// `MatchPending` (`shared.go:118-136`).
pub(crate) fn match_pending(list: &[Pending], arg: &str) -> Result<Pending, String> {
    let want = normalize_fingerprint(arg);
    let hits: Vec<_> = list
        .iter()
        .filter(|p| {
            let fp = normalize_fingerprint(&p.fingerprint);
            (want.len() == fp.len() && want == fp) || (want.len() == 8 && fp.starts_with(&want))
        })
        .collect();
    match hits.len() {
        1 => Ok(hits[0].clone()),
        n if n > 1 => Err(format!(
            "{n} pending requests match {arg:?}; give the full fingerprint"
        )),
        _ if want.len() != 8 && want.len() != 40 => {
            Err("give the request id (8 characters) or the full fingerprint (40)".into())
        }
        _ => Err(format!("no pending request matches {arg:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_pen_proto::wire::ChannelTag;

    #[test]
    fn expiry_denial_cap_and_qr_limit() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Release, dir.path(), None).unwrap();
        let book = PendingBook::load(&home).unwrap();
        for i in 0..35 {
            book.add(
                Pending {
                    sign_pub: i.to_string(),
                    at: i,
                    ..Default::default()
                },
                100,
                false,
            )
            .unwrap();
        }
        assert_eq!(book.all(100).len(), 32);
        assert_eq!(book.all(100)[0].at, 3);
        book.deny_key("key", 100).unwrap();
        assert!(book.is_denied("key", 100 + TTL - 1));
        assert!(!book.is_denied("key", 100 + TTL));
        for i in 0..5 {
            book.add(
                Pending {
                    sign_pub: i.to_string(),
                    ..Default::default()
                },
                200,
                true,
            )
            .unwrap();
        }
        assert_eq!(
            book.add(Pending::default(), 200, true).unwrap_err(),
            QR_RATE_LIMITED
        );
        book.add(Pending::default(), 200 + QR_WINDOW, true).unwrap();
        assert!(book.all(TTL + 201).is_empty());
    }

    #[test]
    fn matching_and_sanitizing() {
        let p = Pending {
            fingerprint: "abcd ef01 2345".into(),
            ..Default::default()
        };
        assert_eq!(
            match_pending(std::slice::from_ref(&p), " ABCD EF01 ").unwrap(),
            p
        );
        assert!(
            match_pending(&[p.clone(), p], "abcdef01")
                .unwrap_err()
                .contains("2 pending requests")
        );
        assert_eq!(sanitize_device_os("  iOS 17/Pro  "), "ios17pro");
        assert_eq!(
            (clamp_qr_ttl(0), clamp_qr_ttl(1), clamp_qr_ttl(200_000)),
            (90_000, 60_000, 120_000)
        );
    }
}
