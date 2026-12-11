//! Single-leader lease coordination (`telegram.conn/<id>`) and monotonic fencing tokens.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use goat2_control::state::{Command, Response};

use crate::slack::lease::{InMemoryControlLeaseBackend, LeaseError, SlackLeaseBackend};

/// Default TTL (ms) for a Telegram single-leader connection lease.
pub const DEFAULT_TELEGRAM_LEASE_TTL_MS: u64 = 15_000;

/// Canonical single-leader lease key for a Telegram connection.
pub fn telegram_connection_lease_key(connection_id: &str) -> String {
    format!("telegram.conn/{connection_id}")
}

/// Snapshot of a `telegram.conn/<id>` lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TelegramLeaseState {
    pub connection_id: String,
    pub lease_key: String,
    pub holder_machine_id: Option<String>,
    pub lease_seq: u64,
    pub expires_at_ms: Option<u64>,
    pub active: bool,
}

/// Coordinates single-leader `telegram.conn/<id>` leases and monotonic fencing tokens.
pub struct TelegramLeaseCoordinator {
    backend: Arc<dyn SlackLeaseBackend>,
    default_ttl_ms: u64,
    highest_seen_fence: Mutex<BTreeMap<String, u64>>,
}

impl TelegramLeaseCoordinator {
    pub fn new(backend: Arc<dyn SlackLeaseBackend>) -> Self {
        Self {
            backend,
            default_ttl_ms: DEFAULT_TELEGRAM_LEASE_TTL_MS,
            highest_seen_fence: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn in_memory() -> Self {
        Self::new(Arc::new(InMemoryControlLeaseBackend::new()))
    }

    pub fn acquire(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<TelegramLeaseState, LeaseError> {
        let key = telegram_connection_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseAcquire {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                ttl_ms: self.default_ttl_ms,
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Ok(TelegramLeaseState {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                })
            }
            Response::LeaseHeld {
                holder,
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Err(LeaseError::HeldByOther {
                    holder,
                    current_fence: fence,
                    expires_at_ms,
                })
            }
            other => Err(LeaseError::Backend(format!(
                "unexpected LeaseAcquire response: {other:?}"
            ))),
        }
    }

    pub fn renew(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<TelegramLeaseState, LeaseError> {
        if let Some(highest) = self.highest_fence(connection_id)
            && lease_seq < highest
        {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: Some(highest),
            });
        }
        let key = telegram_connection_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRenew {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
                ttl_ms: self.default_ttl_ms,
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Ok(TelegramLeaseState {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                })
            }
            Response::StaleFence { current } => {
                if let Some(c) = current {
                    self.record_highest(connection_id, c);
                }
                Err(LeaseError::StaleFence {
                    expected: lease_seq,
                    current: current.or_else(|| self.highest_fence(connection_id)),
                })
            }
            other => Err(LeaseError::Backend(format!(
                "unexpected LeaseRenew response: {other:?}"
            ))),
        }
    }

    pub fn release(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), LeaseError> {
        let key = telegram_connection_lease_key(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRelease {
                key,
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
            },
        )?;
        match resp {
            Response::LeaseReleased => {
                self.record_highest(connection_id, lease_seq);
                Ok(())
            }
            Response::StaleFence { current } => {
                if let Some(c) = current {
                    self.record_highest(connection_id, c);
                }
                Err(LeaseError::StaleFence {
                    expected: lease_seq,
                    current,
                })
            }
            other => Err(LeaseError::Backend(format!(
                "unexpected LeaseRelease response: {other:?}"
            ))),
        }
    }

    pub fn verify_fence(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), LeaseError> {
        if lease_seq == 0 {
            return Err(LeaseError::StaleFence {
                expected: 0,
                current: self.highest_fence(connection_id),
            });
        }
        if let Some(highest) = self.highest_fence(connection_id)
            && lease_seq < highest
        {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: Some(highest),
            });
        }
        let key = telegram_connection_lease_key(connection_id);
        let Some(lease) = self.backend.current_lease(&key)? else {
            return Err(match self.highest_fence(connection_id) {
                Some(h) => LeaseError::StaleFence {
                    expected: lease_seq,
                    current: Some(h),
                },
                None => LeaseError::NotHeld,
            });
        };
        self.record_highest(connection_id, lease.fence);
        if lease.fence != lease_seq {
            return Err(LeaseError::StaleFence {
                expected: lease_seq,
                current: Some(lease.fence),
            });
        }
        if lease.holder != holder_machine_id {
            return Err(LeaseError::WrongHolder {
                expected: holder_machine_id.to_owned(),
                actual: lease.holder,
            });
        }
        let effective_now = self.backend.clock_ms()?.max(now_ms);
        if effective_now >= lease.expires_at_ms {
            return Err(LeaseError::Expired {
                lease_seq,
                expires_at_ms: lease.expires_at_ms,
                now_ms: effective_now,
            });
        }
        Ok(())
    }

    pub fn highest_fence(&self, connection_id: &str) -> Option<u64> {
        self.highest_seen_fence
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(connection_id)
            .copied()
    }

    fn record_highest(&self, connection_id: &str, fence: u64) {
        let mut map = self
            .highest_seen_fence
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(connection_id.to_owned()).or_insert(0);
        if fence > *entry {
            *entry = fence;
        }
    }
}
