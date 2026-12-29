//! Whether secrets of a scope may be used, given who sent the sealed answers in it.
//!
//! A value from a phone or machine that was revoked must not be used any more. The phone list and the Pen snapshot say
//! who is revoked, so after a start the values of a source stay blocked until its list was read and compared.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{BurnedRequest, IntakeError, RevokedSource, SecretIntake};

/// Removes the stored answer and its delivered file. True when neither exists any more.
pub type RemoveAnswer = Box<dyn Fn(&BurnedRequest) -> bool + Send + Sync>;

/// Which lists were compared since the start. Both begin as not compared, and a failure sets them back.
#[derive(Default)]
pub(super) struct Compared {
    phones: AtomicBool,
    nodes: AtomicBool,
    /// The phones of this machine, from the last list that could be read.
    listed: Mutex<Option<BTreeSet<String>>>,
    /// The machines of the mesh, from the last snapshot.
    members: Mutex<Option<BTreeSet<String>>>,
    /// The list whose comparison failed, to be compared again. Held during a comparison, so an older list never
    /// comes after a newer one.
    failed_phones: Mutex<Option<BTreeSet<String>>>,
    failed_nodes: Mutex<Option<BTreeSet<String>>>,
}

type HeldList<'a> = MutexGuard<'a, Option<BTreeSet<String>>>;

fn hold(list: &Mutex<Option<BTreeSet<String>>>) -> HeldList<'_> {
    list.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SecretIntake {
    /// Refuses while the scope may hold a value from a revoked source. Reads the disk.
    pub fn check_scope(&self, scope: &str, now_ms: i64) -> Result<(), IntakeError> {
        let Some(burn) = &self.burn else {
            return match self.unopened_since {
                Some(last) if super::burn::may_be_stored(last, now_ms) => {
                    Err(IntakeError::SourceUnknown)
                }
                _ => Ok(()),
            };
        };
        let phones = self.compared.phones.load(Ordering::SeqCst);
        let nodes = self.compared.nodes.load(Ordering::SeqCst);
        match burn.is_blocked(scope, phones, nodes, now_ms) {
            Ok(false) => Ok(()),
            Ok(true) | Err(_) => Err(IntakeError::SourceUnknown),
        }
    }

    /// Compares with this machine's phones now and after every change of their list.
    pub fn watch_phones(self: &Arc<Self>, phones: &crate::phones::Phones) {
        let intake = Arc::downgrade(self);
        phones.on_list_change(Box::new(move |listed| {
            if let Some(intake) = intake.upgrade() {
                let now_ms = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis());
                intake.compare_phones(listed, i64::try_from(now_ms).unwrap_or(i64::MAX));
            }
        }));
    }

    /// Compares with the phones of this machine. None: the list could not be read, which says nothing about who was
    /// removed. Call it after the start and after every change of the list.
    pub fn compare_phones(&self, listed: Option<&BTreeSet<String>>, now_ms: i64) {
        let mut failed = hold(&self.compared.failed_phones);
        *hold(&self.compared.listed) = listed.cloned();
        *failed = listed.cloned();
        match listed {
            Some(_) => self.compare_failed_phones(&mut failed, now_ms),
            None => self.compared.phones.store(false, Ordering::SeqCst),
        }
        drop(failed);
        self.remove_revoked_now(now_ms);
    }

    fn compare_failed_phones(&self, failed: &mut HeldList<'_>, now_ms: i64) {
        let (Some(listed), Some(burn)) = (failed.as_ref(), &self.burn) else {
            **failed = None;
            return;
        };
        // First, because it waits for an answer that is being taken: its row is then among the sources, and later
        // answers see the new list.
        self.drop_offers(|slot| slot.node.is_some() || listed.contains(&slot.device));
        let done = burn.phone_sources().and_then(|sources| {
            sources
                .difference(listed)
                .try_for_each(|id| self.revoke(RevokedSource::Device(id), now_ms).map(|_| ()))
        });
        self.compared.phones.store(done.is_ok(), Ordering::SeqCst);
        if done.is_ok() {
            **failed = None;
        }
    }

    /// Compares with the machines of this mesh, from a fresh Pen snapshot. One that was revoked or belongs to another
    /// mesh is not among them.
    pub fn compare_nodes(&self, members: &BTreeSet<String>, now_ms: i64) {
        let mut failed = hold(&self.compared.failed_nodes);
        *self.members() = Some(members.clone());
        *failed = Some(members.clone());
        self.compare_failed_nodes(&mut failed, now_ms);
        drop(failed);
        self.remove_revoked_now(now_ms);
    }

    fn compare_failed_nodes(&self, failed: &mut HeldList<'_>, now_ms: i64) {
        let (Some(members), Some(burn)) = (failed.as_ref(), &self.burn) else {
            **failed = None;
            return;
        };
        self.drop_offers(|slot| slot.node.as_ref().is_none_or(|node| members.contains(node)));
        let done = burn.node_sources().and_then(|sources| {
            sources
                .difference(members)
                .try_for_each(|id| self.revoke(RevokedSource::Node(id), now_ms).map(|_| ()))
        });
        self.compared.nodes.store(done.is_ok(), Ordering::SeqCst);
        if done.is_ok() {
            **failed = None;
        }
    }

    /// The Pen session ended, so nobody would hear of a revoke any more.
    pub fn forget_nodes(&self) {
        *hold(&self.compared.failed_nodes) = None;
        self.compared.nodes.store(false, Ordering::SeqCst);
    }

    /// Whether the last list, if it could be read, has this phone.
    pub(super) fn may_be_listed(&self, phone: &str) -> bool {
        let listed = hold(&self.compared.listed);
        listed.as_ref().is_none_or(|all| all.contains(phone))
    }

    /// Whether the last snapshot, if there was one, has this machine.
    pub(super) fn may_be_member(&self, node: &str) -> bool {
        self.members().as_ref().is_none_or(|all| all.contains(node))
    }

    /// Strict trust check for a kept value's persisted `(source_device, source_node)` (closes the
    /// over-25h lost-ledger gap): fails closed unless the relevant list has been compared since
    /// boot AND still contains the source.
    pub fn is_source_trusted(&self, device: &str, node: Option<&str>) -> bool {
        if device.trim().is_empty() {
            return false;
        }
        match node {
            Some(node_id) => {
                self.compared.nodes.load(Ordering::SeqCst)
                    && self
                        .members()
                        .as_ref()
                        .is_some_and(|all| all.contains(node_id))
            }
            None => {
                self.compared.phones.load(Ordering::SeqCst)
                    && hold(&self.compared.listed)
                        .as_ref()
                        .is_some_and(|all| all.contains(device))
            }
        }
    }

    /// True only when the relevant trust list has been compared since boot AND explicitly no
    /// longer contains this source (safe to delete kept values and unblock their scope).
    pub fn is_source_confirmed_revoked(&self, device: &str, node: Option<&str>) -> bool {
        if device.trim().is_empty() {
            return true;
        }
        match node {
            Some(node_id) => {
                self.compared.nodes.load(Ordering::SeqCst)
                    && self
                        .members()
                        .as_ref()
                        .is_some_and(|all| !all.contains(node_id))
            }
            None => {
                self.compared.phones.load(Ordering::SeqCst)
                    && hold(&self.compared.listed)
                        .as_ref()
                        .is_some_and(|all| !all.contains(device))
            }
        }
    }

    fn members(&self) -> HeldList<'_> {
        hold(&self.compared.members)
    }

    /// Installs the removal once. Until then revoked values stay blocked.
    pub fn set_remove_answer(&self, remove: RemoveAnswer) -> bool {
        self.remove_answer.set(remove).is_ok()
    }

    /// Removes what a comparison found, and leaves the rest to [super::retry_removals].
    fn remove_revoked_now(&self, now_ms: i64) {
        if self.remove_revoked(now_ms) > 0 || self.has_failed_list() {
            self.removals.notify_one();
        }
    }

    fn has_failed_list(&self) -> bool {
        let compared = &self.compared;
        hold(&compared.failed_phones).is_some() || hold(&compared.failed_nodes).is_some()
    }

    /// Another try at everything that failed. False: something is still left.
    pub(super) fn try_again(&self, now_ms: i64) -> bool {
        self.compare_failed_phones(&mut hold(&self.compared.failed_phones), now_ms);
        self.compare_failed_nodes(&mut hold(&self.compared.failed_nodes), now_ms);
        self.remove_revoked(now_ms) == 0 && !self.has_failed_list()
    }

    /// Tries to remove every revoked value that may still be stored. Returns how many are left, at least 1 when the
    /// ledger could not be read. Without an installed removal there is nothing to try.
    pub(super) fn remove_revoked(&self, now_ms: i64) -> usize {
        let (Some(burn), Some(remove)) = (&self.burn, self.remove_answer.get()) else {
            return 0;
        };
        let Ok(answers) = burn.awaiting_removal() else {
            return 1;
        };
        let mut left = 0;
        for answer in answers {
            let gone = remove(&answer)
                && burn
                    .mark_discarded(&answer.request_id, &answer.thread_id, now_ms)
                    .is_ok();
            if !gone {
                left += 1;
                tracing::warn!(request_id = %answer.request_id, "a secret from a revoked device was not removed yet; its scope stays blocked");
            }
        }
        left
    }
}
