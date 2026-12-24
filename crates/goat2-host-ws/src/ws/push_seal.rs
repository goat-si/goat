//! `push_seal_key` (capability push_seal/1): a paired phone gets the key this host seals its pushes with. The key
//! travels only here, on the phone's own end-to-end encrypted socket; the push relay never sees it.

use super::{Tx, error, phone::PhoneSession, send};
use goat2_contracts::HostFrame;
use goat2_host_ports::push::seal_store::{SealPhone, SealRequest, SealStore, SealStoreError};
use std::sync::Arc;

/// The frame's fields.
pub(super) struct Ask {
    pub(super) req_id: String,
    pub(super) account_id: String,
    pub(super) device_id: String,
    pub(super) known_kid: Option<String>,
    pub(super) disable: bool,
}

/// Answers one request. Only a phone on this host's phone list may ask: a verified browser of the account and a
/// temporary web session have no push registration, and the desktop UI has no use for a phone's key.
pub(super) async fn answer(
    tx: &Tx,
    store: Option<&Arc<SealStore>>,
    phone: Option<&PhoneSession>,
    ask: Ask,
) {
    let refuse =
        |code: &str, message: &str| error(tx, None, Some(ask.req_id.clone()), code, message);
    let (Some(store), Some((phone, target))) = (store, phone.and_then(PhoneSession::seal_phone))
    else {
        return refuse("not_available", "this connection has no sealed pushes");
    };
    if target.account_id != ask.account_id {
        return refuse(
            "bad_frame",
            "accountId is not the account of this host's pushes",
        );
    }
    let (store, account, device, kid, disable) = (
        store.clone(),
        ask.account_id.clone(),
        ask.device_id.clone(),
        ask.known_kid.clone(),
        ask.disable,
    );
    let environment = target.environment_id.clone();
    let made = tokio::task::spawn_blocking(move || {
        store.provision(
            SealPhone {
                id: &phone.id,
                noise_pub: &phone.noise_pub,
            },
            SealRequest {
                environment_id: &environment,
                account_id: &account,
                device_id: &device,
                known_kid: kid.as_deref(),
                disable,
            },
        )
    })
    .await;
    match made {
        Ok(Ok(key)) => send(
            tx,
            HostFrame::PushSealKey {
                req_id: ask.req_id,
                environment_id: target.environment_id,
                account_id: ask.account_id,
                device_id: ask.device_id,
                key_epoch: key.key_epoch,
                kid: key.kid,
                push_seal_key: key.push_seal_key,
                confirmed: key.confirmed,
            },
        ),
        Ok(Err(e @ SealStoreError::BadDevice)) => refuse("bad_frame", &e.to_string()),
        Ok(Err(e @ (SealStoreError::Taken | SealStoreError::Full))) => {
            refuse("conflict", &e.to_string());
        }
        Ok(Err(e)) => refuse("store_error", &e.to_string()),
        Err(_) => refuse("store_error", "push keys are not available now"),
    }
}
