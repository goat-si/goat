//! Control lock state and leases.

use super::*;

// ---------------------------------------------------------------------------
// Control lock table (monotonic control_epoch fencing)
// ---------------------------------------------------------------------------

/// Control lock state for a single registered device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLockState {
    pub device_id: String,
    pub allow_control: bool,
    pub paused: bool,
    pub owner: Option<String>,
    pub control_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

/// Active lease returned when control is claimed, renewed, or preempted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlLockLease {
    pub device_id: String,
    pub owner: String,
    pub control_epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
}

/// Structured fail-closed denial emitted by [`ControlLockTable`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ControlLockDenied {
    StaleControlEpoch {
        device_id: String,
        expected: u64,
        current: u64,
    },
    ReadOnly {
        device_id: String,
    },
    Paused {
        device_id: String,
    },
    AlreadyHeld {
        device_id: String,
    },
    OwnerMismatch {
        device_id: String,
    },
    DeviceNotFound {
        device_id: String,
    },
    InvalidOwner,
    InvalidTtl,
}

impl fmt::Display for ControlLockDenied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StaleControlEpoch {
                device_id,
                expected,
                current,
            } => write!(
                f,
                "stale control_epoch {expected} for device '{device_id}' (current is {current})"
            ),
            Self::ReadOnly { device_id } => {
                write!(
                    f,
                    "device '{device_id}' is read-only; explicit control claim required"
                )
            }
            Self::Paused { device_id } => write!(
                f,
                "device '{device_id}' is paused after human takeover or emergency stop"
            ),
            Self::AlreadyHeld { device_id } => write!(
                f,
                "device '{device_id}' control lock is already held by another owner"
            ),
            Self::OwnerMismatch { device_id } => {
                write!(f, "device '{device_id}' lease owner mismatch")
            }
            Self::DeviceNotFound { device_id } => {
                write!(f, "device '{device_id}' not found in control lock table")
            }
            Self::InvalidOwner => f.write_str("control owner must not be empty"),
            Self::InvalidTtl => f.write_str("control lease ttl_ms must be greater than 0"),
        }
    }
}

impl std::error::Error for ControlLockDenied {}

impl ControlLockDenied {
    /// Returns the stable machine-readable error code for receipts and RPC responses.
    pub const fn error_code(&self) -> &'static str {
        match self {
            Self::StaleControlEpoch { .. } => "stale_control_epoch",
            Self::ReadOnly { .. } => "control_locked",
            Self::Paused { .. } => "control_paused",
            Self::AlreadyHeld { .. } => "control_lock_denied",
            Self::OwnerMismatch { .. } => "control_lock_denied",
            Self::DeviceNotFound { .. } => "device_not_found",
            Self::InvalidOwner => "invalid_argument",
            Self::InvalidTtl => "invalid_argument",
        }
    }
}

impl From<ControlLockDenied> for PhoneError {
    fn from(denied: ControlLockDenied) -> Self {
        match denied {
            ControlLockDenied::StaleControlEpoch {
                expected, current, ..
            } => PhoneError::StaleControlEpoch { expected, current },
            ControlLockDenied::DeviceNotFound { device_id } => {
                PhoneError::DeviceNotFound(device_id)
            }
            ControlLockDenied::InvalidOwner => {
                PhoneError::InvalidArgument("control owner must not be empty".to_owned())
            }
            ControlLockDenied::InvalidTtl => PhoneError::InvalidArgument(
                "control lease ttl_ms must be greater than 0".to_owned(),
            ),
            other => PhoneError::ControlLocked(other.to_string()),
        }
    }
}

/// Monotonic `control_epoch` single-writer lock table enforcing default read-only access,
/// exclusive `claim` / `renew` / `release` / `preempt` leases, pause/resume, and `emergency_stop_all`.
#[derive(Debug, Default)]
pub struct ControlLockTable {
    locks: BTreeMap<String, ControlLockState>,
    expires_at: BTreeMap<String, Instant>,
}

impl ControlLockTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ensure_device(&mut self, device_id: &str) -> &ControlLockState {
        self.locks
            .entry(device_id.to_owned())
            .or_insert_with(|| ControlLockState {
                device_id: device_id.to_owned(),
                allow_control: false,
                paused: false,
                owner: None,
                control_epoch: 1,
                expires_at_ms: None,
            })
    }

    pub fn is_expired(&self, device_id: &str) -> bool {
        self.locks
            .get(device_id)
            .is_some_and(|state| state.allow_control)
            && self
                .expires_at
                .get(device_id)
                .is_some_and(|&deadline| Instant::now() >= deadline)
    }

    pub fn claim(
        &mut self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        self.claim_with_ttl(device_id, owner, None)
    }

    pub fn claim_with_ttl(
        &mut self,
        device_id: &str,
        owner: impl Into<String>,
        ttl_ms: Option<u64>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let owner = owner.into();
        if owner.trim().is_empty() {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let (deadline, expires_at_ms) = match ttl_ms {
            None => (None, None),
            Some(0) => return Err(ControlLockDenied::InvalidTtl),
            Some(ttl) => (
                Instant::now().checked_add(Duration::from_millis(ttl)),
                Some(now_epoch_ms().saturating_add(ttl)),
            ),
        };
        let is_expired = self.is_expired(device_id);
        let state = self
            .locks
            .entry(device_id.to_owned())
            .or_insert_with(|| ControlLockState {
                device_id: device_id.to_owned(),
                allow_control: false,
                paused: false,
                owner: None,
                control_epoch: 0,
                expires_at_ms: None,
            });
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !is_expired
            && state.allow_control
            && state
                .owner
                .as_deref()
                .is_some_and(|existing| existing != owner)
        {
            return Err(ControlLockDenied::AlreadyHeld {
                device_id: device_id.to_owned(),
            });
        }
        state.control_epoch += 1;
        state.allow_control = true;
        state.owner = Some(owner.clone());
        state.expires_at_ms = expires_at_ms;
        if let Some(d) = deadline {
            self.expires_at.insert(device_id.to_owned(), d);
        } else {
            self.expires_at.remove(device_id);
        }
        Ok(ControlLockLease {
            device_id: device_id.to_owned(),
            owner,
            control_epoch: state.control_epoch,
            expires_at_ms,
        })
    }

    pub fn renew(
        &mut self,
        device_id: &str,
        owner: &str,
        expected_epoch: u64,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        if owner.trim().is_empty() {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let expired = self.is_expired(device_id);
        let state = self
            .locks
            .get(device_id)
            .ok_or_else(|| ControlLockDenied::DeviceNotFound {
                device_id: device_id.to_owned(),
            })?;
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !state.allow_control || expired {
            return Err(ControlLockDenied::ReadOnly {
                device_id: device_id.to_owned(),
            });
        }
        if state.control_epoch != expected_epoch {
            return Err(ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected: expected_epoch,
                current: state.control_epoch,
            });
        }
        if state.owner.as_deref() != Some(owner) {
            return Err(ControlLockDenied::OwnerMismatch {
                device_id: device_id.to_owned(),
            });
        }
        Ok(ControlLockLease {
            device_id: device_id.to_owned(),
            owner: owner.to_owned(),
            control_epoch: state.control_epoch,
            expires_at_ms: state.expires_at_ms,
        })
    }

    pub fn release(
        &mut self,
        device_id: &str,
        owner: Option<&str>,
        expected_epoch: Option<u64>,
    ) -> Result<u64, ControlLockDenied> {
        let state =
            self.locks
                .get_mut(device_id)
                .ok_or_else(|| ControlLockDenied::DeviceNotFound {
                    device_id: device_id.to_owned(),
                })?;
        if let Some(expected) = expected_epoch
            && state.control_epoch != expected
        {
            return Err(ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected,
                current: state.control_epoch,
            });
        }
        if let Some(expected_owner) = owner
            && state.allow_control
            && state.owner.as_deref() != Some(expected_owner)
        {
            return Err(ControlLockDenied::OwnerMismatch {
                device_id: device_id.to_owned(),
            });
        }
        state.control_epoch += 1;
        state.allow_control = false;
        state.owner = None;
        state.expires_at_ms = None;
        let epoch = state.control_epoch;
        self.expires_at.remove(device_id);
        Ok(epoch)
    }

    pub fn preempt(
        &mut self,
        device_id: &str,
        new_owner: impl Into<String>,
    ) -> Result<ControlLockLease, ControlLockDenied> {
        let new_owner = new_owner.into();
        if new_owner.trim().is_empty() {
            return Err(ControlLockDenied::InvalidOwner);
        }
        let state = self
            .locks
            .entry(device_id.to_owned())
            .or_insert_with(|| ControlLockState {
                device_id: device_id.to_owned(),
                allow_control: false,
                paused: false,
                owner: None,
                control_epoch: 0,
                expires_at_ms: None,
            });
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        state.control_epoch += 1;
        state.allow_control = true;
        state.owner = Some(new_owner.clone());
        state.expires_at_ms = None;
        let epoch = state.control_epoch;
        self.expires_at.remove(device_id);
        Ok(ControlLockLease {
            device_id: device_id.to_owned(),
            owner: new_owner,
            control_epoch: epoch,
            expires_at_ms: None,
        })
    }

    pub fn grant_control(
        &mut self,
        device_id: &str,
        owner: impl Into<String>,
    ) -> Result<ControlLockLease, PhoneError> {
        self.preempt(device_id, owner).map_err(PhoneError::from)
    }

    pub fn revoke_control(&mut self, device_id: &str) -> Result<u64, PhoneError> {
        self.release(device_id, None, None)
            .map_err(PhoneError::from)
    }

    pub fn pause(&mut self, device_id: &str) -> Result<u64, PhoneError> {
        let state = self
            .locks
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        state.control_epoch += 1;
        state.allow_control = false;
        state.paused = true;
        state.owner = None;
        state.expires_at_ms = None;
        let epoch = state.control_epoch;
        self.expires_at.remove(device_id);
        Ok(epoch)
    }

    pub fn resume(&mut self, device_id: &str) -> Result<u64, PhoneError> {
        let state = self
            .locks
            .get_mut(device_id)
            .ok_or_else(|| PhoneError::DeviceNotFound(device_id.to_owned()))?;
        state.control_epoch += 1;
        state.paused = false;
        Ok(state.control_epoch)
    }

    pub fn emergency_stop_all(&mut self) -> usize {
        for state in self.locks.values_mut() {
            state.control_epoch += 1;
            state.allow_control = false;
            state.paused = true;
            state.owner = None;
            state.expires_at_ms = None;
        }
        self.expires_at.clear();
        self.locks.len()
    }

    pub fn validate_epoch_detailed(
        &self,
        device_id: &str,
        expected_epoch: u64,
    ) -> Result<(), ControlLockDenied> {
        let state = self
            .locks
            .get(device_id)
            .ok_or_else(|| ControlLockDenied::DeviceNotFound {
                device_id: device_id.to_owned(),
            })?;
        if state.paused {
            return Err(ControlLockDenied::Paused {
                device_id: device_id.to_owned(),
            });
        }
        if !state.allow_control || self.is_expired(device_id) {
            return Err(ControlLockDenied::ReadOnly {
                device_id: device_id.to_owned(),
            });
        }
        if state.control_epoch != expected_epoch {
            return Err(ControlLockDenied::StaleControlEpoch {
                device_id: device_id.to_owned(),
                expected: expected_epoch,
                current: state.control_epoch,
            });
        }
        Ok(())
    }

    pub fn validate_epoch(&self, device_id: &str, expected_epoch: u64) -> Result<(), PhoneError> {
        self.validate_epoch_detailed(device_id, expected_epoch)
            .map_err(PhoneError::from)
    }

    pub fn get(&self, device_id: &str) -> Option<&ControlLockState> {
        self.locks.get(device_id)
    }

    pub fn any_paused(&self) -> bool {
        self.locks.values().any(|state| state.paused)
    }

    pub fn device_ids(&self) -> Vec<String> {
        self.locks.keys().cloned().collect()
    }
}
