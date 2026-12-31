//! A person's saved Vault items for a secret request: which ones to offer, and the value of the one the person picked.
//!
//! Offers hold names and never values. They go to the person's own devices only, never into a thread's log, which agents
//! can read. An item is offered and used only for the exact site of the request.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use goat2_contracts::{
    SecretRequestAnswer, SecretRequestKind, ThreadId, VaultChoiceSummary, VaultItemKind,
    VaultSkipReason,
};
use zeroize::Zeroizing;

use crate::authenticator::AuthenticatorSetup;
use crate::requests::{Clock, normalize_secret_origin};
use crate::vault::items::{is_listed_for, is_never_shared, is_read_by_name, listed_kind};
use crate::vault::{ManagedSecretsVault, Picked, VaultError};

/// Most items offered for one request. Clients show no more.
const MAX_CHOICES: usize = 20;
/// A card stays locked until it knows its offer, so a slow key store may not hold it up.
const OFFER_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether a thread may use the person's saved items at all.
pub type ThreadMayUseVault = Arc<dyn Fn(&ThreadId) -> bool + Send + Sync>;

type OpenVault = Arc<dyn Fn() -> Result<ManagedSecretsVault, VaultError> + Send + Sync>;

/// What a person can pick for one request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Offer {
    pub choices: Vec<VaultChoiceSummary>,
    /// Why there is not exactly one choice.
    pub skip: Option<VaultSkipReason>,
}

impl Offer {
    fn skipped(reason: VaultSkipReason) -> Self {
        Self {
            choices: Vec::new(),
            skip: Some(reason),
        }
    }
}

/// The saved items of this host.
#[derive(Clone)]
pub struct SavedItems {
    open: OpenVault,
    allowed: ThreadMayUseVault,
    patience: Duration,
    /// One lookup for an offer and one for a pick at a time, so a key store that hangs holds two threads at most.
    offers: Arc<Semaphore>,
    picks: Arc<Semaphore>,
}

impl SavedItems {
    /// `secrets_dir` is `<data_dir>/secrets`.
    pub fn new(secrets_dir: PathBuf, clock: Clock, allowed: ThreadMayUseVault) -> Self {
        let open = move || ManagedSecretsVault::open(secrets_dir.clone(), clock.clone());
        Self::with_vault(Arc::new(open), allowed)
    }

    pub(crate) fn with_vault(open: OpenVault, allowed: ThreadMayUseVault) -> Self {
        Self {
            open,
            allowed,
            patience: OFFER_TIMEOUT,
            offers: Arc::new(Semaphore::new(1)),
            picks: Arc::new(Semaphore::new(1)),
        }
    }

    /// The items saved for `site_origin`. Nothing at all for a thread that may not use the Vault.
    pub async fn offer(
        &self,
        thread: &ThreadId,
        kind: &SecretRequestKind,
        site_origin: Option<&str>,
    ) -> Offer {
        if !(self.allowed)(thread) {
            return Offer::default();
        }
        let wanted = match kind {
            // Everything that is read by name.
            SecretRequestKind::Secret => None,
            SecretRequestKind::Login => Some(VaultItemKind::Login),
            SecretRequestKind::Card => Some(VaultItemKind::PaymentCard),
            // An item gives its codes only along with its login.
            SecretRequestKind::Code => return Offer::skipped(VaultSkipReason::FieldKind),
            SecretRequestKind::Unknown(_) => return Offer::default(),
        };
        let Some(site) = site_origin else {
            return Offer::skipped(VaultSkipReason::NoSecret);
        };
        let Some(origin) = normalize_secret_origin(site) else {
            return Offer::skipped(VaultSkipReason::InsecureOrigin);
        };
        let open = Arc::clone(&self.open);
        let list = move |turn: OwnedSemaphorePermit| {
            // Kept until the lookup ends, also when nobody waits for it any more.
            let _turn = turn;
            let vault = open()?;
            if vault.is_locked() {
                return Err(VaultError::Locked);
            }
            let mut entries = vault.list()?;
            entries.retain(|entry| {
                let kind = listed_kind(entry);
                let fits = match &wanted {
                    None => is_read_by_name(&kind),
                    Some(wanted) => kind == *wanted,
                };
                fits && !is_never_shared(entry) && is_listed_for(entry, &origin)
            });
            let choices = entries.into_iter().map(|entry| VaultChoiceSummary {
                id: entry.id,
                name: entry.name,
                origin: Some(origin.clone()),
                username: None,
                provider: Some(goat2_contracts::LOCAL_VAULT_PROVIDER.to_owned()),
            });
            Ok::<_, VaultError>(choices.take(MAX_CHOICES).collect::<Vec<_>>())
        };
        let listed = async {
            let turn = Arc::clone(&self.offers).acquire_owned().await.ok()?;
            let listed = tokio::task::spawn_blocking(move || list(turn)).await;
            listed.ok()?.ok()
        };
        match tokio::time::timeout(self.patience, listed).await {
            Ok(Some(choices)) => Offer {
                skip: match choices.len() {
                    0 => Some(VaultSkipReason::NoSecret),
                    1 => None,
                    _ => Some(VaultSkipReason::AccountChoice),
                },
                choices,
            },
            _ => Offer::skipped(VaultSkipReason::VaultLocked),
        }
    }

    /// The answer that the item `id`, picked by a person for `site_origin`, gives to a request of `kind`. A card needs the
    /// security code the person typed. The error has no reason, so a reply cannot tell an item for another site from one
    /// that does not exist.
    pub(crate) async fn picked(
        &self,
        thread: &ThreadId,
        id: &str,
        kind: &SecretRequestKind,
        cvc: Option<Zeroizing<String>>,
        site_origin: Option<&str>,
    ) -> Result<(SecretRequestAnswer, Option<AuthenticatorSetup>), ()> {
        if !(self.allowed)(thread) {
            return Err(());
        }
        let origin = site_origin.and_then(normalize_secret_origin).ok_or(())?;
        // Without a limit: a system prompt for another pick can take a person a while.
        let turn = (Arc::clone(&self.picks).acquire_owned().await).map_err(|_| ())?;
        let (open, id, kind) = (Arc::clone(&self.open), id.to_owned(), kind.clone());
        let thread = thread.clone();
        tokio::task::spawn_blocking(move || {
            let _turn = turn;
            let vault = open().map_err(|_| ())?;
            let picked = vault.pick_for_origin(&id, &origin).map_err(|error| {
                tracing::info!(reason = error.code(), "a picked Vault item was not used");
            })?;
            let answer = match picked {
                Picked::Item(item) => item.into_answer(&kind, cvc.as_ref().map(|c| c.as_str())),
                Picked::Value(value) if kind == SecretRequestKind::Secret && cvc.is_none() => {
                    let text = std::str::from_utf8(value.expose()).map_err(|_| ())?;
                    let secret = text.trim().to_owned();
                    Some((SecretRequestAnswer::Save { secret }, None))
                }
                Picked::Value(_) => None,
            }
            .ok_or(())?;
            // The person decided. The value is written down as used before the request gets it.
            let used = vault.record_use(&id, Some(&thread), &origin, false);
            used.map(|()| answer).map_err(|_| ())
        })
        .await
        .map_err(|_| ())?
    }
}

impl std::fmt::Debug for SavedItems {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedItems").finish_non_exhaustive()
    }
}

#[cfg(test)]
#[path = "saved_items_tests.rs"]
mod tests;
