//! [`TelegramConfigStore`] identity link & single-use link-code redemption methods (with atomic
//! `IMMEDIATE` transactions and 5-attempt brute-force lockout).

use goat2_contracts::RuntimeMode;
use rand::Rng;
use rusqlite::{OptionalExtension, Row, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use crate::link_revocation::{self, CodeTable, LinkScope};

use super::config_store::{
    IssuedTelegramLinkCode, RedeemTelegramLinkOutcome, TELEGRAM_LINK_LOCKOUT_MS,
    TELEGRAM_LINK_MAX_ATTEMPTS, TelegramConfigStore, TelegramConfigStoreError, TelegramUserLink,
    i64_to_u64, runtime_mode_from_str, runtime_mode_to_str, u64_to_i64,
};

const LINK_CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const LINK_CODE_LEN: usize = 12;

impl TelegramConfigStore {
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
    ) -> Result<bool, TelegramConfigStoreError> {
        let cid = connection_id.trim();
        let uid = external_user_id.trim();
        let aid = account_id.trim();
        if cid.is_empty() || uid.is_empty() || aid.is_empty() {
            return Err(TelegramConfigStoreError::InvalidInput(
                "connection_id, external_user_id, and account_id must be non-empty".into(),
            ));
        }
        let conn = self.lock();
        if link_revocation::refuses_link(&conn, person(cid, uid), linked_at_ms)? {
            return Ok(false);
        }
        conn.execute(
            "INSERT OR REPLACE INTO telegram_user_links (
                connection_id, external_user_id, account_id, runtime_mode_ceiling,
                display_name, linked_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                cid,
                uid,
                aid,
                runtime_mode_to_str(&runtime_mode_ceiling),
                display_name.map(str::trim).filter(|s| !s.is_empty()),
                u64_to_i64(linked_at_ms),
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(true)
    }

    pub fn lookup_linked_user(
        &self,
        connection_id: &str,
        external_user_id: &str,
    ) -> Result<Option<TelegramUserLink>, TelegramConfigStoreError> {
        let conn = self.lock();
        conn.query_row(
            "SELECT connection_id, external_user_id, account_id, runtime_mode_ceiling,
                    display_name, linked_at_ms
             FROM telegram_user_links
             WHERE connection_id = ?1 AND external_user_id = ?2",
            params![connection_id.trim(), external_user_id.trim()],
            row_to_user_link,
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn list_linked_users(
        &self,
        connection_id: &str,
    ) -> Result<Vec<TelegramUserLink>, TelegramConfigStoreError> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT connection_id, external_user_id, account_id, runtime_mode_ceiling,
                    display_name, linked_at_ms
             FROM telegram_user_links
             WHERE connection_id = ?1
             ORDER BY linked_at_ms ASC, external_user_id ASC",
        )?;
        let rows = stmt.query_map(params![connection_id.trim()], row_to_user_link)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    /// Atomically removes a linked user, refuses new links of them for a while
    /// ([crate::link_revocation]) AND purges all queued `pending` outbox messages destined
    /// for that user (matching `target_external_user_id` or DM `chat_id`).
    pub fn unlink_user_and_purge_outbox(
        &self,
        connection_id: &str,
        external_user_id: &str,
        now_ms: u64,
    ) -> Result<(bool, usize), TelegramConfigStoreError> {
        let cid = connection_id.trim();
        let uid = external_user_id.trim();
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let unlinked = tx.execute(
            "DELETE FROM telegram_user_links WHERE connection_id = ?1 AND external_user_id = ?2",
            params![cid, uid],
        )?;
        link_revocation::revoke(&tx, CodeTable::Telegram, person(cid, uid), now_ms)?;
        let purged = tx.execute(
            "DELETE FROM telegram_outbox
             WHERE connection_id = ?1 AND status = 'pending'
               AND (target_external_user_id = ?2 OR chat_id = ?2)",
            params![cid, uid],
        )?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok((unlinked > 0, purged))
    }

    /// Issues a 12-character single-use link code, storing only its SHA-256 hash in SQLite.
    pub fn issue_link_code(
        &self,
        connection_id: &str,
        account_id: &str,
        runtime_mode_ceiling: RuntimeMode,
        now_ms: u64,
        ttl_ms: u64,
    ) -> Result<IssuedTelegramLinkCode, TelegramConfigStoreError> {
        let cid = connection_id.trim();
        let aid = account_id.trim();
        if cid.is_empty() || aid.is_empty() || ttl_ms == 0 {
            return Err(TelegramConfigStoreError::InvalidInput(
                "connection_id, account_id, and positive ttl_ms are required".into(),
            ));
        }
        let code = generate_link_code();
        let code_hash = hash_link_code(&code);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);

        let conn = self.lock();
        conn.execute(
            "DELETE FROM telegram_link_codes WHERE expires_at_ms <= ?1 OR consumed_at_ms IS NOT NULL",
            params![u64_to_i64(now_ms)],
        )?;
        conn.execute(
            "INSERT INTO telegram_link_codes (
                code_hash, connection_id, account_id, runtime_mode_ceiling,
                created_at_ms, expires_at_ms, consumed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![
                code_hash,
                cid,
                aid,
                runtime_mode_to_str(&runtime_mode_ceiling),
                u64_to_i64(now_ms),
                u64_to_i64(expires_at_ms),
            ],
        )?;
        self.maybe_maintain_locked(&conn);
        Ok(IssuedTelegramLinkCode {
            code,
            expires_at_ms,
        })
    }

    /// Atomically redeems a link code in an `IMMEDIATE` transaction, enforcing a strict 5-attempt
    /// brute-force lockout per `(connection_id, external_user_id)`. A person unlinked a moment
    /// ago is locked out until their marker ends, without using up the code.
    pub fn redeem_link_code(
        &self,
        connection_id: &str,
        external_user_id: &str,
        display_name: Option<&str>,
        code: &str,
        now_ms: u64,
    ) -> Result<RedeemTelegramLinkOutcome, TelegramConfigStoreError> {
        let cid = connection_id.trim();
        let uid = external_user_id.trim();
        if cid.is_empty() || uid.is_empty() {
            return Err(TelegramConfigStoreError::InvalidInput(
                "connection_id and external_user_id must be non-empty".into(),
            ));
        }
        let now_i64 = u64_to_i64(now_ms);
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(until) = link_revocation::revoked_until(&tx, person(cid, uid), now_ms)? {
            return Ok(RedeemTelegramLinkOutcome::LockedOut {
                retry_after_ms: until - now_ms,
            });
        }

        let attempt_row: Option<(i64, i64)> = tx
            .query_row(
                "SELECT failed_attempts, locked_until_ms FROM telegram_link_attempts
                 WHERE connection_id = ?1 AND external_user_id = ?2",
                params![cid, uid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let failed_attempts = match attempt_row {
            Some((_, locked_until)) if locked_until > now_i64 => {
                let retry_after_ms = (locked_until - now_i64).max(1) as u64;
                tx.commit()?;
                return Ok(RedeemTelegramLinkOutcome::LockedOut { retry_after_ms });
            }
            Some((_, locked_until)) if locked_until > 0 && now_i64 >= locked_until => 0u32,
            Some((count, _)) => count.max(0) as u32,
            None => 0u32,
        };

        let record_failure = |tx: &rusqlite::Transaction<'_>,
                              prev: u32|
         -> Result<RedeemTelegramLinkOutcome, rusqlite::Error> {
            let next = prev.saturating_add(1);
            let locked_until = if next >= TELEGRAM_LINK_MAX_ATTEMPTS {
                u64_to_i64(now_ms.saturating_add(TELEGRAM_LINK_LOCKOUT_MS))
            } else {
                0
            };
            tx.execute(
                "INSERT OR REPLACE INTO telegram_link_attempts
                 (connection_id, external_user_id, failed_attempts, locked_until_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![cid, uid, i64::from(next), locked_until, now_i64],
            )?;
            if next >= TELEGRAM_LINK_MAX_ATTEMPTS {
                Ok(RedeemTelegramLinkOutcome::LockedOut {
                    retry_after_ms: TELEGRAM_LINK_LOCKOUT_MS,
                })
            } else {
                Ok(RedeemTelegramLinkOutcome::InvalidOrExpired {
                    attempts_remaining: TELEGRAM_LINK_MAX_ATTEMPTS - next,
                })
            }
        };

        let trimmed = code.trim();
        if trimmed.is_empty() {
            let out = record_failure(&tx, failed_attempts)?;
            tx.commit()?;
            return Ok(out);
        }

        let code_hash = hash_link_code(trimmed);
        let row: Option<(String, String, i64, Option<i64>)> = tx
            .query_row(
                "SELECT account_id, runtime_mode_ceiling, expires_at_ms, consumed_at_ms
                 FROM telegram_link_codes WHERE code_hash = ?1 AND connection_id = ?2",
                params![code_hash, cid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((account_id, ceiling_raw, expires_at_ms, consumed_at_ms)) = row else {
            let out = record_failure(&tx, failed_attempts)?;
            tx.commit()?;
            return Ok(out);
        };
        if consumed_at_ms.is_some() || now_i64 >= expires_at_ms {
            let out = record_failure(&tx, failed_attempts)?;
            tx.commit()?;
            return Ok(out);
        }

        let updated = tx.execute(
            "UPDATE telegram_link_codes SET consumed_at_ms = ?1
             WHERE code_hash = ?2 AND connection_id = ?3 AND consumed_at_ms IS NULL",
            params![now_i64, code_hash, cid],
        )?;
        if updated != 1 {
            let out = record_failure(&tx, failed_attempts)?;
            tx.commit()?;
            return Ok(out);
        }

        tx.execute(
            "DELETE FROM telegram_link_attempts WHERE connection_id = ?1 AND external_user_id = ?2",
            params![cid, uid],
        )?;
        let ceiling = runtime_mode_from_str(&ceiling_raw);
        tx.execute(
            "INSERT OR REPLACE INTO telegram_user_links
             (connection_id, external_user_id, account_id, runtime_mode_ceiling, display_name, linked_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                cid,
                uid,
                account_id,
                runtime_mode_to_str(&ceiling),
                display_name.map(str::trim).filter(|s| !s.is_empty()),
                now_i64,
            ],
        )?;
        tx.commit()?;
        self.maybe_maintain_locked(&conn);
        Ok(RedeemTelegramLinkOutcome::Linked { account_id })
    }
}

fn person<'a>(connection_id: &'a str, external_user_id: &'a str) -> LinkScope<'a> {
    LinkScope {
        connection_id,
        scope_id: "",
        external_user_id,
    }
}

fn row_to_user_link(row: &Row<'_>) -> rusqlite::Result<TelegramUserLink> {
    let ceiling_raw: String = row.get(3)?;
    Ok(TelegramUserLink {
        connection_id: row.get(0)?,
        external_user_id: row.get(1)?,
        account_id: row.get(2)?,
        runtime_mode_ceiling: runtime_mode_from_str(&ceiling_raw),
        display_name: row.get(4)?,
        linked_at_ms: i64_to_u64(row.get(5)?),
    })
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

fn hash_link_code(code: &str) -> String {
    let normalized = code.trim().to_ascii_uppercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}
