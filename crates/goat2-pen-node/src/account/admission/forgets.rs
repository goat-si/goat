//! Registry forgets (`forgets.json`): the machines this mesh revoked that the login service must stop offering, sent
//! until the service answers each, with the ones it refused (403) shown in `ls`.
//!
//! The book's mutex orders its memory before the state folder's lock; it is never held across an await.
//!
//! Owner: lane P2-G (account), part `admission`. Ports `pen/internal/daemon/forgets.go:16-221` (`forgetBook`,
//! `answered`, `forgetLoop`, `retryAfter`); the file format is `goat2_pen_store::forgets`'s.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_store::dirs::Home;
use goat2_pen_store::forgets::{FORGETS_FILE, Forgets, PendingForget};
use tokio::sync::Notify;

use super::super::Account;
use crate::runtime::bus::StopSignal;

/// The forget book (Go's `forgetBook`).
pub(crate) struct ForgetBook {
    home: Home,
    state: Mutex<Forgets>,
    /// Wakes the sender (Go's `kick`, a channel of one).
    pub(crate) kick: Notify,
}

impl std::fmt::Debug for ForgetBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ForgetBook")
            .field("queued", &self.lock().list.len())
            .finish_non_exhaustive()
    }
}

impl ForgetBook {
    /// `loadForgets`.
    pub(crate) fn load(home: &Home) -> Result<Self, String> {
        Ok(ForgetBook {
            home: home.clone(),
            state: Mutex::new(home.load_forgets().map_err(|e| e.to_string())?),
            kick: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Forgets> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, st: &Forgets) -> Result<(), String> {
        self.home.save_forgets(st).map_err(|e| e.to_string())
    }

    /// `add`: queues `fs` (duplicates kept: a forget may follow a vouch while an identical one is in flight) and wakes
    /// the sender, whether or not the save worked.
    pub(crate) fn add(&self, fs: &[PendingForget]) -> Result<(), String> {
        let res = {
            let mut st = self.lock();
            st.list.extend_from_slice(fs);
            self.save(&st)
        };
        self.kick.notify_one();
        res
    }

    /// `pending`.
    pub(crate) fn pending(&self) -> Vec<PendingForget> {
        self.lock().list.clone()
    }

    /// `done`: one copy of `f` goes, with its refused notice.
    pub(crate) fn done(&self, f: &PendingForget) -> Result<(), String> {
        let mut st = self.lock();
        if let Some(i) = st.list.iter().position(|x| x == f) {
            st.list.remove(i);
        }
        st.refused.retain(|x| x != f);
        self.save(&st)
    }

    /// `markRefused`: whether the service's last answer to `f` was 403.
    pub(crate) fn mark_refused(&self, f: &PendingForget, refused: bool) -> Result<(), String> {
        let mut st = self.lock();
        if st.refused.contains(f) == refused {
            return Ok(());
        }
        if refused {
            st.refused.push(f.clone());
        } else {
            st.refused.retain(|x| x != f);
        }
        self.save(&st)
    }

    /// `refusedList`: the queue (duplicates kept) filtered by the refused notices.
    pub(crate) fn refused_list(&self) -> Vec<PendingForget> {
        let st = self.lock();
        st.list
            .iter()
            .filter(|f| st.refused.contains(f))
            .cloned()
            .collect()
    }

    /// `clearAll`: every queued forget and notice goes; how many were queued.
    #[allow(
        dead_code,
        reason = "the joiner's account deletion calls it once connected"
    )]
    pub(crate) fn clear_all(&self) -> Result<usize, String> {
        let mut st = self.lock();
        let n = st.list.len();
        if n == 0 && st.refused.is_empty() {
            return Ok(0);
        }
        st.list.clear();
        st.refused.clear();
        self.save(&st)?;
        Ok(n)
    }
}

/// How a registry forget failed (Go's `*login.HTTPError` or any other error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForgetError {
    /// The service answered something but 200 (the local part's client makes it).
    #[allow(
        dead_code,
        reason = "the local part's login client answers it once connected"
    )]
    Http { status: u16, body: String },
    /// No answer (network, timeout, a part not connected yet).
    Other(String),
}

impl std::fmt::Display for ForgetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ForgetError::Http { status, body } => {
                write!(f, "login service answered {status}: {}", body.trim())
            }
            ForgetError::Other(e) => f.write_str(e),
        }
    }
}

/// `answered`: a final reply, success or a refusal that can never succeed (400 malformed, 404 gone, 409 conflict).
/// Everything else is retried: 400 "stale" (a later ts can pass), 401, 403, 429, 5xx and network errors.
pub(crate) fn answered(res: &Result<(), ForgetError>) -> bool {
    match res {
        Ok(()) => true,
        Err(ForgetError::Http { status: 400, body }) => !body.contains("\"stale\""),
        Err(ForgetError::Http {
            status: 404 | 409, ..
        }) => true,
        Err(_) => false,
    }
}

/// The login service's `Forget` as the forget loop calls it (port; production is [`SeamForget`], tests inject theirs).
pub(crate) trait LoginForget: Send + Sync {
    /// `login.New(login_url).Forget(ctx, id, node_id, now)`, signed by `acct`'s identity.
    fn forget<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        node_id: &'a str,
        now_ms: i64,
    ) -> BoxFuture<'a, Result<(), ForgetError>>;
}

/// The forget of the local part's login client, through [`super::seams::login_forget`].
pub(crate) struct SeamForget;

impl LoginForget for SeamForget {
    fn forget<'a>(
        &'a self,
        acct: &'a Account,
        login_url: &'a str,
        node_id: &'a str,
        now_ms: i64,
    ) -> BoxFuture<'a, Result<(), ForgetError>> {
        Box::pin(super::seams::login_forget(acct, login_url, node_id, now_ms))
    }
}

/// The bound on one forget request (Go's 30 s context).
const FORGET_TIMEOUT: Duration = Duration::from_secs(30);

/// `forgetLoop`: sends the queued forgets until the service answers each, backing off from the first retry to the
/// longest (30 s to 1 h by default); a new forget wakes it at once.
pub(crate) async fn forget_loop(acct: Arc<Account>, mut stop: StopSignal) {
    let opts = &acct.opts.admission;
    let book = &acct.admission.forgets;
    let forgetter: Arc<dyn LoginForget> =
        opts.forget.clone().unwrap_or_else(|| Arc::new(SeamForget));
    let mut wait = opts.forget_first_retry;
    loop {
        let mut left = 0usize;
        for f in book.pending() {
            let call = tokio::time::timeout(
                FORGET_TIMEOUT,
                forgetter.forget(&acct, &f.login_url, &f.node_id, acct.core.now_ms()),
            );
            let res = tokio::select! {
                r = call => r.unwrap_or_else(|_| Err(ForgetError::Other("context deadline exceeded".into()))),
                _ = stop.stopped() => return,
            };
            let last = answered(&res);
            let refused = matches!(res, Err(ForgetError::Http { status: 403, .. }));
            // A failed save keeps the change in memory; after a restart the forget is sent again, which the service
            // answers the same way.
            if let Err(e) = book.mark_refused(&f, refused) {
                acct.core.log(&format!(
                    "login forget {}: saving {FORGETS_FILE}: {e}",
                    f.node_id
                ));
            }
            if last {
                if let Err(e) = &res {
                    acct.core.log(&format!("login forget {}: {e}", f.node_id));
                }
                if let Err(e) = book.done(&f) {
                    acct.core.log(&format!(
                        "login forget {}: saving {FORGETS_FILE}: {e}",
                        f.node_id
                    ));
                }
            }
            acct.refresh_ls_extras();
            if let Some(cb) = &opts.on_forget {
                cb(&f.node_id, res.as_ref().err(), !last);
            }
            if last {
                continue;
            }
            if let Err(e) = &res {
                acct.core
                    .log(&format!("login forget {}: {e}; retrying", f.node_id));
            }
            left += 1;
        }
        let retry: Option<BoxFuture<'static, ()>> = if left > 0 {
            let r = retry_after(opts, wait);
            wait = (wait * 2).min(opts.forget_max_retry);
            Some(r)
        } else {
            wait = opts.forget_first_retry;
            None
        };
        tokio::select! {
            _ = stop.stopped() => return,
            () = book.kick.notified() => {}
            () = async { match retry { Some(r) => r.await, None => std::future::pending().await } } => {}
        }
    }
}

/// `retryAfter`: the test hook, else a plain sleep.
fn retry_after(opts: &super::Options, t: Duration) -> BoxFuture<'static, ()> {
    match &opts.retry_after {
        Some(f) => f(t),
        None => Box::pin(tokio::time::sleep(t)),
    }
}
