//! The sliding 60-second windows of webhook ingress. Gateways over one store share one set (the host's own routes, the
//! isolated listener and the relay each have a gateway), so a second route is no second budget.

use super::*;

/// Maximum distinct unauthenticated source IPs tracked simultaneously.
const MAX_TRACKED_UNAUTH_IPS: usize = 4096;
const RATE_LIMIT_WINDOW_MS: u64 = 60_000;
/// Refused requests written per webhook and window. More than the store keeps, so nothing readable is lost, while a
/// flood costs no more than this many small transactions.
const MAX_REJECTION_WRITES_PER_WINDOW: usize = 60;

/// The windows of every webhook and of every source address that failed to prove itself.
#[derive(Default)]
pub struct WebhookRateLimits {
    windows: Mutex<Windows>,
}

#[derive(Default)]
struct Windows {
    accepted: HashMap<String, VecDeque<u64>>,
    rejection_writes: HashMap<String, VecDeque<u64>>,
    unauth_ips: HashMap<String, VecDeque<u64>>,
}

/// One delivery's place in its webhook's budget. Dropped without [Self::keep], it is given back.
pub(super) struct RateSlot<'a> {
    limits: &'a WebhookRateLimits,
    webhook_id: &'a str,
    at_ms: u64,
    kept: bool,
}

impl RateSlot<'_> {
    pub(super) fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for RateSlot<'_> {
    fn drop(&mut self) {
        if self.kept {
            return;
        }
        let mut windows = self.limits.lock();
        if let Some(window) = windows.accepted.get_mut(self.webhook_id)
            && let Some(at) = window.iter().rposition(|at| *at == self.at_ms)
        {
            window.remove(at);
        }
    }
}

impl WebhookRateLimits {
    fn lock(&self) -> std::sync::MutexGuard<'_, Windows> {
        self.windows.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Take a place in a registered webhook's budget, or the seconds until one is free.
    pub(super) fn reserve<'a>(
        &'a self,
        webhook_id: &'a str,
        limit: usize,
        now_ms: u64,
    ) -> Result<RateSlot<'a>, u32> {
        let mut windows = self.lock();
        let window = windows.accepted.entry(webhook_id.to_owned()).or_default();
        take(window, limit, now_ms)?;
        Ok(RateSlot {
            limits: self,
            webhook_id,
            at_ms: now_ms,
            kept: false,
        })
    }

    /// Whether another refused request of a registered webhook may be written now.
    pub(super) fn may_write_rejection(&self, webhook_id: &str, now_ms: u64) -> bool {
        let mut windows = self.lock();
        let window = windows
            .rejection_writes
            .entry(webhook_id.to_owned())
            .or_default();
        take(window, MAX_REJECTION_WRITES_PER_WINDOW, now_ms).is_ok()
    }

    /// Forget a webhook that is no longer registered.
    pub(super) fn forget(&self, webhook_id: &str) {
        let mut windows = self.lock();
        windows.accepted.remove(webhook_id);
        windows.rejection_writes.remove(webhook_id);
    }

    /// Record a failure of ip, or return the seconds it has to wait once it had limit of them in the window.
    pub(super) fn record_unauth_failure(&self, ip: &str, limit: usize, now_ms: u64) -> Option<u32> {
        if limit == 0 {
            return None;
        }
        let mut windows = self.lock();
        let ips = &mut windows.unauth_ips;
        if !ips.contains_key(ip) && ips.len() >= MAX_TRACKED_UNAUTH_IPS {
            ips.retain(|_, window| {
                prune(window, now_ms);
                !window.is_empty()
            });
            if ips.len() >= MAX_TRACKED_UNAUTH_IPS
                && let Some(oldest_ip) = ips
                    .iter()
                    .min_by_key(|(_, w)| w.back().copied().unwrap_or(0))
                    .map(|(k, _)| k.clone())
            {
                ips.remove(&oldest_ip);
            }
        }
        take(ips.entry(ip.to_owned()).or_default(), limit, now_ms).err()
    }
}

fn take(window: &mut VecDeque<u64>, limit: usize, now_ms: u64) -> Result<(), u32> {
    prune(window, now_ms);
    if window.len() < limit {
        window.push_back(now_ms);
        return Ok(());
    }
    let oldest_ms = window.front().copied().unwrap_or(now_ms);
    Err(secs_until(
        oldest_ms.saturating_add(RATE_LIMIT_WINDOW_MS),
        now_ms,
    ))
}

/// Whole seconds until at_ms, at least one: what a Retry-After says.
pub(super) fn secs_until(at_ms: u64, now_ms: u64) -> u32 {
    at_ms
        .saturating_sub(now_ms)
        .div_ceil(1000)
        .clamp(1, u64::from(u32::MAX)) as u32
}

fn prune(window: &mut VecDeque<u64>, now_ms: u64) {
    while let Some(&oldest_ms) = window.front() {
        if now_ms.saturating_sub(oldest_ms) < RATE_LIMIT_WINDOW_MS {
            break;
        }
        window.pop_front();
    }
}
