//! The host's side of the check with six digits (goat2-pen-proto machine_check): one run at a time, limits, and the
//! digits for this computer's own window.
//!
//! A phone starts a run, so that nobody has to look for a button on the computer. A run needs an open window, because
//! the digits prove nothing when nobody can see them. What the person says is known to the phone only.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::MachineCheckReply;
use goat2_pen_proto::machine_check::{HostRun, MachineKeys};
use tokio::sync::broadcast;

pub const RUN_TTL: Duration = Duration::from_secs(2 * 60);
pub const LIMIT_WINDOW: Duration = Duration::from_secs(10 * 60);
pub const RUNS_PER_PHONE: usize = 3;
pub const RUNS_PER_HOST: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MachineCheckError {
    #[error("GOAT is not open on this computer, so nobody could see the digits")]
    NoWindow,
    #[error("another phone checks this computer right now")]
    Busy,
    #[error("too many checks; wait ten minutes or scan the code of this computer")]
    TooMany,
    #[error("this computer has no Pen identity yet")]
    NotAvailable,
    #[error("this check is over")]
    NotOpen,
    #[error("the check has an unknown format")]
    Malformed,
}

/// What the window shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownCode {
    pub run_id: String,
    pub phone_name: String,
    pub code: String,
    /// Unix milliseconds.
    pub expires_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineCheckEvent {
    Shown(ShownCode),
    Ended { run_id: String },
}

struct Open {
    run_id: String,
    phone: [u8; 32],
    phone_name: String,
    /// None once the phone sent its number.
    host: Option<HostRun>,
    shown: Option<ShownCode>,
    ends: Instant,
    expires_at: i64,
}

#[derive(Default)]
struct State {
    open: Option<Open>,
    /// Starts inside [LIMIT_WINDOW], by the phone's Noise key: a phone that pairs again keeps its key's count.
    starts: VecDeque<(Instant, [u8; 32])>,
}

type Keys = Box<dyn Fn() -> Option<MachineKeys> + Send + Sync>;

pub struct MachineChecks {
    keys: Keys,
    state: Mutex<State>,
    windows: Arc<AtomicUsize>,
    events: broadcast::Sender<MachineCheckEvent>,
}

/// One open window. Without any, no run starts.
pub struct Window {
    open: Arc<AtomicUsize>,
    pub events: broadcast::Receiver<MachineCheckEvent>,
}

impl Drop for Window {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Lets the paired phones check this machine. pen_home holds its identity.
pub fn serve(phones: &Arc<crate::phones::Phones>, pen_home: std::path::PathBuf) {
    // Weak, because the phones keep the checks.
    let of = Arc::downgrade(phones);
    phones.serve_machine_checks(MachineChecks::new(Box::new(move || {
        let phones = of.upgrade()?;
        let pen_home = pen_home.clone();
        crate::secret_intake::HostKeys { pen_home, phones }.machine_keys()
    })));
}

impl MachineChecks {
    /// `keys` is asked for each run, so a new identity is picked up.
    pub fn new(keys: Keys) -> Self {
        Self {
            keys,
            state: Mutex::default(),
            windows: Arc::default(),
            events: broadcast::channel(16).0,
        }
    }

    /// Only for a window that is proven to be on this computer.
    pub fn window(&self) -> Window {
        let events = self.events.subscribe();
        self.windows.fetch_add(1, Ordering::SeqCst);
        Window {
            open: self.windows.clone(),
            events,
        }
    }

    /// The digits a window shows that opened during a run.
    pub fn shown(&self) -> Option<ShownCode> {
        self.shown_at(Instant::now())
    }

    fn shown_at(&self, now: Instant) -> Option<ShownCode> {
        let mut state = self.lock();
        self.drop_ended(&mut state, now);
        state.open.as_ref().and_then(|open| open.shown.clone())
    }

    pub fn start(
        &self,
        phone_noise_pub: &str,
        phone_name: &str,
        now_ms: i64,
    ) -> Result<MachineCheckReply, MachineCheckError> {
        self.start_at(phone_noise_pub, phone_name, now_ms, Instant::now())
    }

    fn start_at(
        &self,
        phone_noise_pub: &str,
        phone_name: &str,
        now_ms: i64,
        now: Instant,
    ) -> Result<MachineCheckReply, MachineCheckError> {
        let phone = key(phone_noise_pub)?;
        let mut state = self.lock();
        self.drop_ended(&mut state, now);
        if self.windows.load(Ordering::SeqCst) == 0 {
            return Err(MachineCheckError::NoWindow);
        }
        if state.open.as_ref().is_some_and(|open| open.phone != phone) {
            return Err(MachineCheckError::Busy);
        }
        state
            .starts
            .retain(|(at, _)| now.saturating_duration_since(*at) < LIMIT_WINDOW);
        let own = state.starts.iter().filter(|(_, by)| *by == phone).count();
        if own >= RUNS_PER_PHONE || state.starts.len() >= RUNS_PER_HOST {
            return Err(MachineCheckError::TooMany);
        }
        let keys = (self.keys)().ok_or(MachineCheckError::NotAvailable)?;
        let run_id = uuid::Uuid::new_v4().simple().to_string();
        let (host, opening) =
            HostRun::start(&run_id, keys, phone).map_err(|_| MachineCheckError::NotAvailable)?;
        state.starts.push_back((now, phone));
        self.close(&mut state);
        let expires_at = now_ms.saturating_add(i64::try_from(RUN_TTL.as_millis()).unwrap_or(0));
        state.open = Some(Open {
            run_id: run_id.clone(),
            phone,
            phone_name: phone_name.to_owned(),
            host: Some(host),
            shown: None,
            ends: now + RUN_TTL,
            expires_at,
        });
        Ok(MachineCheckReply::Opened {
            run_id,
            host_sign_pub: URL_SAFE_NO_PAD.encode(opening.keys.sign_pub),
            host_noise_pub: URL_SAFE_NO_PAD.encode(opening.keys.noise_pub),
            commit: URL_SAFE_NO_PAD.encode(opening.commit),
            expires_at,
        })
    }

    /// Takes the phone's number, shows the digits here and gives the host's number out. A second number ends the run:
    /// with more than one try the digits could be searched.
    pub fn reveal(
        &self,
        phone_noise_pub: &str,
        run_id: &str,
        nonce: &str,
    ) -> Result<MachineCheckReply, MachineCheckError> {
        self.reveal_at(phone_noise_pub, run_id, nonce, Instant::now())
    }

    fn reveal_at(
        &self,
        phone_noise_pub: &str,
        run_id: &str,
        nonce: &str,
        now: Instant,
    ) -> Result<MachineCheckReply, MachineCheckError> {
        let phone = key(phone_noise_pub)?;
        let mut state = self.lock();
        self.drop_ended(&mut state, now);
        let open = state
            .open
            .as_mut()
            .filter(|open| open.run_id == run_id && open.phone == phone)
            .ok_or(MachineCheckError::NotOpen)?;
        let answer = open
            .host
            .take()
            .ok_or(MachineCheckError::NotOpen)
            .and_then(|host| {
                host.reveal(&key(nonce)?)
                    .map_err(|_| MachineCheckError::Malformed)
            });
        let (host_nonce, code) = match answer {
            Ok(answer) => answer,
            Err(error) => {
                self.close(&mut state);
                return Err(error);
            }
        };
        let shown = ShownCode {
            run_id: open.run_id.clone(),
            phone_name: open.phone_name.clone(),
            code,
            expires_at: open.expires_at,
        };
        open.shown = Some(shown.clone());
        let _ = self.events.send(MachineCheckEvent::Shown(shown));
        Ok(MachineCheckReply::Revealed {
            nonce: URL_SAFE_NO_PAD.encode(host_nonce),
        })
    }

    /// Ends a run for its phone, or for this computer's window (None). A run that is over already is fine.
    pub fn end(
        &self,
        phone_noise_pub: Option<&str>,
        run_id: &str,
    ) -> Result<MachineCheckReply, MachineCheckError> {
        let phone = phone_noise_pub.map(key).transpose()?;
        let mut state = self.lock();
        let own = state.open.as_ref().is_some_and(|open| {
            open.run_id == run_id && phone.is_none_or(|phone| phone == open.phone)
        });
        if own {
            self.close(&mut state);
        }
        Ok(MachineCheckReply::Ended)
    }

    fn drop_ended(&self, state: &mut State, now: Instant) {
        if state.open.as_ref().is_some_and(|open| open.ends <= now) {
            self.close(state);
        }
    }

    fn close(&self, state: &mut State) {
        if let Some(open) = state.open.take() {
            let run_id = open.run_id;
            let _ = self.events.send(MachineCheckEvent::Ended { run_id });
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn key(text: &str) -> Result<[u8; 32], MachineCheckError> {
    URL_SAFE_NO_PAD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(MachineCheckError::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_pen_proto::identity::PenIdentity;
    use goat2_pen_proto::machine_check::{Opening, PhoneRun};

    fn host() -> PenIdentity {
        PenIdentity::from_seeds([1; 32], [2; 32]).unwrap()
    }

    fn checks() -> MachineChecks {
        MachineChecks::new(Box::new(|| {
            Some(MachineKeys {
                sign_pub: *host().sign_pub(),
                noise_pub: *host().noise_pub(),
            })
        }))
    }

    fn phone(seed: u8) -> String {
        URL_SAFE_NO_PAD.encode([seed; 32])
    }

    fn run_id(reply: &MachineCheckReply) -> String {
        match reply {
            MachineCheckReply::Opened { run_id, .. } => run_id.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_window_shows_the_digits_the_phone_works_out() {
        let checks = checks();
        let mut window = checks.window();
        let opened = checks.start(&phone(9), "Phone", 1_000).unwrap();
        assert!(
            checks.shown().is_none(),
            "nothing before the phone's number"
        );
        assert!(window.events.try_recv().is_err());
        let MachineCheckReply::Opened {
            run_id,
            host_sign_pub,
            host_noise_pub,
            commit,
            expires_at,
        } = opened
        else {
            panic!()
        };
        assert_eq!(expires_at, 121_000);
        let opening = Opening {
            run_id: run_id.clone(),
            keys: MachineKeys {
                sign_pub: key(&host_sign_pub).unwrap(),
                noise_pub: key(&host_noise_pub).unwrap(),
            },
            commit: key(&commit).unwrap(),
        };
        let id = host();
        let run = PhoneRun::accept(opening, &id.node_id(), id.noise_pub(), [9; 32]).unwrap();
        let nonce = URL_SAFE_NO_PAD.encode(run.nonce());
        let MachineCheckReply::Revealed { nonce } =
            checks.reveal(&phone(9), &run_id, &nonce).unwrap()
        else {
            panic!()
        };
        let shown = checks.shown().unwrap();
        assert_eq!(run.reveal(&key(&nonce).unwrap()).unwrap(), shown.code);
        assert_eq!(
            window.events.try_recv().unwrap(),
            MachineCheckEvent::Shown(shown)
        );
        checks.end(None, &run_id).unwrap();
        assert_eq!(
            window.events.try_recv().unwrap(),
            MachineCheckEvent::Ended { run_id }
        );
        assert!(checks.shown().is_none());
    }

    #[test]
    fn the_checks_do_not_keep_the_phones_alive() {
        let phones = Arc::new(crate::phones::Phones::in_memory());
        serve(&phones, std::path::PathBuf::from("no-identity-here"));
        let _window = phones.machine_checks().unwrap().window();
        let refused = phones
            .machine_checks()
            .unwrap()
            .start(&phone(9), "Phone", 0);
        assert_eq!(refused, Err(MachineCheckError::NotAvailable));
        let left = Arc::downgrade(&phones);
        drop(phones);
        assert!(left.upgrade().is_none());
    }

    #[test]
    fn a_second_number_ends_the_run() {
        let checks = checks();
        let _window = checks.window();
        let id = run_id(&checks.start(&phone(9), "Phone", 0).unwrap());
        checks.reveal(&phone(9), &id, &phone(5)).unwrap();
        for nonce in [phone(6), phone(5)] {
            let again = checks.reveal(&phone(9), &id, &nonce);
            assert_eq!(again, Err(MachineCheckError::NotOpen));
        }
        assert!(checks.shown().is_none());
    }

    #[test]
    fn a_fourth_run_in_ten_minutes_is_refused() {
        let checks = checks();
        let _window = checks.window();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        for second in [0, 60, 120] {
            checks.start_at(&phone(9), "Phone", 0, at(second)).unwrap();
        }
        let refused = checks.start_at(&phone(9), "Phone", 0, at(599));
        assert_eq!(refused, Err(MachineCheckError::TooMany));
        // The first start left the window, the other two are still in it.
        checks.start_at(&phone(9), "Phone", 0, at(601)).unwrap();
        let refused = checks.start_at(&phone(9), "Phone", 0, at(602));
        assert_eq!(refused, Err(MachineCheckError::TooMany));
    }

    #[test]
    fn several_phones_share_a_limit_and_take_turns() {
        let checks = checks();
        let _window = checks.window();
        let start = Instant::now();
        let first = run_id(&checks.start_at(&phone(1), "One", 0, start).unwrap());
        let other = checks.start_at(&phone(2), "Two", 0, start);
        assert_eq!(other, Err(MachineCheckError::Busy));
        // Another phone can neither answer nor end the run.
        let stolen = checks.reveal_at(&phone(2), &first, &phone(5), start);
        assert_eq!(stolen, Err(MachineCheckError::NotOpen));
        checks.end(Some(&phone(2)), &first).unwrap();
        assert!(
            checks
                .reveal_at(&phone(1), &first, &phone(5), start)
                .is_ok()
        );
        checks.end(Some(&phone(1)), &first).unwrap();
        for seed in 2..=6 {
            let id = run_id(&checks.start_at(&phone(seed), "Next", 0, start).unwrap());
            checks.end(None, &id).unwrap();
        }
        let seventh = checks.start_at(&phone(7), "Seven", 0, start);
        assert_eq!(seventh, Err(MachineCheckError::TooMany));
    }

    #[test]
    fn a_run_needs_a_window_an_identity_and_time() {
        let checks = checks();
        let none = checks.start(&phone(9), "Phone", 0);
        assert_eq!(none, Err(MachineCheckError::NoWindow));
        drop(checks.window());
        let closed = checks.start(&phone(9), "Phone", 0);
        assert_eq!(closed, Err(MachineCheckError::NoWindow));

        let mut window = checks.window();
        let start = Instant::now();
        let id = run_id(&checks.start_at(&phone(9), "Phone", 0, start).unwrap());
        let late = checks.reveal_at(&phone(9), &id, &phone(5), start + RUN_TTL);
        assert_eq!(late, Err(MachineCheckError::NotOpen));
        let ended = MachineCheckEvent::Ended { run_id: id };
        assert_eq!(window.events.try_recv().unwrap(), ended);

        let unknown = MachineChecks::new(Box::new(|| None));
        let _window = unknown.window();
        let refused = unknown.start(&phone(9), "Phone", 0);
        assert_eq!(refused, Err(MachineCheckError::NotAvailable));
    }
}
