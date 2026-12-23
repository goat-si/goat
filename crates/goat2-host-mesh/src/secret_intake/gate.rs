//! Whether secrets of a scope may be used, given who sent the sealed answers in it.
//!
//! A value from a phone or machine that was revoked must not be used any more. The phone list and the Pen snapshot say
//! who is revoked, so after a start the values of a source stay blocked until its list was read and compared.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{BurnedRequest, IntakeError, RevokedSource, SecretIntake};

/// Removes the stored answer and its delivered file. True when neither exists any more.
pub type RemoveAnswer = Box<dyn Fn(&BurnedRequest) -> bool + Send + Sync>;

/// Which lists were compared since the start. Both begin as not compared, and a failure sets them back.
#[derive(Default)]
pub(super) struct Compared {
    phones: AtomicBool,
    nodes: AtomicBool,
}

impl SecretIntake {
    /// Refuses while the scope may hold a value from a revoked source. Reads the disk.
    pub fn check_scope(&self, scope: &str, now_ms: i64) -> Result<(), IntakeError> {
        let Some(burn) = &self.burn else {
            return if self.had_ledger {
                Err(IntakeError::SourceUnknown)
            } else {
                Ok(())
            };
        };
        let phones = self.compared.phones.load(Ordering::SeqCst);
        let nodes = self.compared.nodes.load(Ordering::SeqCst);
        match burn.is_blocked(scope, phones, nodes, now_ms) {
            Ok(false) => Ok(()),
            Ok(true) | Err(_) => Err(IntakeError::SourceUnknown),
        }
    }

    /// Compares with the phones of this machine. None: the list could not be read, which says nothing about who was
    /// removed. Call it after the start and after every change of the list.
    pub fn compare_phones(&self, listed: Option<&BTreeSet<String>>, now_ms: i64) {
        let (Some(listed), Some(burn)) = (listed, &self.burn) else {
            self.compared.phones.store(false, Ordering::SeqCst);
            return;
        };
        let done = burn.phone_sources().and_then(|sources| {
            sources
                .difference(listed)
                .try_for_each(|id| self.revoke(RevokedSource::Device(id), now_ms).map(|_| ()))
        });
        self.drop_offers_of_unlisted(listed);
        self.compared.phones.store(done.is_ok(), Ordering::SeqCst);
        self.remove_revoked(now_ms);
    }

    /// Applies the revoked machines of a fresh Pen snapshot.
    pub fn compare_nodes<'a>(&self, revoked: impl IntoIterator<Item = &'a str>, now_ms: i64) {
        if self.burn.is_none() {
            return;
        }
        let mut done = true;
        for id in revoked {
            done &= self.revoke(RevokedSource::Node(id), now_ms).is_ok();
        }
        self.compared.nodes.store(done, Ordering::SeqCst);
        self.remove_revoked(now_ms);
    }

    /// Installs the removal once. Until then revoked values stay blocked.
    pub fn set_remove_answer(&self, remove: RemoveAnswer) -> bool {
        self.remove_answer.set(remove).is_ok()
    }

    /// Tries again to remove every revoked value that may still be stored.
    fn remove_revoked(&self, now_ms: i64) {
        let (Some(burn), Some(remove)) = (&self.burn, self.remove_answer.get()) else {
            return;
        };
        for answer in burn.awaiting_removal().unwrap_or_default() {
            let gone = remove(&answer)
                && burn
                    .mark_discarded(&answer.request_id, &answer.thread_id, now_ms)
                    .is_ok();
            if !gone {
                tracing::warn!(request_id = %answer.request_id, "a secret from a revoked device was not removed yet; its scope stays blocked");
            }
        }
    }
}
