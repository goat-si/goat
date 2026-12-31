//! One connection of the carrier: the Noise handshake, the check of the browser's identity, and the frames between the
//! browser and the broker.

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{Sink, SinkExt as _, Stream, StreamExt as _};
use goat2_pen_proto::identity::{base32_id, encode_b64url, fill_random};
use goat2_pen_proto::noise::{
    CipherState, KIND_JOIN, KIND_SESSION, MAX_FIRST_MESSAGE, MAX_PLAINTEXT, NoiseSession, PqMode,
    ResponderHandshake,
};
use goat2_pen_proto::wire::ChannelTag;
use serde::Deserialize;
use tokio::sync::OwnedSemaphorePermit;
use zeroize::Zeroizing;

use super::{Closed, MAX_BROWSERS, Outgoing, PairedBrowser, WsBridge, lock};
use crate::chrome_bridge::auth::{
    AuthError, HelloFrame, PAIR_STORE_FILENAME, parse_pre_auth_frame, validate_hello,
};
use crate::chrome_bridge::broker::now_unix_ms;
use crate::chrome_bridge::framing::{read_frame_async, write_frame_async};
use crate::chrome_bridge::installer::BridgeChannel;
use crate::chrome_bridge::shim::connect_and_auth_ipc;
use crate::chrome_bridge::{
    MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES, MAX_PRE_AUTH_FRAME_BYTES,
};

const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_FAILURES_PER_MINUTE: u32 = 30;
const PAIR: u8 = 0x10;
/// Flag of a record that holds [WsBridge::set_route]'s JSON, null while there is none, or [NO_ROUTE]. Frames have 0 and 1.
const ROUTE: u8 = 2;
/// The browser has no way here over Pen until it is told another: remote use is off, or the browser was removed.
const NO_ROUTE: &str = "false";
const STREAM: &str = "chrome";
const PROFILE_PREFIX: usize = 8;

impl WsBridge {
    /// Serves one connection of `extension_id` until it ends. `waiting` is its place among unproved connections. One that
    /// came over Pen names the browser Pen `admitted`: it has to prove that browser's key, and cannot pair.
    pub async fn serve<S, R>(
        self: &Arc<Self>,
        extension_id: &str,
        admitted: Option<&str>,
        deadline: tokio::time::Instant,
        waiting: OwnedSemaphorePermit,
        mut tx: S,
        mut rx: R,
    ) where
        S: Sink<Outgoing> + Unpin + Send,
        R: Stream<Item = Vec<u8>> + Unpin + Send,
    {
        let why = self
            .run(extension_id, admitted, deadline, waiting, &mut tx, &mut rx)
            .await;
        tracing::info!(reason = ?why, "chrome websocket carrier connection ended");
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, tx.send(Outgoing::Close(why))).await;
    }

    async fn run<S, R>(
        self: &Arc<Self>,
        extension_id: &str,
        admitted: Option<&str>,
        deadline: tokio::time::Instant,
        waiting: OwnedSemaphorePermit,
        tx: &mut S,
        rx: &mut R,
    ) -> Closed
    where
        S: Sink<Outgoing> + Unpin + Send,
        R: Stream<Item = Vec<u8>> + Unpin + Send,
    {
        if self.too_many_failures(admitted, false) {
            return Closed::Busy;
        }
        let mut state = self.state.subscribe();
        let (epoch, run) = match &*state.borrow_and_update() {
            state if state.enabled && (state.remote || admitted.is_none()) => {
                (state.epoch, state.run(admitted.is_some()))
            }
            _ => return Closed::Removed,
        };
        let opening = async {
            let (session, pairing) = self.handshake(extension_id, admitted, tx, rx).await?;
            let mut incoming = Incoming {
                rx,
                cipher: session.recv,
            };
            let hello = incoming.frame(MAX_PRE_AUTH_FRAME_BYTES).await?;
            let since = pairing.then_some(epoch);
            let browser = self
                .admit(extension_id, &session.remote_static, since, &hello)
                .await?;
            Ok((browser, hello, incoming, session.send))
        };
        let opened = tokio::time::timeout_at(deadline, opening)
            .await
            .unwrap_or(Err(Closed::Timeout));
        let (browser, hello, incoming, mut cipher) = match opened {
            Ok(opened) => opened,
            Err(why) => {
                self.too_many_failures(admitted, true);
                return why;
            }
        };
        let Ok(_session) = self.sessions.try_acquire() else {
            return Closed::Busy;
        };
        drop(waiting);
        let gone = state.wait_for(|state| !state.admits(run, &browser, admitted.is_some()));
        tokio::select! {
            biased;
            _ = gone => {}
            why = self.relay(extension_id, hello, incoming, &mut cipher, tx) => return why,
        }
        // Anything on the local port can send a close code, so the browser forgets this host's address only for this.
        if let Ok(record) = cipher.encrypt_record(&[&[ROUTE], NO_ROUTE.as_bytes()].concat()) {
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, send(tx, record)).await;
        }
        Closed::Removed
    }

    /// Counted for each browser over Pen, so that none can lock out another or this machine.
    fn too_many_failures(&self, admitted: Option<&str>, failed: bool) -> bool {
        let mut failures = lock(&self.failures);
        failures.retain(|_, (since, _)| since.elapsed() < Duration::from_secs(60));
        let from = admitted.map(str::to_owned);
        let (_, count) = failures.entry(from).or_insert((Instant::now(), 0));
        *count += u32::from(failed);
        *count >= MAX_FAILURES_PER_MINUTE
    }

    /// The Noise session, and whether it came from a pairing code.
    async fn handshake<S, R>(
        &self,
        extension_id: &str,
        admitted: Option<&str>,
        tx: &mut S,
        rx: &mut R,
    ) -> Result<(NoiseSession, bool), Closed>
    where
        S: Sink<Outgoing> + Unpin,
        R: Stream<Item = Vec<u8>> + Unpin,
    {
        let mut first = small_message(rx).await?;
        let mut psk = None;
        if first.first() == Some(&PAIR) && admitted.is_none() {
            let (share, key) = self.answer_pairing(extension_id, &first[1..])?;
            psk = Some(key);
            send(tx, [&[PAIR], share.as_slice()].concat()).await?;
            first = small_message(rx).await?;
        }
        // The responder ignores the psk for any other kind, which would pair a peer that never knew the code.
        let kind = if psk.is_some() {
            KIND_JOIN
        } else {
            KIND_SESSION
        };
        if first.first() != Some(&kind) {
            return Err(Closed::Protocol);
        }
        let channel = match BridgeChannel::for_data_dir(&self.data_dir) {
            BridgeChannel::Stable => ChannelTag::Release,
            BridgeChannel::Dev => ChannelTag::Dev,
        };
        let responder = ResponderHandshake::read_message1(
            channel,
            &self.identity,
            &format!("chrome-ws:{extension_id}"),
            &first,
            PqMode::Prefer,
        )
        .map_err(|_| Closed::Protocol)?;
        if responder.payload.stream != STREAM {
            return Err(Closed::Protocol);
        }
        let id = base32_id(&responder.remote_static);
        if admitted.is_some_and(|admitted| admitted != id) {
            return Err(Closed::NotPaired);
        }
        let paired = |b: &PairedBrowser| b.id == id && b.extension_id == extension_id;
        if psk.is_none() && !self.state.borrow().browsers.iter().any(paired) {
            return Err(Closed::NotPaired);
        }
        let mut ephemeral = Zeroizing::new([0u8; 32]);
        fill_random(ephemeral.as_mut()).map_err(|_| Closed::Protocol)?;
        let confirmations = if responder.offered_pq { 2 } else { 1 };
        let pairing = psk.is_some();
        let (reply, pending) = responder
            .write_message2(psk.map(|psk| *psk), *ephemeral, None)
            .map_err(|_| Closed::Protocol)?;
        send(tx, reply).await?;
        let mut records = Vec::new();
        for _ in 0..confirmations {
            records.push(small_message(rx).await?);
        }
        let records: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
        let session = pending.confirm(&records).map_err(|_| Closed::Protocol)?;
        Ok((session, pairing))
    }

    /// Checks the first hello against the paired record, or stores a new pairing that began at epoch `since`. Keeps every
    /// browser off the profile keys of the others.
    async fn admit(
        self: &Arc<Self>,
        extension_id: &str,
        key: &[u8; 32],
        since: Option<u64>,
        hello: &[u8],
    ) -> Result<PairedBrowser, Closed> {
        let hello: HelloFrame = parse_pre_auth_frame(hello).map_err(|_| Closed::Protocol)?;
        validate_hello(&hello, Some(extension_id)).map_err(|err| match err {
            AuthError::ExtensionUpdateRequired { .. } | AuthError::HostUpdateRequired { .. } => {
                Closed::Version
            }
            _ => Closed::Protocol,
        })?;
        let browser = PairedBrowser {
            id: base32_id(key),
            extension_id: extension_id.to_owned(),
            noise_pub: encode_b64url(key),
            instance_id: hello.instance_id,
            paired_at_ms: now_unix_ms(),
        };
        let Some(since) = since else {
            let known = self.state.borrow().browsers.iter().any(|b| b.is(&browser));
            return if known {
                Ok(browser)
            } else {
                Err(Closed::NotPaired)
            };
        };
        let (bridge, pairing) = (self.clone(), browser.clone());
        // Off the async threads: a durable write can take seconds.
        let stored =
            tokio::task::spawn_blocking(move || bridge.store_pairing(since, &pairing)).await;
        match stored {
            Ok(Ok(true)) => Ok(browser),
            Ok(Ok(false)) if self.state.borrow().epoch != since => Err(Closed::Removed),
            Ok(Ok(false)) => Err(Closed::NotPaired),
            _ => Err(Closed::BridgeDown),
        }
    }

    fn store_pairing(&self, since: u64, browser: &PairedBrowser) -> io::Result<bool> {
        let profile = &browser.instance_id[..PROFILE_PREFIX];
        let own = format!("{}:{}", browser.extension_id, browser.instance_id);
        let native = known_profiles(&self.data_dir)?;
        let instance = |known: &str| {
            known
                .split(':')
                .nth(1)
                .is_some_and(|i| i.starts_with(profile))
        };
        if native.iter().any(|known| *known != own && instance(known)) {
            return Ok(false);
        }
        self.extend(since, |state| {
            let mut others = state.browsers.iter().filter(|b| b.id != browser.id);
            let full = others.clone().count() >= MAX_BROWSERS;
            if !state.enabled || full || others.any(|b| b.instance_id.starts_with(profile)) {
                return false;
            }
            state.browsers.retain(|b| b.id != browser.id);
            state.browsers.push(browser.clone());
            true
        })
    }

    async fn relay<S, R>(
        &self,
        extension_id: &str,
        hello: Vec<u8>,
        mut incoming: Incoming<'_, R>,
        cipher: &mut CipherState,
        tx: &mut S,
    ) -> Closed
    where
        S: Sink<Outgoing> + Unpin,
        R: Stream<Item = Vec<u8>> + Unpin,
    {
        let origin = format!("chrome-extension://{extension_id}/");
        let Ok(broker) = connect_and_auth_ipc(&self.data_dir, &origin).await else {
            return Closed::BridgeDown;
        };
        let (from_broker, mut to_broker) = tokio::io::split(broker);
        // A stream keeps a frame that is half read when the route changes.
        let frames = futures_util::stream::unfold(from_broker, |mut broker| async {
            let frame = read_frame_async(&mut broker, MAX_HOST_FRAME_BYTES).await;
            frame.ok().map(|frame| (frame, broker))
        });
        let mut route = self.route.subscribe();
        route.mark_changed();
        let up = async {
            let mut frame = hello;
            loop {
                if write_frame_async(&mut to_broker, &frame, MAX_CLIENT_FRAME_BYTES)
                    .await
                    .is_err()
                {
                    // The broker closed. What it said last is still on its way through `down`.
                    return std::future::pending().await;
                }
                frame = match incoming.frame(MAX_CLIENT_FRAME_BYTES).await {
                    Ok(frame) => frame,
                    Err(why) => return why,
                };
            }
        };
        let down = async {
            tokio::pin!(frames);
            loop {
                let records: Vec<Vec<u8>> = tokio::select! {
                    biased;
                    Ok(()) = route.changed() => {
                        let route = route.borrow_and_update().clone();
                        let remote = self.state.borrow().remote;
                        // Null is not now.
                        let route = if remote { route.unwrap_or("null".into()) } else { NO_ROUTE.into() };
                        vec![[&[ROUTE], route.as_bytes()].concat()]
                    }
                    frame = frames.next() => {
                        let Some(frame) = frame else {
                            return Closed::Ended;
                        };
                        let mut parts = frame.chunks(MAX_PLAINTEXT - 1).peekable();
                        std::iter::from_fn(|| {
                            let part = parts.next()?;
                            Some([&[u8::from(parts.peek().is_none())], part].concat())
                        })
                        .collect()
                    }
                };
                for record in records {
                    let Ok(record) = cipher.encrypt_record(&record) else {
                        return Closed::Protocol;
                    };
                    if let Err(why) = send(tx, record).await {
                        return why;
                    }
                }
            }
        };
        tokio::select! {
            why = up => why,
            why = down => why,
        }
    }
}

struct Incoming<'a, R> {
    rx: &'a mut R,
    cipher: CipherState,
}

impl<R: Stream<Item = Vec<u8>> + Unpin> Incoming<'_, R> {
    /// The next whole frame: records with flag 0 continue, flag 1 ends it.
    async fn frame(&mut self, max: usize) -> Result<Vec<u8>, Closed> {
        let mut frame = Vec::new();
        loop {
            let record = self.rx.next().await.ok_or(Closed::Ended)?;
            let plain = self
                .cipher
                .decrypt_record(&record)
                .map_err(|_| Closed::Protocol)?;
            let (last, part) = match plain.split_first() {
                Some((0, part)) if !part.is_empty() => (false, part),
                Some((1, part)) => (true, part),
                _ => return Err(Closed::Protocol),
            };
            if frame.len() + part.len() > max {
                return Err(Closed::Protocol);
            }
            frame.extend_from_slice(part);
            if last && frame.is_empty() {
                return Err(Closed::Protocol);
            }
            if last {
                return Ok(frame);
            }
        }
    }
}

async fn small_message<R: Stream<Item = Vec<u8>> + Unpin>(rx: &mut R) -> Result<Vec<u8>, Closed> {
    let message = rx.next().await.ok_or(Closed::Ended)?;
    if message.len() > MAX_FIRST_MESSAGE {
        Err(Closed::Protocol)
    } else {
        Ok(message)
    }
}

async fn send<S: Sink<Outgoing> + Unpin>(tx: &mut S, message: Vec<u8>) -> Result<(), Closed> {
    match tokio::time::timeout(SEND_TIMEOUT, tx.send(Outgoing::Message(message))).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(Closed::Ended),
        Err(_) => Err(Closed::Timeout),
    }
}

/// Every `extensionId:instanceId` the broker has paired. Read here because the broker's store moves a corrupt file aside.
fn known_profiles(data_dir: &Path) -> io::Result<Vec<String>> {
    #[derive(Deserialize)]
    struct Pairs {
        pairs: std::collections::HashMap<String, serde::de::IgnoredAny>,
    }
    match std::fs::read(data_dir.join("chrome-bridge").join(PAIR_STORE_FILENAME)) {
        Ok(raw) => Ok(serde_json::from_slice::<Pairs>(&raw)?
            .pairs
            .into_keys()
            .collect()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
