//! Cross-platform macOS Keychain write coordinator with bounded exponential backoff, jitter cap,
//! atomic add-to-update fallback on `errSecDuplicateItem` (`-25299`), and fail-closed propagation
//! for permanent OS errors.
//!
//! Concurrent agent spawns or parallel token refreshes targeting the same Keychain item can race
//! on item creation and receive `errSecDuplicateItem` (`-25299`), or race against a concurrent
//! delete during update fallback (`errSecItemNotFound`, `-25300`). This module provides a pure,
//! deterministic, secret-free coordinator testable on every OS.

use std::future::Future;
use std::time::Duration;

use rand::Rng as _;

/// Standard Apple Security framework `OSStatus` success code.
pub const ERR_SEC_SUCCESS: i32 = 0;
/// `errSecUnimplemented`: function or operation not implemented.
pub const ERR_SEC_UNIMPLEMENTED: i32 = -4;
/// `errSecIO`: transient I/O error.
pub const ERR_SEC_IO: i32 = -36;
/// `errSecParam`: one or more parameters passed to a function were not valid.
pub const ERR_SEC_PARAM: i32 = -50;
/// `errSecAllocate`: failed to allocate memory.
pub const ERR_SEC_ALLOCATE: i32 = -108;
/// `errSecUserCanceled`: user canceled the operation.
pub const ERR_SEC_USER_CANCELED: i32 = -128;
/// `errSecNotAvailable`: no keychain is available.
pub const ERR_SEC_NOT_AVAILABLE: i32 = -25291;
/// `errSecAuthFailed`: authorization/authentication failed.
pub const ERR_SEC_AUTH_FAILED: i32 = -25293;
/// `errSecNoSuchKeychain`: the specified keychain does not exist.
pub const ERR_SEC_NO_SUCH_KEYCHAIN: i32 = -25294;
/// `errSecDuplicateItem`: the item already exists in the keychain.
pub const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
/// `errSecItemNotFound`: the specified item could not be found in the keychain.
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
/// `errSecInteractionNotAllowed`: user interaction is not allowed (e.g. locked/headless keychain).
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

/// Hard upper bound on retry attempts so misconfigured callers cannot spin indefinitely.
pub const MAX_ATTEMPTS_CAP: u32 = 16;
/// Hard upper bound on per-attempt exponential backoff delay.
pub const MAX_DELAY_CAP: Duration = Duration::from_secs(5);
/// Hard upper bound on per-attempt jitter.
pub const MAX_JITTER_CAP: Duration = Duration::from_secs(1);

const MIN_BASE_DELAY: Duration = Duration::from_millis(1);

/// Phase of a Keychain write attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainWritePhase {
    Add,
    Update,
}

/// How a Keychain write ultimately succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainWriteResolution {
    /// Initial or retried `add_item` succeeded directly.
    Added,
    /// `add_item` hit `errSecDuplicateItem` (`-25299`) and `update_item` updated it atomically.
    UpdatedOnDuplicate,
}

/// Summary of a completed Keychain write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeychainWriteOutcome {
    pub resolution: KeychainWriteResolution,
    pub attempts: u32,
    pub total_backoff: Duration,
}

/// Classification of a Keychain `OSStatus` in the context of a specific write phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeychainStatusClass {
    /// `errSecDuplicateItem` (`-25299`) during `Add`: immediately fall back to `Update`.
    DuplicateItem,
    /// Retryable contention (`errSecIO` in either phase; `errSecItemNotFound` or
    /// `errSecDuplicateItem` during `Update` fallback).
    RetryableContention,
    /// Non-retryable permanent error: fail closed immediately with zero retries.
    Permanent(PermanentKeychainErrorKind),
}

/// Stable low-cardinality category for permanent Keychain failures. Never carries secret text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermanentKeychainErrorKind {
    AuthFailed,
    InteractionNotAllowed,
    UserCanceled,
    NoSuchKeychain,
    InvalidParam,
    Unavailable,
    Other,
}

/// Fixed-message structured error returned when a Keychain write fails. Never echoes secret bytes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeychainWriteError {
    #[error("keychain write permanently failed during {phase:?} (OSStatus {os_status}, {kind:?})")]
    Permanent {
        phase: KeychainWritePhase,
        os_status: i32,
        kind: PermanentKeychainErrorKind,
    },
    #[error(
        "keychain write exhausted {attempts} attempts during {last_phase:?} (last OSStatus {last_os_status})"
    )]
    RetryExhausted {
        attempts: u32,
        last_phase: KeychainWritePhase,
        last_os_status: i32,
        total_backoff: Duration,
    },
}

/// Bounded exponential backoff and jitter configuration for Keychain writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeychainBackoffConfig {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
    pub max_jitter: Duration,
}

impl Default for KeychainBackoffConfig {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            base_delay: Duration::from_millis(25),
            max_delay: Duration::from_millis(500),
            max_jitter: Duration::from_millis(25),
        }
    }
}

impl KeychainBackoffConfig {
    /// Construct a bounded backoff configuration, clamping all parameters to safe limits.
    #[must_use]
    pub fn new(
        max_attempts: u32,
        base_delay: Duration,
        max_delay: Duration,
        max_jitter: Duration,
    ) -> Self {
        let clamped_base = base_delay.clamp(MIN_BASE_DELAY, MAX_DELAY_CAP);
        let clamped_max = max_delay.clamp(clamped_base, MAX_DELAY_CAP);
        let clamped_jitter = max_jitter.min(MAX_JITTER_CAP);
        Self {
            max_attempts: max_attempts.clamp(1, MAX_ATTEMPTS_CAP),
            base_delay: clamped_base,
            max_delay: clamped_max,
            max_jitter: clamped_jitter,
        }
    }

    fn normalized(self) -> Self {
        Self::new(
            self.max_attempts,
            self.base_delay,
            self.max_delay,
            self.max_jitter,
        )
    }

    fn next_delay(
        self,
        attempt: u32,
        jitter_sample: impl FnOnce(u32, Duration) -> Duration,
    ) -> Duration {
        let shift = attempt.saturating_sub(1).min(30);
        let multiplier = 1u32 << shift;
        let exp = self
            .base_delay
            .saturating_mul(multiplier)
            .min(self.max_delay);
        let jitter = if self.max_jitter.is_zero() {
            Duration::ZERO
        } else {
            jitter_sample(attempt, self.max_jitter).min(self.max_jitter)
        };
        exp.saturating_add(jitter)
    }
}

/// Backend operations for writing a single Keychain item.
pub trait KeychainWriteBackend {
    /// Attempt to add a new Keychain item, returning `Err(os_status)` on failure.
    fn add_item(&mut self) -> Result<(), i32>;
    /// Attempt to update an existing Keychain item in place, returning `Err(os_status)` on failure.
    fn update_item(&mut self) -> Result<(), i32>;
}

/// Returns `true` when `os_status` is `errSecDuplicateItem` (`-25299`).
#[must_use]
pub fn is_duplicate_item_error(os_status: i32) -> bool {
    os_status == ERR_SEC_DUPLICATE_ITEM
}

/// Classify a permanent non-retryable `OSStatus` code.
#[must_use]
pub fn classify_permanent_os_status(os_status: i32) -> PermanentKeychainErrorKind {
    match os_status {
        ERR_SEC_AUTH_FAILED => PermanentKeychainErrorKind::AuthFailed,
        ERR_SEC_INTERACTION_NOT_ALLOWED => PermanentKeychainErrorKind::InteractionNotAllowed,
        ERR_SEC_USER_CANCELED => PermanentKeychainErrorKind::UserCanceled,
        ERR_SEC_NO_SUCH_KEYCHAIN => PermanentKeychainErrorKind::NoSuchKeychain,
        ERR_SEC_PARAM => PermanentKeychainErrorKind::InvalidParam,
        ERR_SEC_UNIMPLEMENTED | ERR_SEC_NOT_AVAILABLE => PermanentKeychainErrorKind::Unavailable,
        _ => PermanentKeychainErrorKind::Other,
    }
}

/// Classify `os_status` in the context of `phase`.
///
/// Notably, `ERR_SEC_ITEM_NOT_FOUND` (`-25300`) is retryable **only** in the [`KeychainWritePhase::Update`]
/// phase (when a concurrent deleter removed the item between `Add` returning `-25299` and `Update`
/// executing). In [`KeychainWritePhase::Add`], `-25300` and `Err(0)` fail closed immediately.
#[must_use]
pub fn classify_os_status(phase: KeychainWritePhase, os_status: i32) -> KeychainStatusClass {
    match (phase, os_status) {
        (KeychainWritePhase::Add, ERR_SEC_DUPLICATE_ITEM) => KeychainStatusClass::DuplicateItem,
        (KeychainWritePhase::Add, ERR_SEC_IO) => KeychainStatusClass::RetryableContention,
        (
            KeychainWritePhase::Update,
            ERR_SEC_ITEM_NOT_FOUND | ERR_SEC_DUPLICATE_ITEM | ERR_SEC_IO,
        ) => KeychainStatusClass::RetryableContention,
        (_, code) => KeychainStatusClass::Permanent(classify_permanent_os_status(code)),
    }
}

const KNOWN_SYMBOLIC_STATUSES: &[(&str, i32)] = &[
    ("errSecDuplicateItem", ERR_SEC_DUPLICATE_ITEM),
    ("errSecItemNotFound", ERR_SEC_ITEM_NOT_FOUND),
    ("errSecAuthFailed", ERR_SEC_AUTH_FAILED),
    (
        "errSecInteractionNotAllowed",
        ERR_SEC_INTERACTION_NOT_ALLOWED,
    ),
    ("errSecUserCanceled", ERR_SEC_USER_CANCELED),
    ("errSecNoSuchKeychain", ERR_SEC_NO_SUCH_KEYCHAIN),
    ("errSecParam", ERR_SEC_PARAM),
    ("errSecUnimplemented", ERR_SEC_UNIMPLEMENTED),
    ("errSecAllocate", ERR_SEC_ALLOCATE),
    ("errSecNotAvailable", ERR_SEC_NOT_AVAILABLE),
    ("errSecIO", ERR_SEC_IO),
];

const KNOWN_NUMERIC_STATUSES: &[i32] = &[
    ERR_SEC_UNIMPLEMENTED,
    ERR_SEC_IO,
    ERR_SEC_PARAM,
    ERR_SEC_ALLOCATE,
    ERR_SEC_USER_CANCELED,
    ERR_SEC_NOT_AVAILABLE,
    ERR_SEC_AUTH_FAILED,
    ERR_SEC_NO_SUCH_KEYCHAIN,
    ERR_SEC_DUPLICATE_ITEM,
    ERR_SEC_ITEM_NOT_FOUND,
    ERR_SEC_INTERACTION_NOT_ALLOWED,
];

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn find_word_bounded_symbol(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    for (name, code) in KNOWN_SYMBOLIC_STATUSES {
        let mut from = 0;
        while let Some(pos) = text[from..].find(name) {
            let start = from + pos;
            let end = start + name.len();
            let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
            let after_ok = end == bytes.len() || !is_word_byte(bytes[end]);
            if before_ok && after_ok {
                return Some(*code);
            }
            from = start + 1;
        }
    }
    None
}

fn parse_negative_known_status(slice: &str) -> Option<(i32, usize)> {
    let bytes = slice.as_bytes();
    if bytes.first() != Some(&b'-') {
        return None;
    }
    let mut end = 1;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == 1 {
        return None;
    }
    if end < bytes.len() && is_word_byte(bytes[end]) {
        return None;
    }
    let code = slice[..end].parse::<i32>().ok()?;
    KNOWN_NUMERIC_STATUSES
        .contains(&code)
        .then_some((code, end))
}

/// Extract a known macOS Security framework `OSStatus` code from a diagnostic string without
/// false-matching ordinary hyphenated tokens (such as `"aes-128-gcm"` or ISO dates).
///
/// Recognizes:
/// - Whole-string numeric status (e.g. `"-25299"`)
/// - Word-bounded symbolic names (e.g. `"errSecDuplicateItem"`)
/// - Parenthesized numeric codes (e.g. `"(-25308)"`)
/// - Explicitly labeled numeric codes (`"OSStatus -25299"`, `"status=-25300"`, `"code: -25293"`)
#[must_use]
pub fn parse_os_status_from_text(text: &str) -> Option<i32> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some((code, consumed)) = parse_negative_known_status(trimmed)
        && consumed == trimmed.len()
    {
        return Some(code);
    }
    if let Some(code) = find_word_bounded_symbol(trimmed) {
        return Some(code);
    }

    let bytes = trimmed.as_bytes();
    // Parenthesized status like "(-25308)".
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'('
            && let Some((code, len)) = parse_negative_known_status(&trimmed[idx + 1..])
            && bytes.get(idx + 1 + len) == Some(&b')')
        {
            return Some(code);
        }
    }

    // Explicitly labeled numeric status: "osstatus", "status", "code", "err", "error".
    let lower = trimmed.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    for label in ["osstatus", "status", "code", "error", "err"] {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(label) {
            let start = from + pos;
            let end = start + label.len();
            let before_ok = start == 0 || !is_word_byte(lower_bytes[start - 1]);
            let after_ok = end < lower_bytes.len() && !is_word_byte(lower_bytes[end]);
            if before_ok && after_ok {
                let mut cursor = end;
                while cursor < lower_bytes.len() && lower_bytes[cursor].is_ascii_whitespace() {
                    cursor += 1;
                }
                if matches!(lower_bytes.get(cursor), Some(b':' | b'=')) {
                    cursor += 1;
                    while cursor < lower_bytes.len() && lower_bytes[cursor].is_ascii_whitespace() {
                        cursor += 1;
                    }
                }
                if cursor > end
                    && let Some((code, _)) = parse_negative_known_status(&trimmed[cursor..])
                {
                    return Some(code);
                }
            }
            from = start + 1;
        }
    }
    None
}

/// Synchronously execute a Keychain write with atomic add-to-update fallback on
/// `errSecDuplicateItem` (`-25299`), bounded exponential backoff + capped jitter on transient
/// contention, and immediate fail-closed abort on permanent OS errors.
pub fn retry_keychain_write_with_backoff<FAdd, FUpdate, FDelay, FJitter>(
    config: &KeychainBackoffConfig,
    mut add_item: FAdd,
    mut update_item: FUpdate,
    mut on_delay: FDelay,
    mut jitter: FJitter,
) -> Result<KeychainWriteOutcome, KeychainWriteError>
where
    FAdd: FnMut() -> Result<(), i32>,
    FUpdate: FnMut() -> Result<(), i32>,
    FDelay: FnMut(Duration),
    FJitter: FnMut(u32, Duration) -> Duration,
{
    let cfg = config.normalized();
    let mut total_backoff = Duration::ZERO;

    for attempt in 1..=cfg.max_attempts {
        match add_item() {
            Ok(()) => {
                return Ok(KeychainWriteOutcome {
                    resolution: KeychainWriteResolution::Added,
                    attempts: attempt,
                    total_backoff,
                });
            }
            Err(add_status) => match classify_os_status(KeychainWritePhase::Add, add_status) {
                KeychainStatusClass::DuplicateItem => match update_item() {
                    Ok(()) => {
                        return Ok(KeychainWriteOutcome {
                            resolution: KeychainWriteResolution::UpdatedOnDuplicate,
                            attempts: attempt,
                            total_backoff,
                        });
                    }
                    Err(update_status) => {
                        match classify_os_status(KeychainWritePhase::Update, update_status) {
                            KeychainStatusClass::RetryableContention => {
                                if attempt == cfg.max_attempts {
                                    return Err(KeychainWriteError::RetryExhausted {
                                        attempts: attempt,
                                        last_phase: KeychainWritePhase::Update,
                                        last_os_status: update_status,
                                        total_backoff,
                                    });
                                }
                                let wait = cfg.next_delay(attempt, &mut jitter);
                                on_delay(wait);
                                total_backoff = total_backoff.saturating_add(wait);
                            }
                            KeychainStatusClass::DuplicateItem => {
                                // `classify_os_status(Update, _)` never returns DuplicateItem.
                                return Err(KeychainWriteError::Permanent {
                                    phase: KeychainWritePhase::Update,
                                    os_status: update_status,
                                    kind: classify_permanent_os_status(update_status),
                                });
                            }
                            KeychainStatusClass::Permanent(kind) => {
                                return Err(KeychainWriteError::Permanent {
                                    phase: KeychainWritePhase::Update,
                                    os_status: update_status,
                                    kind,
                                });
                            }
                        }
                    }
                },
                KeychainStatusClass::RetryableContention => {
                    if attempt == cfg.max_attempts {
                        return Err(KeychainWriteError::RetryExhausted {
                            attempts: attempt,
                            last_phase: KeychainWritePhase::Add,
                            last_os_status: add_status,
                            total_backoff,
                        });
                    }
                    let wait = cfg.next_delay(attempt, &mut jitter);
                    on_delay(wait);
                    total_backoff = total_backoff.saturating_add(wait);
                }
                KeychainStatusClass::Permanent(kind) => {
                    return Err(KeychainWriteError::Permanent {
                        phase: KeychainWritePhase::Add,
                        os_status: add_status,
                        kind,
                    });
                }
            },
        }
    }

    Err(KeychainWriteError::RetryExhausted {
        attempts: cfg.max_attempts,
        last_phase: KeychainWritePhase::Add,
        last_os_status: ERR_SEC_IO,
        total_backoff,
    })
}

/// Asynchronous counterpart to [`retry_keychain_write_with_backoff`] for Tokio/async host tasks.
pub async fn retry_keychain_write_with_backoff_async<
    FAdd,
    AddFut,
    FUpdate,
    UpdateFut,
    FDelay,
    DelayFut,
    FJitter,
>(
    config: &KeychainBackoffConfig,
    mut add_item: FAdd,
    mut update_item: FUpdate,
    mut on_delay: FDelay,
    mut jitter: FJitter,
) -> Result<KeychainWriteOutcome, KeychainWriteError>
where
    FAdd: FnMut() -> AddFut,
    AddFut: Future<Output = Result<(), i32>>,
    FUpdate: FnMut() -> UpdateFut,
    UpdateFut: Future<Output = Result<(), i32>>,
    FDelay: FnMut(Duration) -> DelayFut,
    DelayFut: Future<Output = ()>,
    FJitter: FnMut(u32, Duration) -> Duration,
{
    let cfg = config.normalized();
    let mut total_backoff = Duration::ZERO;

    for attempt in 1..=cfg.max_attempts {
        match add_item().await {
            Ok(()) => {
                return Ok(KeychainWriteOutcome {
                    resolution: KeychainWriteResolution::Added,
                    attempts: attempt,
                    total_backoff,
                });
            }
            Err(add_status) => match classify_os_status(KeychainWritePhase::Add, add_status) {
                KeychainStatusClass::DuplicateItem => match update_item().await {
                    Ok(()) => {
                        return Ok(KeychainWriteOutcome {
                            resolution: KeychainWriteResolution::UpdatedOnDuplicate,
                            attempts: attempt,
                            total_backoff,
                        });
                    }
                    Err(update_status) => {
                        match classify_os_status(KeychainWritePhase::Update, update_status) {
                            KeychainStatusClass::RetryableContention => {
                                if attempt == cfg.max_attempts {
                                    return Err(KeychainWriteError::RetryExhausted {
                                        attempts: attempt,
                                        last_phase: KeychainWritePhase::Update,
                                        last_os_status: update_status,
                                        total_backoff,
                                    });
                                }
                                let wait = cfg.next_delay(attempt, &mut jitter);
                                on_delay(wait).await;
                                total_backoff = total_backoff.saturating_add(wait);
                            }
                            KeychainStatusClass::DuplicateItem => {
                                return Err(KeychainWriteError::Permanent {
                                    phase: KeychainWritePhase::Update,
                                    os_status: update_status,
                                    kind: classify_permanent_os_status(update_status),
                                });
                            }
                            KeychainStatusClass::Permanent(kind) => {
                                return Err(KeychainWriteError::Permanent {
                                    phase: KeychainWritePhase::Update,
                                    os_status: update_status,
                                    kind,
                                });
                            }
                        }
                    }
                },
                KeychainStatusClass::RetryableContention => {
                    if attempt == cfg.max_attempts {
                        return Err(KeychainWriteError::RetryExhausted {
                            attempts: attempt,
                            last_phase: KeychainWritePhase::Add,
                            last_os_status: add_status,
                            total_backoff,
                        });
                    }
                    let wait = cfg.next_delay(attempt, &mut jitter);
                    on_delay(wait).await;
                    total_backoff = total_backoff.saturating_add(wait);
                }
                KeychainStatusClass::Permanent(kind) => {
                    return Err(KeychainWriteError::Permanent {
                        phase: KeychainWritePhase::Add,
                        os_status: add_status,
                        kind,
                    });
                }
            },
        }
    }

    Err(KeychainWriteError::RetryExhausted {
        attempts: cfg.max_attempts,
        last_phase: KeychainWritePhase::Add,
        last_os_status: ERR_SEC_IO,
        total_backoff,
    })
}

fn random_jitter(_attempt: u32, cap: Duration) -> Duration {
    let cap_ms = u64::try_from(cap.as_millis()).unwrap_or(u64::MAX);
    if cap_ms == 0 {
        return Duration::ZERO;
    }
    let sample_ms = rand::rng().random_range(0..=cap_ms);
    Duration::from_millis(sample_ms)
}

/// Production synchronous helper using [`KeychainBackoffConfig::default()`], thread sleep, and
/// bounded random jitter.
pub fn write_keychain_item_with_default_backoff<B: KeychainWriteBackend>(
    backend: &mut B,
) -> Result<KeychainWriteOutcome, KeychainWriteError> {
    let config = KeychainBackoffConfig::default();
    let backend = std::cell::RefCell::new(backend);
    retry_keychain_write_with_backoff(
        &config,
        || backend.borrow_mut().add_item(),
        || backend.borrow_mut().update_item(),
        std::thread::sleep,
        random_jitter,
    )
}

/// Production asynchronous helper using [`KeychainBackoffConfig::default()`], `tokio::time::sleep`,
/// and bounded random jitter.
pub async fn write_keychain_item_with_default_backoff_async<FAdd, AddFut, FUpdate, UpdateFut>(
    add_item: FAdd,
    update_item: FUpdate,
) -> Result<KeychainWriteOutcome, KeychainWriteError>
where
    FAdd: FnMut() -> AddFut,
    AddFut: Future<Output = Result<(), i32>>,
    FUpdate: FnMut() -> UpdateFut,
    UpdateFut: Future<Output = Result<(), i32>>,
{
    let config = KeychainBackoffConfig::default();
    retry_keychain_write_with_backoff_async(
        &config,
        add_item,
        update_item,
        tokio::time::sleep,
        random_jitter,
    )
    .await
}
