//! Listing, attaching, reading, writing and resizing this host's terminals.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::super::client::HcError;
use super::attach::{AttachTask, attach_task};
use super::{
    AttachHandle, Attached, LABEL_DATA, LABEL_THREAD, Subscription, TerminalCursor, TerminalError,
    TerminalEvent, TerminalInfo, TerminalRead, TerminalService, Viewer, brain_holds, check_address,
    queue_resize_frame,
};

impl TerminalService {
    /// This host's terminals for a thread, live and finished.
    pub async fn list(&self, thread_id: &str) -> Result<Vec<TerminalInfo>, TerminalError> {
        let client = self.client().await?;
        let result = client
            .call(
                "terminal.list",
                json!({"all": true, "labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label}}),
            )
            .await?;
        // The core filters by labels; check again so a core that does not still never hands out others.
        Ok(result
            .get("terminals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|r| self.owner.info(r))
            .filter(|t| t.thread_id == thread_id)
            .collect())
    }

    pub(super) fn registered(&self, address: &str) -> Option<Arc<Attached>> {
        self.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .attached
            .get(address)
            .filter(|a| a.ready.load(Ordering::Acquire))
            .cloned()
    }

    /// The attach for a terminal: the live one, else a new one (new epoch). An ended attach is reused
    /// only while the core says the terminal is not live; its buffer stays readable.
    pub(super) async fn attach(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Arc<Attached>, TerminalError> {
        check_address(address)?;
        let client = self.client().await?;
        // Ownership is checked on every subscribe, not only on the first attach.
        let info = match self.owned_record(&client, address).await {
            Ok(info) => Some(info),
            Err(TerminalError::Core(HcError::Rpc { kind, .. })) if kind == "not_found" => None,
            Err(e) => {
                if matches!(e, TerminalError::NotOwned(_)) {
                    self.registry
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .revoke(address);
                }
                return Err(e);
            }
        };
        if let Some(found) = self.registered(address) {
            // The core can close a stream while the terminal lives on (a kept terminal whose program
            // was lost gets a new shell; a remote relay that cannot resume; a lost connection): attach
            // again whenever the core says the terminal is live.
            let live = info.as_ref().is_some_and(|i| i.live);
            if found.exited().is_none() || !live {
                return Ok(found);
            }
        }
        let Some(info) = info else {
            return Err(TerminalError::Core(HcError::Rpc {
                kind: "not_found".into(),
                message: format!("no terminal {address}"),
                hint: None,
            }));
        };
        // The attach runs in its own task so a cancelled caller never strands a core channel.
        let task = tokio::spawn(attach_task(AttachTask {
            client,
            address: address.to_string(),
            thread_id: info.thread_id,
            cwd: info.cwd,
            cols,
            rows,
            owner: self.owner.clone(),
            registry: self.registry.clone(),
            attaching: self.attaching.clone(),
            epoch: self.next_epoch.fetch_add(1, Ordering::Relaxed),
            history_lines: self.config.history_lines,
            history_bytes: self.config.history_bytes,
            suspend_policy: self.suspend_policy.clone(),
        }));
        task.await
            .map_err(|e| TerminalError::Core(HcError::Protocol(format!("attach task: {e}"))))?
    }

    /// Attaches if needed, then the buffered output from `from` (the retained start when `None` or when
    /// the cursor belongs to another attach, up to `max_bytes`) and the live events after it, taken
    /// together so nothing is missed or repeated.
    pub async fn subscribe(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<Subscription, TerminalError> {
        let attached = self.attach(address, cols, rows).await?;
        let mut state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Counted before the read, so the read's wake does not arm the idle timer.
        let viewer = Viewer::new(attached.clone(), &mut state);
        Ok(Subscription {
            read: attached.read_locked(&mut state, from, max_bytes),
            exited: state.exited.clone(),
            events: attached.events.subscribe(),
            grid: state.grid_now(),
            attach: AttachHandle(Arc::new(viewer)),
        })
    }

    /// The core's record of a terminal this host owns.
    pub async fn record(&self, address: &str) -> Result<TerminalInfo, TerminalError> {
        let client = self.client().await?;
        self.owned_record(&client, address).await
    }

    /// More buffered output from a cursor (after a lagged subscription, or a large replay).
    pub fn read(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
    ) -> Result<TerminalRead, TerminalError> {
        let attached = self
            .registered(address)
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        Ok(attached.read(from, max_bytes))
    }

    /// Read buffered output for MCP `terminal.read` without resizing an already-attached terminal
    /// (attaches with the terminal's current dimensions only when not yet attached), returning the
    /// read plus the buffer's current end position.
    pub async fn read_for_mcp(
        &self,
        address: &str,
        from: Option<TerminalCursor>,
        max_bytes: usize,
        cols: u16,
        rows: u16,
    ) -> Result<(TerminalRead, u64), TerminalError> {
        let attached = match self.registered(address) {
            Some(attached) => attached,
            None => self.attach(address, cols.max(1), rows.max(1)).await?,
        };
        let mut state = attached
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let end_position = state.history.position();
        Ok((
            attached.read_locked(&mut state, from, max_bytes),
            end_position,
        ))
    }

    /// Send bytes to an agent-owned terminal (attaching at its current dimensions if needed).
    pub async fn write_for_mcp(
        &self,
        address: &str,
        bytes: &[u8],
        cols: u16,
        rows: u16,
    ) -> Result<(), TerminalError> {
        let attached = match self.registered(address) {
            Some(attached) => attached,
            None => self.attach(address, cols.max(1), rows.max(1)).await?,
        };
        if attached.revoked.load(Ordering::Acquire) {
            return Err(TerminalError::NotOwned(address.to_string()));
        }
        if attached.exited().is_some() {
            return Err(TerminalError::Ended(address.to_string()));
        }
        brain_holds()?;
        attached.client.send_input(attached.channel, bytes).await?;
        Ok(())
    }

    /// v1 `terminal.clear` (Manager.ts:2762-2789 @ 916b5ccc1b2): a terminal this host owns, live or
    /// ended, drops its buffered output, as v1's history.clear() (positions from 0, a new generation:
    /// here a new cursor epoch, so every view and every older cursor reads a reset). Nothing reaches
    /// the program, as in v1. herdr-core keeps its own scrollback: an attach made later (a host
    /// restart, a lost core connection) paints that again.
    pub async fn clear(&self, address: &str) -> Result<(), TerminalError> {
        let client = self.client().await?;
        self.owned_record(&client, address).await?;
        brain_holds()?;
        {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = gens.entry(address.to_owned()).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        if let Some(attached) = self.registered(address) {
            let mut state = attached
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.history.clear();
            state.epoch = self.next_epoch.fetch_add(1, Ordering::Relaxed);
            let at = TerminalCursor {
                epoch: state.epoch,
                position: state.history.position(),
            };
            let _ = attached.events.send(TerminalEvent::Cleared { at });
        }
        Ok(())
    }

    pub(super) fn live(&self, address: &str) -> Result<Arc<Attached>, TerminalError> {
        let attached = self
            .registered(address)
            .filter(|a| !a.revoked.load(Ordering::Acquire))
            .ok_or_else(|| TerminalError::NotAttached(address.to_string()))?;
        if attached.exited().is_some() {
            return Err(TerminalError::Ended(address.to_string()));
        }
        Ok(attached)
    }

    /// Keys or pasted text (terminal-encoded bytes) for an attached terminal.
    pub async fn write(&self, address: &str, bytes: &[u8]) -> Result<(), TerminalError> {
        let attached = self.live(address)?;
        attached.client.send_input(attached.channel, bytes).await?;
        Ok(())
    }

    pub async fn write_guarded(
        &self,
        address: &str,
        bytes: &[u8],
        allow: super::super::client::FrameGuard,
    ) -> Result<(), TerminalError> {
        if !allow() {
            return Ok(());
        }
        let attached = self.live(address)?;
        attached
            .client
            .send_input_guarded(attached.channel, bytes, Some(allow))
            .await?;
        Ok(())
    }

    pub async fn resize(&self, address: &str, cols: u16, rows: u16) -> Result<(), TerminalError> {
        let attached = self.live(address)?;
        queue_resize_frame(attached, (cols, rows), None).await
    }

    pub async fn resize_guarded(
        &self,
        address: &str,
        cols: u16,
        rows: u16,
        allow: super::super::client::FrameGuard,
    ) -> Result<(), TerminalError> {
        if !allow() {
            return Ok(());
        }
        let attached = self.live(address)?;
        queue_resize_frame(attached, (cols, rows), Some(allow)).await
    }
}
