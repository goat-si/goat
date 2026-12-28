//! Discord user identity links and single-use 12-char link codes with 5-attempt brute-force
//! lockout (`discord_user_links`, `discord_link_codes`, `discord_link_attempts`).

use goat2_contracts::RuntimeMode;
use rand::Rng;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::link_revocation::{self, CodeTable, LinkScope};

use super::config_store::{
    DiscordStateStore, DiscordStoreError, i64_to_u64, runtime_mode_from_storage,
    runtime_mode_to_storage, u64_to_i64,
};

const LINK_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const LINK_CODE_LEN: usize = 12;

/// Default link code TTL: 15 minutes.
pub const DISCORD_LINK_CODE_TTL_MS: u64 = link_revocation::MAX_LINK_CODE_TTL_MS;
/// Failed link-code redemption attempts before locking out `(connection_id, external_user_id)`.
pub const DISCORD_LINK_MAX_ATTEMPTS: u32 = 5;
/// Duration of a brute-force lockout on link-code redemption (15 minutes).
pub const DISCORD_LINK_LOCKOUT_MS: u64 = 15 * 60 * 1000;

/// Persisted row in `discord_user_links`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedDiscordUser {
    pub connection_id: String,
    pub external_user_id: String,
    pub account_id: String,
    pub runtime_mode_ceiling: RuntimeMode,
    pub display_name: Option<String>,
    pub linked_at_ms: u64,
}

/// Newly issued single-use 12-character Discord link code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuedDiscordLinkCode {
    pub code: String,
    pub runtime_mode_ceiling: RuntimeMode,
    pub expires_at_ms: u64,
}

/// Outcome of atomically redeeming a Discord link code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedeemLinkOutcome {
    Linked { account_id: String },
    InvalidOrExpired { remaining_attempts: u32 },
    LockedOut { locked_until_ms: u64 },
}

impl DiscordStateStore {
    /// Links a person. False when the owner unlinked them a moment ago
    /// ([crate::link_revocation]): nothing is linked then.
    pub fn link_user(
        &self,
        connection_id: &str,
        external_user_id: &str,
        account_id: &str,
        runtime_mode_ceiling: RuntimeMode,
        display_name: Option<&str>,
        linked_at_ms: u64,
    ) -> Result<bool, DiscordStoreError> {
        let connection_id = connection_id.trim();
        let external_user_id = external_user_id.trim();
        let account_id = account_id.trim();
        if connection_id.is_empty() || external_user_id.is_empty() || account_id.is_empty() {
            return Err(DiscordStoreError::InvalidInput(
                "connection_id, external_user_id, and account_id must be non-empty".into(),
            ));
        }
        let conn = self.lock();
        let who = person(connection_id, external_user_id);
        if link_revocation::refuses_link(&conn, who, linked_at_ms)? {
            return Ok(false);
        }
        conn.execute(
            "INSERT OR REPLACE INTO discord_user_links (
                connection_id, external_user_id, account_id, runtime_mode_ceiling,
                display_name, linked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                connection_id,
                external_user_id,
                account_id,
                runtime_mode_to_storage(&runtime_mode_ceiling),
                display_name.map(str::trim).filter(|s| !s.is_empty()),
                u64_to_i64(linked_at_ms),
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(true)
    }

    /// Atomically unlinks a user, refuses new links of them for a while
    /// ([crate::link_revocation]) AND purges any pending/undelivered outbox entries destined for
    /// that user on `connection_id`. Returns `(user_removed, purged_outbox_rows)`.
    pub fn unlink_user_and_purge_outbox(
        &self,
        connection_id: &str,
        external_user_id: &str,
        now_ms: u64,
    ) -> Result<(bool, usize), DiscordStoreError> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute(
            "DELETE FROM discord_user_links WHERE connection_id = ?1 AND external_user_id = ?2",
            params![connection_id.trim(), external_user_id.trim()],
        )?;
        let who = person(connection_id.trim(), external_user_id.trim());
        link_revocation::revoke(&tx, CodeTable::Discord, who, now_ms)?;
        let purged = tx.execute(
            "DELETE FROM discord_outbox
             WHERE connection_id = ?1
               AND target_external_user_id = ?2
               AND status = 'pending'",
            params![connection_id.trim(), external_user_id.trim()],
        )?;
        tx.commit()?;
        if removed > 0 || purged > 0 {
            self.maybe_maintain_locked(&conn);
        }
        Ok((removed > 0, purged))
    }

    pub fn lookup_user_link(
        &self,
        connection_id: &str,
        external_user_id: &str,
    ) -> Result<Option<LinkedDiscordUser>, DiscordStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, external_user_id, account_id, runtime_mode_ceiling,
                    display_name, linked_at_ms
             FROM discord_user_links
             WHERE connection_id = ?1 AND external_user_id = ?2",
            params![connection_id.trim(), external_user_id.trim()],
            |row| {
                let ceiling_raw: String = row.get(3)?;
                let linked_at: i64 = row.get(5)?;
                Ok(LinkedDiscordUser {
                    connection_id: row.get(0)?,
                    external_user_id: row.get(1)?,
                    account_id: row.get(2)?,
                    runtime_mode_ceiling: runtime_mode_from_storage(&ceiling_raw),
                    display_name: row.get(4)?,
                    linked_at_ms: i64_to_u64(linked_at),
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_user_links(
        &self,
        connection_id: &str,
    ) -> Result<Vec<LinkedDiscordUser>, DiscordStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT connection_id, external_user_id, account_id, runtime_mode_ceiling,
                    display_name, linked_at_ms
             FROM discord_user_links
             WHERE connection_id = ?1
             ORDER BY linked_at_ms ASC, external_user_id ASC",
        )?;
        let mut rows = stmt.query(params![connection_id.trim()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let ceiling_raw: String = row.get(3)?;
            let linked_at: i64 = row.get(5)?;
            out.push(LinkedDiscordUser {
                connection_id: row.get(0)?,
                external_user_id: row.get(1)?,
                account_id: row.get(2)?,
                runtime_mode_ceiling: runtime_mode_from_storage(&ceiling_raw),
                display_name: row.get(4)?,
                linked_at_ms: i64_to_u64(linked_at),
            });
        }
        Ok(out)
    }

    pub fn issue_link_code(
        &self,
        connection_id: &str,
        account_id: &str,
        runtime_mode_ceiling: RuntimeMode,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedDiscordLinkCode, DiscordStoreError> {
        let connection_id = connection_id.trim();
        let account_id = account_id.trim();
        if connection_id.is_empty() || account_id.is_empty() || ttl_ms == 0 {
            return Err(DiscordStoreError::InvalidInput(
                "connection_id, account_id, and positive ttl_ms are required".into(),
            ));
        }
        let code = generate_link_code();
        let code_hash = hash_link_code(&code);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);
        let now_i64 = u64_to_i64(now_ms);
        let conn = self.lock();
        conn.execute(
            "DELETE FROM discord_link_codes WHERE expires_at_ms <= ?1 OR consumed_at_ms IS NOT NULL",
            params![now_i64],
        )?;
        conn.execute(
            "INSERT INTO discord_link_codes (
                code_hash, connection_id, account_id, runtime_mode_ceiling,
                created_at_ms, expires_at_ms, consumed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![
                code_hash,
                connection_id,
                account_id,
                runtime_mode_to_storage(&runtime_mode_ceiling),
                now_i64,
                u64_to_i64(expires_at_ms),
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(IssuedDiscordLinkCode {
            code,
            runtime_mode_ceiling,
            expires_at_ms,
        })
    }

    /// Atomically redeems a single-use 12-char link code in an `IMMEDIATE` transaction with
    /// brute-force lockout after [`DISCORD_LINK_MAX_ATTEMPTS`] (5) failed attempts. A person
    /// unlinked a moment ago is locked out until their marker ends, without using up the code.
    pub fn redeem_link_code(
        &self,
        connection_id: &str,
        external_user_id: &str,
        code: &str,
        display_name: Option<&str>,
        now_ms: u64,
    ) -> Result<RedeemLinkOutcome, DiscordStoreError> {
        let connection_id = connection_id.trim();
        let external_user_id = external_user_id.trim();
        if connection_id.is_empty() || external_user_id.is_empty() {
            return Err(DiscordStoreError::InvalidInput(
                "connection_id and external_user_id must be non-empty".into(),
            ));
        }

        let now_i64 = u64_to_i64(now_ms);
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let who = person(connection_id, external_user_id);
        if let Some(locked_until_ms) = link_revocation::revoked_until(&tx, who, now_ms)? {
            return Ok(RedeemLinkOutcome::LockedOut { locked_until_ms });
        }

        let attempt_row: Option<(i64, Option<i64>, i64)> = tx
            .query_row(
                "SELECT failed_attempts, locked_until_ms, last_attempt_ms
                 FROM discord_link_attempts
                 WHERE connection_id = ?1 AND external_user_id = ?2",
                params![connection_id, external_user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let mut prior_failures: u32 = 0;
        if let Some((attempts, locked_until, last_attempt)) = attempt_row {
            if let Some(until) = locked_until {
                if now_i64 < until {
                    tx.commit()?;
                    return Ok(RedeemLinkOutcome::LockedOut {
                        locked_until_ms: i64_to_u64(until),
                    });
                }
                tx.execute(
                    "DELETE FROM discord_link_attempts
                     WHERE connection_id = ?1 AND external_user_id = ?2",
                    params![connection_id, external_user_id],
                )?;
            } else if now_ms.saturating_sub(i64_to_u64(last_attempt)) < DISCORD_LINK_LOCKOUT_MS {
                prior_failures = attempts.max(0) as u32;
            }
        }

        let trimmed = code.trim();
        let matched = if trimmed.is_empty() {
            None
        } else {
            let code_hash = hash_link_code(trimmed);
            tx.query_row(
                "SELECT account_id, runtime_mode_ceiling, expires_at_ms, consumed_at_ms
                 FROM discord_link_codes
                 WHERE code_hash = ?1 AND connection_id = ?2",
                params![code_hash, connection_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                },
            )
            .optional()?
            .map(|row| (code_hash, row))
        };

        let Some((code_hash, (account_id, ceiling_raw, expires_at_ms, consumed_at_ms))) = matched
        else {
            return record_failed_link_attempt(
                tx,
                connection_id,
                external_user_id,
                prior_failures,
                now_ms,
            );
        };

        if consumed_at_ms.is_some() || now_i64 >= expires_at_ms {
            return record_failed_link_attempt(
                tx,
                connection_id,
                external_user_id,
                prior_failures,
                now_ms,
            );
        }

        let updated = tx.execute(
            "UPDATE discord_link_codes
             SET consumed_at_ms = ?1
             WHERE code_hash = ?2 AND connection_id = ?3 AND consumed_at_ms IS NULL",
            params![now_i64, code_hash, connection_id],
        )?;
        if updated != 1 {
            return record_failed_link_attempt(
                tx,
                connection_id,
                external_user_id,
                prior_failures,
                now_ms,
            );
        }

        tx.execute(
            "INSERT OR REPLACE INTO discord_user_links (
                connection_id, external_user_id, account_id, runtime_mode_ceiling,
                display_name, linked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                connection_id,
                external_user_id,
                account_id,
                runtime_mode_to_storage(&runtime_mode_from_storage(&ceiling_raw)),
                display_name.map(str::trim).filter(|s| !s.is_empty()),
                now_i64,
            ],
        )?;
        tx.execute(
            "DELETE FROM discord_link_attempts WHERE connection_id = ?1 AND external_user_id = ?2",
            params![connection_id, external_user_id],
        )?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok(RedeemLinkOutcome::Linked { account_id })
    }

    /// Finds the enabled Managed Discord connection owning an active, unconsumed link code so
    /// multi-server `/link <code>` in Bot DM routes directly to the matching connection.
    pub fn find_managed_connection_for_link_code(
        &self,
        code: &str,
        now_ms: u64,
    ) -> Result<Option<String>, DiscordStoreError> {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let code_hash = hash_link_code(trimmed);
        let conn = self.lock();
        conn.query_row(
            "SELECT lc.connection_id
             FROM discord_link_codes lc
             INNER JOIN discord_connections dc ON dc.connection_id = lc.connection_id
             WHERE lc.code_hash = ?1
               AND lc.consumed_at_ms IS NULL
               AND lc.expires_at_ms > ?2
               AND dc.mode = 'oauthManaged'
               AND dc.enabled = 1
             ORDER BY lc.created_at_ms DESC
             LIMIT 1",
            params![code_hash, u64_to_i64(now_ms)],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .map_err(Into::into)
    }
}

fn person<'a>(connection_id: &'a str, external_user_id: &'a str) -> LinkScope<'a> {
    LinkScope {
        connection_id,
        scope_id: "",
        external_user_id,
    }
}

fn record_failed_link_attempt(
    tx: rusqlite::Transaction<'_>,
    connection_id: &str,
    external_user_id: &str,
    prior_failures: u32,
    now_ms: u64,
) -> Result<RedeemLinkOutcome, DiscordStoreError> {
    let next_failures = prior_failures.saturating_add(1);
    let now_i64 = u64_to_i64(now_ms);
    if next_failures >= DISCORD_LINK_MAX_ATTEMPTS {
        let locked_until_ms = now_ms.saturating_add(DISCORD_LINK_LOCKOUT_MS);
        tx.execute(
            "INSERT OR REPLACE INTO discord_link_attempts (
                connection_id, external_user_id, failed_attempts, locked_until_ms, last_attempt_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                connection_id,
                external_user_id,
                i64::from(next_failures),
                u64_to_i64(locked_until_ms),
                now_i64,
            ],
        )?;
        tx.commit()?;
        Ok(RedeemLinkOutcome::LockedOut { locked_until_ms })
    } else {
        tx.execute(
            "INSERT OR REPLACE INTO discord_link_attempts (
                connection_id, external_user_id, failed_attempts, locked_until_ms, last_attempt_ms
             ) VALUES (?1, ?2, ?3, NULL, ?4)",
            params![
                connection_id,
                external_user_id,
                i64::from(next_failures),
                now_i64,
            ],
        )?;
        tx.commit()?;
        Ok(RedeemLinkOutcome::InvalidOrExpired {
            remaining_attempts: DISCORD_LINK_MAX_ATTEMPTS.saturating_sub(next_failures),
        })
    }
}

fn generate_link_code() -> String {
    let mut rng = rand::rng();
    let mut out = String::with_capacity(LINK_CODE_LEN);
    for _ in 0..LINK_CODE_LEN {
        let idx = rng.random_range(0..LINK_CODE_ALPHABET.len());
        out.push(LINK_CODE_ALPHABET[idx] as char);
    }
    out
}

pub(crate) fn hash_link_code(code: &str) -> String {
    let normalized = code.trim().to_ascii_uppercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
