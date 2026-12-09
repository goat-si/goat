// HostClient layer 10: the host frame dispatcher (onFrame / applyFrame).
import { threadKey } from "../threadIdentity.ts";
import { goat2PerfHook } from "../perfHook.ts";
import { apply, presentFenced, isToolOutputFrame } from "../store.ts";
import { recordCardsReset } from "../sendTrace.ts";
import { TERMINAL_INPUT_OVERFLOW } from "../wire.ts";
import type { HostFrame, LogLine } from "../wire.ts";
import { sanitizeProviderEntries } from "../../providers/sanitize.ts";
import type { DecisionItem } from "@goat2/contracts-rs";
import { collectAcceptedClientRequestIds, isStaleCardUpdate, orderFleetMachines } from "@goat2/client";
import { MAX_INBOX_PARTS, MAX_INBOX_ITEMS, NO_STORAGE_CLEANUP, type AgentCursorFrameEvent, THREAD_STREAM_FRAMES, type ComputerUseStateSnapshot, INITIAL_COMPUTER_USE_STATE } from "./shared.ts";
import { extractUsageLedgerSnapshot, extractUsageLedgerFromCommandValue } from "./usageLedger.ts";
import { HostClientConnection } from "./connection.ts";

export abstract class HostClientFrames extends HostClientConnection {
  protected onFrame(frame: HostFrame) {
    // A refused device takes nothing from that host until it is accepted again (a late frame of the old socket).
    if (this.snapshot.accessRefused) return;
    if (frame.type === "browser_tab_owner" || frame.type === "browser_tab_owners_caught_up") {
      if (this.snapshot.state.threads[frame.threadId]?.subId !== frame.subId) return;
      if (frame.type === "browser_tab_owner") {
        if (frame.machine !== undefined) return;
        if (typeof frame.tabId !== "string" || !Number.isSafeInteger(frame.sequence) || frame.sequence < 1 || !Number.isSafeInteger(frame.generation) || frame.generation < 1 || typeof frame.owner !== "string") {
          this.clearBrowserOwners(frame.threadId);
          return;
        }
        const owners = this.browserOwners.get(frame.threadId) ?? new Map();
        const previous = owners.get(frame.tabId);
        if (previous && frame.sequence <= previous.sequence) return;
        owners.set(frame.tabId, frame); // Keep closed records as sequence watermarks until the next replay.
        this.browserOwners.set(frame.threadId, owners);
      } else {
        if (!this.browserOwners.has(frame.threadId)) this.browserOwners.set(frame.threadId, new Map());
        this.browserOwnersReady.set(frame.threadId, frame.ownerEpoch);
      }
      for (const listener of [...this.browserOwnerWatchers]) listener(frame);
      return;
    }
    if ((frame.type === "thread_caught_up" || frame.type === "thread_reset") && this.snapshot.state.threads[frame.threadId]?.subId === frame.subId) this.clearBrowserOwners(frame.threadId);
    if (frame.type === "error" && frame.subId && frame.code === "owner_stream_lagged") {
      for (const [id, view] of Object.entries(this.snapshot.state.threads)) if (view.subId === frame.subId) this.clearBrowserOwners(id);
    }
    if (this.hostStatusFeed.onFrame(frame)) return;
    if (frame.type === "error" && (frame.code === "bad_frame" || frame.code === "unknown_frame") && frame.reqId === undefined && frame.subId === undefined && this.clientSettingsReqIds.size > 0) {
      const message = frame.message ?? "";
      const rejectedType = /not a valid ([a-z_]+) frame/.exec(message)?.[1] ?? /unknown variant [`'"]([a-z_]+)[`'"]/.exec(message)?.[1];
      const named = [...this.clientSettingsReqIds].find(([, type]) => rejectedType === type);
      const sole = !rejectedType && this.pending.size === 1 ? this.clientSettingsReqIds.entries().next().value : undefined;
      const target = named ?? sole;
      if (target) {
        const [reqId] = target;
        this.clientSettingsReqIds.delete(reqId);
        const resolve = this.pending.get(reqId);
        this.pending.delete(reqId);
        resolve?.({ type: "command_result", reqId, ok: false, error: { code: "unavailable", reason: "unsupported", message: message || "Unsupported command on this host.", retryable: false } });
        return;
      }
      // An anonymous error without a command name cannot be attributed while requests overlap.
      if (!rejectedType) return;
    }
    if (frame.type === "error" && (frame.code === "bad_frame" || frame.code === "unknown_frame") && frame.reqId === undefined && frame.subId === undefined) {
      const msg = typeof frame.message === "string" ? frame.message : "";
      if (this.usageSubId !== null && msg.includes("subscribe_usage")) {
        this.usageSubId = null;
        this.set({ usageLedgerUnavailable: true });
        return;
      }
      if (this.usagePending.size > 0 && (msg.includes("query_usage") || (this.forwardReadReqIds.size === 0 && this.appearanceReqIds.size === 0 && this.fleetUpdateReqIds.size === 0))) {
        for (const [reqId, waiter] of [...this.usagePending]) {
          this.usagePending.delete(reqId);
          clearTimeout(waiter.timer);
          waiter.resolve(null);
        }
        return;
      }
    }
    if (frame.type === "error" && (frame.code === "bad_frame" || frame.code === "unknown_frame") && frame.reqId === undefined && frame.subId === undefined && this.appearanceReqIds.size > 0 && (this.clientSettingsReqIds.size === 0 || /(?:not a valid |unknown variant [`'\"])(?:read_appearance|update_appearance)/.test(frame.message ?? ""))) {
      for (const reqId of [...this.appearanceReqIds]) {
        this.appearanceReqIds.delete(reqId);
        const resolve = this.pending.get(reqId);
        if (resolve) {
          this.pending.delete(reqId);
          resolve({
            type: "command_result",
            reqId,
            ok: false,
            error: {
              code: "unavailable",
              reason: "unsupported",
              message: frame.message || "Unsupported command on this host.",
              retryable: false,
            },
          });
        }
      }
      return;
    }
    if (frame.type === "error" && frame.code === "bad_frame" && frame.reqId === undefined && frame.subId === undefined && this.fleetUpdateReqIds.size > 0) {
      const lowerMessage = (frame.message ?? "").toLowerCase();
      const matchedByCommand: string[] = [];
      for (const [reqId, commandType] of this.fleetUpdateReqIds) {
        if (lowerMessage.includes(commandType)) {
          matchedByCommand.push(reqId);
        }
      }
      const targetReqIds =
        matchedByCommand.length > 0
          ? matchedByCommand
          : this.forwardReadReqIds.size === 0
            ? [...this.fleetUpdateReqIds.keys()]
            : [];
      if (targetReqIds.length > 0) {
        for (const reqId of targetReqIds) {
          this.fleetUpdateReqIds.delete(reqId);
          const resolve = this.pending.get(reqId);
          if (resolve) {
            this.pending.delete(reqId);
            resolve({
              type: "command_result",
              reqId,
              ok: false,
              error: {
                code: "unavailable",
                reason: "unsupported",
                message: frame.message || "Unsupported command on this host.",
                retryable: false,
              },
            });
          }
        }
        return;
      }
    }
    if (frame.type === "error" && frame.code === "bad_frame" && frame.reqId === undefined && frame.subId === undefined && this.forwardReadReqIds.size > 0 && (this.clientSettingsReqIds.size === 0 || /(?:not a valid |unknown variant [`'\"])(?:rescan_global_skills|list_desktop_apps)/.test(frame.message ?? ""))) {
      for (const reqId of [...this.forwardReadReqIds]) {
        this.forwardReadReqIds.delete(reqId);
        const resolve = this.pending.get(reqId);
        if (resolve) {
          this.pending.delete(reqId);
          resolve({
            type: "command_result",
            reqId,
            ok: false,
            error: {
              code: "unavailable",
              reason: "unsupported",
              message: frame.message || "Unsupported command on this host.",
              retryable: false,
            },
          });
        }
      }
      return;
    }
    // Another machine's cleanup feed (its own subIds) first: the local branches below take every cleanup frame.
    if (this.remoteStorage.handleFrame(frame)) return;
    if (frame.type === "storage_cleanup_report") {
      if (frame.subId === this.cleanupSubId) this.setCleanupFeed({ ready: true, report: frame.report ?? null, run: this.cleanupFeed.run ?? null });
      return;
    }
    if (frame.type === "storage_cleanup_run") {
      if (frame.subId !== this.cleanupSubId) return;
      this.cleanupRunHighest = Math.max(this.cleanupRunHighest, frame.run.number);
      if (frame.run.state !== "running") {
        this.cleanupRunEnds.delete(frame.run.runId);
        this.cleanupRunEnds.set(frame.run.runId, frame.run);
        for (const id of this.cleanupRunEnds.keys()) {
          if (this.cleanupRunEnds.size <= 32) break;
          this.cleanupRunEnds.delete(id);
        }
      }
      this.setCleanupFeed({ ready: true, report: this.cleanupFeed.report, run: frame.run });
      return;
    }
    if (frame.type === "error" && frame.subId && frame.subId === this.cleanupSubId) {
      // The host refused the subscription (not_available until P5-W's slices): it is gone, so nothing to unsubscribe.
      this.cleanupSubId = null;
      this.resetCleanupRuns();
      this.setCleanupFeed(NO_STORAGE_CLEANUP);
      return;
    }
    if ((frame.type === "page" || frame.type === "error") && frame.reqId !== undefined) {
      const waiter = this.agentPages.get(frame.reqId);
      if (waiter) {
        this.agentPages.delete(frame.reqId);
        clearTimeout(waiter.timer);
        if (frame.type === "page") waiter.resolve?.(frame);
        else waiter.reject?.(new Error(frame.message || frame.code));
        return;
      }
    }
    if ((frame.type === "card_changed" || frame.type === "card_removed") && frame.subId === this.snapshot.state.cardsSubId) {
      const full = this.fullSync !== null && this.fullSync.subId === frame.subId ? this.fullSync : null;
      if (frame.type === "card_removed") {
        const removed = threadKey(frame.threadId, frame.machine);
        this.replayKnownUnfenced.delete(removed);
        this.writeCard(removed, null);
        return;
      }
      const key = threadKey(frame.card.id, frame.card.machine);
      const prev = (this.cardDraft?.cards ?? this.snapshot.state.cards)[key];
      if (full) full.cards.add(key);
      // A no-cursor catch-up replaces cached cards whatever their cardSeq (see fullSync); otherwise an older seq loses.
      else if (isStaleCardUpdate(prev, frame.card)) return;
      if (frame.card.fenced) this.replayKnownUnfenced.delete(key);
      // A fenced card (lane C C5-3) is stored as stopped, so the inbox, rail, badge, notifications, bot home and faces
      // all read it as stopped.
      this.writeCard(key, presentFenced(frame.card));
      return;
    }
    if ("threadId" in frame && "machine" in frame && frame.machine && typeof frame.threadId === "string") {
      frame = { ...frame, threadId: threadKey(frame.threadId, frame.machine) } as HostFrame;
    }
    // Every other frame sees the cards before it, except a thread's own stream (its lines, live text, token usage): those
    // never read unrelated cards, and publishing for them would undo the hidden cadence while a thread streams (review P1
    // on c35b7fb). If THIS thread has a pending ended-run clear in cardDraft (an earlier card_changed(idle/queued/failed)
    // before a new run's run.started / text_append), apply that thread's transient clear now without flushing cardDraft
    // so the delayed card publish cannot retroactively wipe the new run's live streaming text.
    const pendingEnd = this.cardDraft !== null && (frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "text_append") ? this.cardDraft.clearEnded.get(frame.threadId) : undefined;
    if (pendingEnd !== undefined && (frame.type === "thread_event" || frame.type === "thread_event_batch" || frame.type === "text_append")) {
      this.cardDraft!.clearEnded.delete(frame.threadId);
      this.clearThreadTransientNow(frame.threadId, pendingEnd);
    }
    if (this.cardDraft && !THREAD_STREAM_FRAMES.has(frame.type)) this.publishCards();
    this.applyFrame(frame);
  }

  private applyFrame(frame: HostFrame) {
    // Hot path: streaming text / tool-output deltas only ever fold through store.apply (never match feeds below).
    if (frame.type === "text_append") {
      const toolOutput = isToolOutputFrame(this.snapshot.state, frame);
      const { state, outgoing } = apply(this.snapshot.state, frame);
      if (state !== this.snapshot.state) {
        if (toolOutput) this.setToolOutput(state);
        else this.setState(state);
      }
      for (const f of outgoing) this.send(f);
      return;
    }
    if (
      frame.type === "vcs_commits" ||
      frame.type === "vcs_diff" ||
      frame.type === "vcs_patch" ||
      frame.type === "vcs_diff_file_contents" ||
      (frame.type === "error" && frame.reqId !== undefined && this.vcsPending.has(frame.reqId))
    ) {
      const reqId = frame.reqId;
      if (reqId === undefined) return;
      const waiter = this.vcsPending.get(reqId);
      if (!waiter) return;
      this.vcsPending.delete(reqId);
      clearTimeout(waiter.timer);
      if (frame.type === "error") waiter.reject(new Error(frame.message || frame.code));
      else waiter.resolve(frame);
      return;
    }
    if (frame.type === "workspace_watching" || frame.type === "workspace_changed" || (frame.type === "error" && frame.subId !== undefined && this.workspaceSubs.has(frame.subId))) {
      const watch = frame.subId === undefined ? undefined : this.workspaceSubs.get(frame.subId);
      watch?.receive(frame);
      if (frame.type === "workspace_changed" && watch) {
        const resolvedScope = this.resolveOptionalThreadScope(watch.scope);
        for (const cb of [...this.workspaceChangeListeners]) cb(watch.cwd, resolvedScope);
      }
      return;
    }
    if (frame.type === "error" && frame.code === "terminal_error" && frame.subId === undefined && frame.reqId === undefined) {
      const separator = frame.message.indexOf(":");
      if (separator <= 0) return;
      const terminalId = frame.message.slice(0, separator);
      const detail = frame.message.slice(separator);
      const affected = [...this.terminalSubs.values()].filter((watch) => watch.terminalId === terminalId);
      for (const watch of affected) watch.receive(frame);
      if (detail === TERMINAL_INPUT_OVERFLOW) {
        // The notice above is the one message: a paste it cut short ends without a second one.
        const queued = this.terminalInput.get(terminalId);
        if (queued) queued.overflowed = true;
        this.terminalInput.delete(terminalId);
        // Recover from the last output cursor and latest size without asking the user to reopen the drawer.
        for (const watch of affected) {
          if (this.terminalWatches.has(watch)) this.subscribeTerminal(watch);
        }
      }
      return;
    }
    if (frame.type === "terminal_output" || frame.type === "terminal_exited" || frame.type === "terminal_resized" || (frame.type === "error" && frame.subId !== undefined && this.terminalSubs.has(frame.subId))) {
      const watch = frame.subId === undefined ? undefined : this.terminalSubs.get(frame.subId);
      if (!watch || ("terminalId" in frame && frame.terminalId !== watch.terminalId)) return;
      if (frame.type === "terminal_output") watch.after = frame.cursor;
      watch.receive(frame);
      return;
    }
    if (this.remoteSettingsFeeds.handleFrame(frame)) return;
    // A host without the providers module refuses the subscription (error {subId, code: not_available}): tell the
    // provider screens so they say so instead of loading forever.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.providersSubId) {
      const message = frame.message || frame.code;
      this.publishProviderFeed({ status: "refused", refusal: message, providerHandoff: false });
      for (const cb of [...this.providerRefusalWatchers]) {
        if (!this.providerRefusalWatchers.has(cb)) continue;
        try { cb(message); } catch (error) { console.warn("[goat2] providers refusal watcher failed", error); }
      }
      return;
    }
    // A host that does not serve settings yet refuses the feed (error {subId, code: not_available}): watchers get null and
    // keep their own value.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.settingsSubId) {
      this.lastSettings = null;
      this.lastExternalMcpInjectionEnabled = false;
      this.notifySettingsWatchers(null);
      return;
    }
    if (frame.type === "settings") {
      if (frame.subId !== this.settingsSubId) return; // a stale subscription's settings
      this.lastSettings = frame.settings;
      this.lastExternalMcpInjectionEnabled = frame.externalMcpInjectionEnabled === true;
      this.notifySettingsWatchers(frame.settings);
      return;
    }
    if (frame.type === "keybindings_updated") {
      for (const cb of [...this.keybindingsWatchers]) cb(frame.rules);
      return;
    }
    if (frame.type === "appearance_updated") {
      this.lastAppearance = frame.appearance;
      for (const cb of [...this.appearanceWatchers]) cb(frame.appearance);
      return;
    }
    if (frame.type === "providers") {
      if (frame.subId !== this.providersSubId) return; // a stale subscription's list
      const providers = sanitizeProviderEntries(frame.providers);
      this.lastProviders = providers;
      this.publishProviderFeed({ status: "live", providers, refusal: null, providerHandoff: frame.providerHandoff === true });
      for (const cb of [...this.providerWatchers]) {
        if (!this.providerWatchers.has(cb)) continue;
        try { cb(providers); } catch (error) { console.warn("[goat2] providers watcher failed", error); }
      }
      return;
    }
    // Another machine's projects (subscribe_projects with machine) have their own subscriptions.
    if (this.remoteProjectsFeed.onFrame(frame)) return;
    // Projects (C5-2c subscribe_projects): a host whose projects module has not landed refuses with not_available; the
    // views then show v1's no-project state with the reason instead of waiting.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.projectsSubId) {
      this.publishProjects({ projects: [], unavailable: frame.message || frame.code });
      return;
    }
    if (frame.type === "projects") {
      if (frame.subId !== this.projectsSubId) return; // a stale subscription's list
      this.publishProjects({ projects: frame.projects, unavailable: null });
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.projectClonesSubId) {
      this.publishProjectClones({ clones: [], unavailable: frame.message || frame.code });
      return;
    }
    if (frame.type === "project_clones") {
      if (frame.subId === this.projectClonesSubId) this.publishProjectClones({ clones: frame.clones, unavailable: null });
      return;
    }
    // Fleet (lane R-E): one whole snapshot per change, batched by the host; a refusal keeps the last snapshot shown.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.fleetSubId) {
      this.publishFleet({ snapshot: this.lastFleet?.snapshot ?? null, unavailable: frame.message || frame.code });
      return;
    }
    if (frame.type === "fleet") {
      if (frame.subId !== this.fleetSubId) return; // a stale subscription's snapshot
      // A machine's counters never step back to an older (storeEpoch, counterSeq) the host already moved past.
      const machines = orderFleetMachines(this.fleetCounters, frame.snapshot.machines, Date.now());
      const snapshot = machines === frame.snapshot.machines ? frame.snapshot : { ...frame.snapshot, machines: [...machines] };
      this.publishFleet({ snapshot, unavailable: null });
      return;
    }
    // Canonical inbox feed (subscribe_inbox, B-F09 / C5-20 / C5-31): supports whole and split snapshots.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.inboxSubId) {
      if (frame.code === "store_error") {
        this.scheduleInboxResync(frame.message || frame.code);
      } else {
        this.inboxSubId = null;
        this.clearInboxPartial();
        this.clearInboxResyncTimer();
        this.publishInbox({ loaded: false, items: [], unavailable: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "inbox") {
      if (frame.subId !== this.inboxSubId) return; // a stale subscription's snapshot
      if (!Array.isArray(frame.items)) {
        this.scheduleInboxResync("Received malformed inbox frame: items must be an array.");
        return;
      }
      if (frame.part === undefined) {
        if (this.inboxPartial !== null) {
          this.scheduleInboxResync("Received whole inbox frame during an incomplete split snapshot.");
          return;
        }
        if (frame.items.length > MAX_INBOX_ITEMS) {
          this.scheduleInboxResync(`Inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
          return;
        }
        this.inboxResyncAttempts = 0;
        this.publishInbox({
          loaded: true,
          items: frame.items,
          ...(frame.unreadable !== undefined ? { unreadable: frame.unreadable } : {}),
          unavailable: null,
        });
        return;
      }
      const { part } = frame;
      if (
        !part ||
        typeof part !== "object" ||
        Array.isArray(part) ||
        typeof part.snapshotId !== "string" ||
        part.snapshotId.length === 0 ||
        typeof part.index !== "number" ||
        !Number.isSafeInteger(part.index) ||
        part.index < 0 ||
        typeof part.last !== "boolean" ||
        (!part.last && frame.unreadable !== undefined)
      ) {
        this.scheduleInboxResync("Received invalid split inbox part metadata.");
        return;
      }
      if (part.index >= MAX_INBOX_PARTS) {
        this.scheduleInboxResync(`Split inbox snapshot exceeded part cap (${MAX_INBOX_PARTS}).`);
        return;
      }
      if (this.inboxPartial === null) {
        if (part.index !== 0) {
          this.scheduleInboxResync(`Expected first inbox part index 0, received ${part.index}.`);
          return;
        }
        if (frame.items.length > MAX_INBOX_ITEMS) {
          this.scheduleInboxResync(`Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
          return;
        }
        if (part.last) {
          this.inboxResyncAttempts = 0;
          this.publishInbox({
            loaded: true,
            items: frame.items,
            ...(frame.unreadable !== undefined ? { unreadable: frame.unreadable } : {}),
            unavailable: null,
          });
          return;
        }
        const items: DecisionItem[] = [];
        for (const item of frame.items) items.push(item);
        this.inboxPartial = { snapshotId: part.snapshotId, nextIndex: 1, items };
        this.armInboxPartialStallTimer(part.snapshotId, frame.subId);
        return;
      }
      if (part.snapshotId !== this.inboxPartial.snapshotId || part.index !== this.inboxPartial.nextIndex) {
        this.scheduleInboxResync(`Out-of-order inbox part ${part.snapshotId}#${part.index}.`);
        return;
      }
      if (this.inboxPartial.items.length + frame.items.length > MAX_INBOX_ITEMS) {
        this.scheduleInboxResync(`Split inbox snapshot exceeded item cap (${MAX_INBOX_ITEMS}).`);
        return;
      }
      for (const item of frame.items) this.inboxPartial.items.push(item);
      this.inboxPartial.nextIndex += 1;
      if (!part.last) {
        this.armInboxPartialStallTimer(part.snapshotId, frame.subId);
        return;
      }
      const completedItems = this.inboxPartial.items;
      this.clearInboxPartial();
      this.inboxResyncAttempts = 0;
      this.publishInbox({
        loaded: true,
        items: completedItems,
        ...(frame.unreadable !== undefined ? { unreadable: frame.unreadable } : {}),
        unavailable: null,
      });
      return;
    }
    // Usage ledger (subscribe_usage / query_usage): tolerate older hosts gracefully without breaking the WS connection.
    if (frame.type === "usage") {
      if (frame.subId === this.usageSubId) {
        const parsed = extractUsageLedgerSnapshot(frame.snapshot);
        this.set(parsed ? { usageLedger: parsed, usageLedgerUnavailable: false } : { usageLedgerUnavailable: true });
      }
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.usageSubId) {
      this.usageSubId = null;
      this.set({ usageLedgerUnavailable: true });
      return;
    }
    if (frame.type === "error" && frame.reqId !== undefined) {
      const waiter = this.usagePending.get(frame.reqId);
      if (waiter) {
        this.usagePending.delete(frame.reqId);
        clearTimeout(waiter.timer);
        waiter.resolve(null);
        return;
      }
    }
    if (frame.type === "computer_use_state") {
      const prev = this.snapshot.computerUseState ?? INITIAL_COMPUTER_USE_STATE;
      const reason = typeof frame.reason === "string" && frame.reason.trim().length > 0 ? frame.reason : null;
      const stoppedAt = typeof frame.stoppedAt === "number" && Number.isFinite(frame.stoppedAt) ? frame.stoppedAt : null;
      const next: ComputerUseStateSnapshot = {
        emergencyStopped: frame.emergencyStopped === true,
        reason,
        stoppedAt,
      };
      if (
        prev.emergencyStopped !== next.emergencyStopped ||
        prev.reason !== next.reason ||
        prev.stoppedAt !== next.stoppedAt
      ) {
        this.set({ computerUseState: next });
      }
      if (!prev.emergencyStopped && next.emergencyStopped && typeof window !== "undefined") {
        window.dispatchEvent(new CustomEvent("goat2:cua-emergency-stop", { detail: { reason } }));
      }
      return;
    }
    if (frame.type === "agent_cursor") {
      // Dedicated fast path: notify overlay & per-thread cursor subscribers without mutating HostSnapshot.
      const event: AgentCursorFrameEvent = {
        threadId: frame.threadId,
        snapshot: frame.snapshot,
        subId: frame.subId,
        ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
      };
      const targetId = frame.snapshot.identity.targetId;
      const key = `${frame.threadId}\u0000${targetId}`;
      if (frame.snapshot.phase === "hidden" || frame.snapshot.phase === "yielded") {
        this.lastAgentCursors.delete(key);
      } else {
        this.lastAgentCursors.set(key, event);
      }
      for (const listener of this.agentCursorWatchers) listener(event);
      const view = this.snapshot.state.threads[frame.threadId];
      if (!view || view.subId !== frame.subId) return;
      let byTarget = this.threadAgentCursors.get(frame.threadId);
      const prev = byTarget?.get(targetId);
      if (prev === frame.snapshot) return;
      if (frame.snapshot.phase === "hidden") {
        if (byTarget?.delete(targetId)) {
          if (byTarget.size === 0) this.threadAgentCursors.delete(frame.threadId);
          this.notifyThreadAgentCursor(frame.threadId);
        }
        return;
      }
      if (!byTarget) {
        byTarget = new Map();
        this.threadAgentCursors.set(frame.threadId, byTarget);
      }
      // Re-insert so Map iteration order tracks recency (oldest -> newest).
      byTarget.delete(targetId);
      byTarget.set(targetId, frame.snapshot);
      this.notifyThreadAgentCursor(frame.threadId);
      return;
    }
    if (frame.type === "thread_reset" && this.snapshot.state.threads[frame.threadId]?.subId === frame.subId) {
      this.clearThreadAgentCursorsInternal(frame.threadId);
    }
    if (this.phonesFeed.onFrame(frame)) return;
    if (this.pullRequestRefreshesFeed.onFrame(frame)) return;
    if (this.artifactsFeed.onFrame(frame)) return;
    if (this.memoryFeed.onFrame(frame)) return;
    if (this.fleetUsageFeed.onFrame(frame)) return;
    if (this.attentionFeed.onFrame(frame)) return;
    if (frame.type === "error" && frame.subId !== undefined && this.pullRequestSubs.has(frame.subId)) {
      const watch = this.pullRequestSubs.get(frame.subId);
      this.pullRequestSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        watch.onError?.({ code: frame.code, message: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "pull_request_changed") {
      this.pullRequestSubs.get(frame.subId)?.cb(frame.detail);
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.vcsStatusSubs.has(frame.subId)) {
      const watch = this.vcsStatusSubs.get(frame.subId);
      this.vcsStatusSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        watch.onError?.({ code: frame.code, message: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "vcs_status_changed") {
      this.vcsStatusSubs.get(frame.subId)?.cb({
        cwd: frame.cwd,
        revision: frame.revision,
        ...(frame.updateKind !== undefined ? { updateKind: frame.updateKind } : {}),
        status: frame.status,
        ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
      });
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.vcsBranchSubs.has(frame.subId)) {
      const watch = this.vcsBranchSubs.get(frame.subId);
      this.vcsBranchSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        watch.onError?.({ code: frame.code, message: frame.message || frame.code });
      }
      return;
    }
    if (frame.type === "vcs_branch_changed") {
      this.vcsBranchSubs.get(frame.subId)?.cb({
        cwd: frame.cwd,
        refName: frame.refName,
        isRepo: frame.isRepo,
        ...(frame.machine !== undefined ? { machine: frame.machine } : {}),
      });
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.previewFrameSubs.has(frame.subId)) {
      const watch = this.previewFrameSubs.get(frame.subId);
      this.previewFrameSubs.delete(frame.subId);
      if (watch) {
        if (watch.subId === frame.subId) watch.subId = null;
        // A preview whose stream failed (for a remote thread: its link to that machine) keeps no
        // picture from before it (fail closed), until a fresh frame.
        watch.onDisconnect?.();
        watch.cb({ type: "unavailable", reason: "unsupported" });
      }
      return;
    }
    if (
      frame.type === "error" &&
      frame.subId === undefined &&
      frame.code === "bad_frame" &&
      this.previewFrameSubs.size > 0 &&
      /subscribe_preview_frames/i.test(frame.message)
    ) {
      const active = [...this.previewFrameSubs.entries()];
      this.previewFrameSubs.clear();
      for (const [subId, watch] of active) {
        if (watch.subId === subId) watch.subId = null;
        watch.cb({ type: "unavailable", reason: "unsupported" });
      }
      return;
    }
    if (frame.type === "preview_frame") {
      this.previewFrameSubs.get(frame.subId)?.cb(frame.event);
      return;
    }
    if (frame.type === "live_view_control_changed") {
      this.notifyLiveViewControlListeners(frame.control);
      return;
    }
    if (frame.type === "git_action_progress") {
      this.gitActionProgressListeners.get(frame.reqId)?.(frame.event);
      return;
    }
    if (frame.type === "command_result") {
      this.gitActionProgressListeners.delete(frame.reqId);
      const usageWaiter = this.usagePending.get(frame.reqId);
      if (usageWaiter) {
        this.usagePending.delete(frame.reqId);
        clearTimeout(usageWaiter.timer);
        const parsed = frame.ok ? extractUsageLedgerFromCommandValue(frame.value) : null;
        if (parsed) this.set({ usageLedger: parsed, usageLedgerUnavailable: false });
        usageWaiter.resolve(parsed);
        return;
      }
      this.outbox.onResult(frame);
      const r = this.pending.get(frame.reqId);
      if (r) { this.pending.delete(frame.reqId); r(frame); }
      return;
    }
    if (frame.type === "cards_reset" && frame.subId === this.snapshot.state.cardsSubId) {
      recordCardsReset((this.snapshot.state.cardsResets ?? 0) + 1, frame.machine?.nodeId ?? null);
      goat2PerfHook()?.("cards_reset");
      if (!frame.machine && !this.snapshot.fromCache) this.rememberUnfencedWatched(this.snapshot.state.cards);
      // Only a full reset replaces the cached view; a machine's reset leaves the local cards as they are.
      if (this.snapshot.fromCache && !frame.machine) this.set({ fromCache: false });
    }
    if (this.applyFullSync(frame)) return;
    if (frame.type === "thread_caught_up" && this.retryUnderNewReplayRule(frame)) return;
    const toolOutput = isToolOutputFrame(this.snapshot.state, frame);
    const { state, outgoing } = apply(this.snapshot.state, frame);
    if (state !== this.snapshot.state) {
      if (toolOutput) this.setToolOutput(state);
      else this.setState(state);
    }
    for (const f of outgoing) this.send(f);
    if (frame.type === "thread_event" && frame.line.type === "input.accepted") {
      this.outbox.onAccepted(new Set([(frame.line as Extract<LogLine, { type: "input.accepted" }>).clientRequestId]));
    }
    if (frame.type === "thread_event_batch") {
      const accepted = collectAcceptedClientRequestIds(frame.lines, { includeEmpty: true });
      if (accepted.size > 0) this.outbox.onAccepted(accepted);
    }
    if (frame.type === "thread_caught_up") this.saveCache();
    if (frame.type === "cards_caught_up" && frame.subId === this.snapshot.state.cardsSubId) {
      this.replayKnownUnfenced.clear();
      this.set({ fromCache: false });
      const perf = goat2PerfHook();
      if (perf) perf("cards_caught_up", { cards: Object.keys(this.getSnapshot().state.cards).length });
      this.saveCache();
      this.flushOutbox();
      this.subscribeViewsWaitingForTheirMachine();
    }
  }

  /** Watched remote threads whose subscribe waited for their card's machine (a refusal emptied the cards, P1-01.5):
   * their cards are back once the feed has caught up, so they subscribe on their machine now. */
}
