//! Revocation signals for open physical iOS sockets: one service-wide channel (shutdown and
//! agent-wide revocation) and one per device (pause, control off, unplug), so ending one device's
//! sessions never closes another device's.
use std::{collections::HashMap, sync::Mutex};

use tokio::sync::watch::{self, error::RecvError};

/// What an open socket watches. It ends on the first signal of either channel.
#[derive(Debug)]
pub struct Revocations {
    global: watch::Receiver<u64>,
    device: watch::Receiver<u64>,
}

impl Revocations {
    pub(crate) async fn changed(&mut self) -> Result<(), RecvError> {
        tokio::select! {
            biased;
            res = self.global.changed() => res,
            res = self.device.changed() => res,
        }
    }

    pub(crate) fn has_changed(&self) -> Result<bool, RecvError> {
        Ok(self.global.has_changed()? || self.device.has_changed()?)
    }
}

pub(super) struct RevocationHub {
    global: watch::Sender<u64>,
    devices: Mutex<HashMap<String, watch::Sender<u64>>>,
}

impl RevocationHub {
    pub(super) fn new() -> Self {
        Self {
            global: watch::channel(0).0,
            devices: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub(super) fn for_test() -> (Self, Revocations) {
        let hub = Self::new();
        let revocations = hub.subscribe("TEST");
        (hub, revocations)
    }

    /// Watches both channels for the canonical `udid`. A device's sender is created once and never
    /// replaced, so a receiver cannot outlive the channel that would end it.
    pub(super) fn subscribe(&self, udid: &str) -> Revocations {
        let device = self
            .devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(udid.to_owned())
            .or_insert_with(|| watch::channel(0).0)
            .subscribe();
        Revocations {
            global: self.global.subscribe(),
            device,
        }
    }

    pub(super) fn subscribe_all(&self) -> watch::Receiver<u64> {
        self.global.subscribe()
    }

    pub(super) fn revoke_all(&self) {
        self.global.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Ends one device's sockets. Without a sender nobody ever subscribed, so nothing is open.
    pub(super) fn revoke_device(&self, udid: &str) {
        if let Some(tx) = self
            .devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(udid)
        {
            tx.send_modify(|n| *n = n.wrapping_add(1));
        }
    }
}
