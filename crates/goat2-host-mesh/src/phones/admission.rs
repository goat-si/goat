//! Account-based OAuth mobile phone admission for [`super::Phones`].

use std::sync::Arc;

use goat2_contracts::{MAX_PHONES, PhoneTrustLevel};

use super::Phones;
use super::types::{
    AccountAdmitError, AnswerError, StoredPhone, default_owner_scopes, now_ms, random_id,
    rfc3339_ms,
};

impl Phones {
    /// Admits a mobile OAuth phone after explicit Desktop approval (T6): verifies `verify_epoch`
    /// BEFORE persisting and again BEFORE publishing `service.clients` to Pen so a racing logout
    /// or mesh replacement never grants live Pen access, and reports any rollback failure explicitly.
    pub async fn admit_account_phone_checked<F, Fut>(
        self: &Arc<Self>,
        noise_pub: String,
        name: String,
        platform: String,
        mut verify_epoch: F,
    ) -> Result<String, AccountAdmitError>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        if goat2_mesh::pen::decode_key32(&noise_pub).is_none() {
            return Err(AccountAdmitError::NotSaved);
        }
        let clean_name: String = name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(64)
            .collect();
        let clean_name = if clean_name.is_empty() {
            "Phone".to_owned()
        } else {
            clean_name
        };
        let clean_platform = match platform.trim().to_ascii_lowercase().as_str() {
            "ios" => "ios".to_owned(),
            "android" => "android".to_owned(),
            _ => "mobile".to_owned(),
        };

        let _change = self.change.lock().await;
        // Verify daemon account/mesh/acctGen epoch BEFORE mutating memory or phones.json so
        // no tentative unverified grant is ever visible to concurrent readers or disk crash recovery.
        if !verify_epoch().await {
            return Err(AccountAdmitError::EpochChanged);
        }
        let previous = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut next: Vec<StoredPhone> = previous
            .iter()
            .filter(|p| p.noise_pub != noise_pub)
            .cloned()
            .collect();
        if next.len() >= MAX_PHONES {
            return Err(AccountAdmitError::Full);
        }
        let id = random_id();
        next.push(StoredPhone {
            id: id.clone(),
            noise_pub,
            sign_pub: None,
            name: clean_name,
            platform: clean_platform,
            paired_at: rfc3339_ms(now_ms()),
            last_seen_at: None,
            trust_level: PhoneTrustLevel::Owner.into(),
            scopes: default_owner_scopes(),
            newer_fields: serde_json::Map::new(),
        });
        *self.list.lock().unwrap_or_else(|p| p.into_inner()) = next;
        if let Err(e) = self.save() {
            *self.list.lock().unwrap_or_else(|p| p.into_inner()) = previous;
            tracing::warn!(%e, "approved OAuth phone could not be saved; not added");
            return Err(AccountAdmitError::NotSaved);
        }
        self.list_changed();
        self.feed.send_replace(self.rows());
        if !self.send().await {
            self.resend_later();
        }
        Ok(id)
    }

    /// Admits a mobile OAuth phone after explicit Desktop approval (T6).
    pub async fn admit_account_phone(
        self: &Arc<Self>,
        noise_pub: String,
        name: String,
        platform: String,
    ) -> Result<String, AnswerError> {
        self.admit_account_phone_checked(noise_pub, name, platform, || async { true })
            .await
            .map_err(|err| match err {
                AccountAdmitError::Full => AnswerError::Full,
                _ => AnswerError::NotSaved,
            })
    }
}
