// HostClient layer 10: the host frame dispatcher (onFrame / applyFrame). The folds it runs on its maps live in
// @goat2/client (frameRouter.ts, Part 3 Wave 6A); this layer owns the maps, the listeners and the effects.
import { apply, isToolOutputFrame } from "../hostStore.ts";
import type { HostFrame, LogLine } from "@goat2/contracts-rs";
import { receiveBrowserOwnerFrame } from "../threadCommands.ts";
import { agentCursorEvent, cardFrameStep, previewUnsupported, foldThreadAgentCursor, isPreviewSubscribeRefusal, isThreadInputStreamFrame, recordCleanupRun, scopeFrameThread, takeRefusedWatch, terminalErrorNotice, vcsBranchEvent, vcsStatusEvent, watchRefusal } from "../frameRouter.ts";
import { attributeAnonymousRejection } from "../rejectionAttribution.ts";
import { collectAcceptedClientRequestIds } from "../outbox.ts";
import { foldComputerUseState } from "../computerUseState.ts";
import { foldInboxSnapshot } from "../inboxSnapshot.ts";
import { orderFleetMachines } from "../fleetCounters.ts";
import { parseUsageLedgerCommandValue, parseUsageLedgerSnapshot } from "../usageLedger.ts";
import { unsupportedCommandResult } from "../unsupportedCommand.ts";
import { CARDS_REPLAY_HOLD_MS, NO_STORAGE_CLEANUP, THREAD_STREAM_FRAMES } from "../clientSharedTypes.ts";
import { INITIAL_COMPUTER_USE_STATE } from "../computerUseState.ts";
import { HostClientConnection } from "./connection.ts";
import { threadKey, threadKeyParts } from "../threadIdentity.ts";
import { VcsBusyError } from "../vcsReadGate.ts";
import { applyCardCursorCaughtUp } from "../cardSync.ts";

export abstract class HostClientFrames extends HostClientConnection {
  protected onFrame(frame: HostFrame) {
    // A refused device takes nothing from that host until it is accepted again (a late frame of the old socket).
    if (this.snapshot.accessRefused) return;
    if (this.pageReads.receive(frame)) return;
    if (frame.type === "card_page") {
      if (frame.subId !== this.snapshot.state.cardsSubId) return;
      if (frame.update) {
        this.mergePages(frame);
        this.loadWatchedDescendants();
      } else this.pageAnswers.push(frame);
      return;
    }
    if (frame.type === "group_rollups") {
      if (frame.subId === this.snapshot.state.cardsSubId) this.groupRollupsFeed.receive(frame);
      return;
    }
    if (frame.type === "browser_tab_owner" || frame.type === "browser_tab_owners_caught_up") {
      receiveBrowserOwnerFrame(this.browserOwnerRegistry, frame, this.snapshot.state.threads[frame.threadId]?.subId);
      return;
    }
    if ((frame.type === "thread_caught_up" || frame.type === "thread_reset") && this.snapshot.state.threads[frame.threadId]?.subId === frame.subId) this.clearBrowserOwners(frame.threadId);
    if (frame.type === "error" && frame.subId && frame.code === "owner_stream_lagged") {
      for (const [id, view] of Object.entries(this.snapshot.state.threads)) if (view.subId === frame.subId) this.clearBrowserOwners(id);
    }
    if (this.hostStatusFeed.onFrame(frame)) {
      if (frame.type === "host_status") this.applyCardsCapabilities();
      else this.sendWaitingCards();
      return;
    }
    if (this.fleetSummaryFeed.onFrame(frame)) return;
    if (frame.type === "cards_changed") {
      for (const card of frame.cards) this.onFrame({ type: "card_changed", subId: frame.subId, card });
      return;
    }
    if (this.refuseCardPages(frame)) return;
    if (frame.type === "error" && frame.reqId === undefined && frame.subId === undefined && this.onAnonymousRejection(frame.code, frame.message)) return;
    if (frame.type === "error" && frame.reqId !== undefined && this.outbox.onError(frame.reqId, frame.code, frame.message)) {
      this.flushOutbox();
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
      this.cleanupRunHighest = recordCleanupRun(this.cleanupRunEnds, this.cleanupRunHighest, frame.run);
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
        this.platform.timers.clearTimeout(waiter.timer);
        if (frame.type === "page") waiter.resolve?.(frame);
        else waiter.reject?.(new Error(frame.message || frame.code));
        return;
      }
    }
    if ((frame.type === "thread_find_matches" || frame.type === "error") && frame.reqId !== undefined) {
      const waiter = this.threadFinds.get(frame.reqId);
      if (waiter) {
        this.threadFinds.delete(frame.reqId);
        this.platform.timers.clearTimeout(waiter.timer);
        if (frame.type === "thread_find_matches") waiter.resolve(frame);
        else {
          const err = new Error(frame.message || frame.code) as Error & { code?: string };
          err.code = frame.code;
          waiter.reject(err);
        }
        return;
      }
    }
    if ((frame.type === "card_changed" || frame.type === "card_removed") && frame.subId === this.snapshot.state.cardsSubId) {
      // A no-cursor catch-up (fullSync) takes every card whatever its cardSeq; a fenced card is stored as stopped.
      const full = this.fullSync !== null && this.fullSync.subId === frame.subId ? this.fullSync.cards : null;
      const step = cardFrameStep(frame, this.cardDraft?.cards ?? this.snapshot.state.cards, full);
      if (!step) return;
      const [cardId, cardNode] = frame.type === "card_removed" ? [frame.threadId, frame.machine?.nodeId] : [frame.card.id, frame.card.machine?.nodeId];
      this.projectPages.changed(cardId, cardNode);
      this.pageReads.dropCard(cardId, cardNode);
      this.transientPageCards.delete(step.key);
      if (step.forgetUnfenced) this.replayKnownUnfenced.delete(step.key);
      this.writeCard(step.key, step.card);
      return;
    }
    frame = scopeFrameThread(frame);
    // Every other frame sees the cards before it, except a thread's own stream (its lines, live text, token usage): those
    // never read unrelated cards, and publishing for them would undo the hidden cadence while a thread streams (review P1
    // on c35b7fb). If THIS thread has a pending ended-run clear in cardDraft (an earlier card_changed(idle/queued/failed)
    // before a new run's run.started / text_append), apply that thread's transient clear now without flushing cardDraft
    // so the delayed card publish cannot retroactively wipe the new run's live streaming text.
    const draft = this.cardDraft;
    const pendingEnd = draft !== null && isThreadInputStreamFrame(frame) ? draft.clearEnded.get(frame.threadId) : undefined;
    if (draft !== null && pendingEnd !== undefined && isThreadInputStreamFrame(frame)) {
      draft.clearEnded.delete(frame.threadId);
      this.clearThreadTransientNow(frame.threadId, pendingEnd);
    }
    if (this.cardDraft && !THREAD_STREAM_FRAMES.has(frame.type)) this.publishCards();
    this.applyFrame(frame);
  }

  /** An older host's refusal without reqId or subId: answers the waiting request it belongs to (rejectionAttribution.ts).
   * True when the frame is handled (answered or dropped). */
  private onAnonymousRejection(code: string, rawMessage: string | undefined): boolean {
    const message = typeof rawMessage === "string" ? rawMessage : "";
    const step = attributeAnonymousRejection({
      code,
      message,
      pendingCount: this.pending.size,
      clientSettings: this.clientSettingsReqIds,
      usageSubscribed: this.usageSubId !== null,
      usageQueries: this.usagePending.size,
      appearance: this.appearanceReqIds,
      fleetUpdates: this.fleetUpdateReqIds,
      forwardReads: this.forwardReadReqIds,
    });
    switch (step.kind) {
      case "none": return false;
      case "drop": return true;
      case "usageSubscription":
        this.usageSubId = null;
        this.set({ usageLedgerUnavailable: true });
        return true;
      case "usageQueries":
        for (const [reqId, waiter] of [...this.usagePending]) {
          this.usagePending.delete(reqId);
          this.platform.timers.clearTimeout(waiter.timer);
          waiter.resolve(null);
        }
        return true;
      case "clientSettings":
      case "unsupported": {
        const group = step.kind === "clientSettings" ? this.clientSettingsReqIds : step.group === "appearance" ? this.appearanceReqIds : step.group === "fleetUpdates" ? this.fleetUpdateReqIds : this.forwardReadReqIds;
        for (const reqId of step.kind === "clientSettings" ? [step.reqId] : step.reqIds) {
          group.delete(reqId);
          const resolve = this.pending.get(reqId);
          this.pending.delete(reqId);
          resolve?.(unsupportedCommandResult(reqId, message));
        }
        return true;
      }
    }
  }

  /** After a frame is applied: a remote view that failed for an unreachable machine arms its next attempt; one that caught
   * up ends its schedule; a machine whose cards start over (linked again) retries its waiting views now. */
  private followRemoteThreadRecovery(frame: HostFrame) {
    if (frame.type === "error" && frame.subId !== undefined) {
      for (const [threadId, view] of Object.entries(this.snapshot.state.threads)) {
        if (view.subId !== frame.subId) continue;
        // A refused subscription never catches up: its replay-rule check (resumedSubs) ends with it.
        if (frame.code !== "payload_too_large") this.resumedSubs.delete(frame.subId);
        const nodeId = this.snapshot.state.cards[threadId]?.machine?.nodeId ?? threadKeyParts(threadId)?.nodeId;
        if (nodeId !== undefined && this.watched.has(threadId)) this.remoteThreadRecovery.failed(threadId, nodeId, frame.code);
        return;
      }
      return;
    }
    if (frame.type === "thread_caught_up" && this.snapshot.state.threads[frame.threadId]?.subId === frame.subId) {
      this.remoteThreadRecovery.forget(frame.threadId);
      return;
    }
    if (frame.type === "cards_reset" && frame.machine && frame.subId === this.snapshot.state.cardsSubId) {
      this.remoteThreadRecovery.machineBack(frame.machine.nodeId);
    }
  }

  private applyFrame(frame: HostFrame) {
    // Hot path: high-frequency text_append deltas coalesce inside the Chunked CoW StreamingDeltaDraft
    // (one immutable CoW snapshot per frame / TOOL_OUTPUT_BATCH_MS window instead of per-delta spine churn).
    if (frame.type === "text_append") {
      this.stageTextAppend(frame);
      return;
    }
    if (
      frame.type === "vcs_commits" ||
      frame.type === "vcs_diff" ||
      frame.type === "vcs_patch" ||
      frame.type === "vcs_diff_file_contents" ||
      frame.type === "checkpoint_restore" ||
      frame.type === "checkpoint_redo" ||
      (frame.type === "error" && frame.reqId !== undefined && this.vcsPending.has(frame.reqId))
    ) {
      const reqId = frame.reqId;
      if (reqId === undefined) return;
      const waiter = this.vcsPending.get(reqId);
      if (!waiter) return;
      this.vcsPending.delete(reqId);
      this.platform.timers.clearTimeout(waiter.timer);
      if (frame.type === "error") waiter.reject(frame.code === "busy" ? new VcsBusyError(frame.message || frame.code) : new Error(frame.message || frame.code));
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
    const notice = terminalErrorNotice(frame);
    if (notice !== undefined && frame.type === "error") {
      if (notice === null) return;
      const { terminalId } = notice;
      const affected = [...this.terminalSubs.values()].filter((watch) => watch.terminalId === terminalId);
      for (const watch of affected) watch.receive(frame);
      if (notice.overflowed) {
        // The notice above is the one message: a paste it cut short ends without a second one.
        const queueKeys = new Set<string>([terminalId]);
        for (const watch of affected) {
          const watchMachine = this.resolveTerminalScope(watch.terminalId, watch.scope).machine;
          if (watchMachine) queueKeys.add(`${watchMachine.nodeId}\u0000${terminalId}`);
        }
        for (const key of queueKeys) {
          const queued = this.terminalInput.get(key);
          if (queued) queued.overflowed = true;
          this.terminalInput.delete(key);
        }
        // Recover from the last output cursor and latest size without asking the user to reopen the drawer.
        for (const watch of affected) {
          if (this.terminalWatches.has(watch)) this.subscribeTerminal(watch);
        }
      }
      return;
    }
    if (frame.type === "terminal_output" || frame.type === "terminal_exited" || frame.type === "terminal_resized" || frame.type === "terminal_status" || frame.type === "terminal_resume" || (frame.type === "error" && frame.subId !== undefined && this.terminalSubs.has(frame.subId))) {
      const watch = frame.subId === undefined ? undefined : this.terminalSubs.get(frame.subId);
      if (!watch || ("terminalId" in frame && frame.terminalId !== watch.terminalId)) return;
      if (frame.type === "terminal_output") {
        // Nothing follows an attach's end. A new shell on the same subscription starts another epoch.
        if (watch.ended?.epoch === frame.cursor.epoch && (frame.seq ?? 0) > watch.ended.finalSeq) return;
        if (watch.ended && watch.ended.epoch !== frame.cursor.epoch) watch.ended = null;
        watch.after = frame.cursor;
      }
      else if (frame.type === "terminal_exited" || frame.type === "error" || (frame.type === "terminal_status" && !frame.live)) {
        this.terminalSnapshots.delete(watch);
        if (frame.type === "terminal_exited" && frame.finalSeq !== undefined && watch.after) {
          watch.ended = { epoch: watch.after.epoch, finalSeq: frame.finalSeq };
        }
      } else if (frame.type === "terminal_status" || frame.type === "terminal_resized") {
        const previous = this.terminalSnapshots.get(watch);
        const programState = frame.type === "terminal_status" ? frame.programState : previous?.programState;
        const leads = frame.type === "terminal_resized" ? frame.leads : previous?.leads;
        this.terminalSnapshots.set(watch, {
          ...(programState === undefined ? {} : { programState }),
          ...(leads === undefined ? {} : { leads }),
        });
      }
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
        try { cb(message); } catch (error) { this.platform.warn("[goat2] providers refusal watcher failed", error); }
      }
      return;
    }
    // A host that does not serve settings yet refuses the feed (error {subId, code: not_available}): watchers get null and
    // keep their own value.
    if (frame.type === "error" && frame.subId !== undefined && frame.subId === this.settingsSubId) {
      this.lastSettings = null;
      this.lastExternalMcpInjectionEnabled = false;
      this.lastSettingsReadIssue = null;
      this.notifySettingsWatchers(null);
      return;
    }
    if (frame.type === "settings") {
      if (frame.subId !== this.settingsSubId) return; // a stale subscription's settings
      this.lastSettings = frame.settings;
      this.lastExternalMcpInjectionEnabled = frame.externalMcpInjectionEnabled === true;
      this.lastSettingsReadIssue = frame.settingsReadIssue ?? null;
      this.notifySettingsWatchers(frame.settings);
      return;
    }
    if (frame.type === "notification_dismissed") {
      for (const cb of [...this.notificationDismissedWatchers]) {
        try { cb(frame); } catch (error) { this.platform.warn("[goat2] notification dismissal watcher failed", error); }
      }
      return;
    }
    if (frame.type === "keybindings_updated") {
      for (const cb of [...this.keybindingsWatchers]) cb(frame.rules);
      return;
    }
    if (frame.type === "sign_in_changed") {
      for (const cb of [...this.signInChangedWatchers]) {
        try { cb(frame.kind); } catch (error) { this.platform.warn("[goat2] sign-in change watcher failed", error); }
      }
      return;
    }
    if (frame.type === "appearance_updated") {
      this.lastAppearance = frame.appearance;
      for (const cb of [...this.appearanceWatchers]) cb(frame.appearance);
      return;
    }
    if (frame.type === "providers") {
      if (frame.subId !== this.providersSubId) return; // a stale subscription's list
      const providers = this.platform.sanitizeProviders(frame.providers);
      this.lastProviders = providers;
      this.publishProviderFeed({ status: "live", providers, refusal: null, providerHandoff: frame.providerHandoff === true });
      for (const cb of [...this.providerWatchers]) {
        if (!this.providerWatchers.has(cb)) continue;
        try { cb(providers); } catch (error) { this.platform.warn("[goat2] providers watcher failed", error); }
      }
      return;
    }
    // Another machine's projects (subscribe_projects with machine) have their own subscriptions.
    if (this.threadGroupsFeed.onFrame(frame)) return;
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
      const step = foldInboxSnapshot(this.inboxPartial, frame);
      if (step.kind === "resync") {
        this.scheduleInboxResync(step.reason);
      } else if (step.kind === "partial") {
        this.inboxPartial = step.partial;
        this.armInboxPartialStallTimer(step.partial.snapshotId, frame.subId);
      } else {
        this.clearInboxPartial();
        this.inboxResyncAttempts = 0;
        this.publishInbox({ loaded: true, items: step.items, ...(step.unreadable !== undefined ? { unreadable: step.unreadable } : {}), unavailable: null });
      }
      return;
    }
    // Usage ledger (subscribe_usage / query_usage): tolerate older hosts gracefully without breaking the WS connection.
    if (frame.type === "usage") {
      if (frame.subId === this.usageSubId) {
        const parsed = parseUsageLedgerSnapshot(frame.snapshot);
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
        this.platform.timers.clearTimeout(waiter.timer);
        waiter.resolve(null);
        return;
      }
    }
    if (frame.type === "computer_use_state") {
      const prev = this.snapshot.computerUseState ?? INITIAL_COMPUTER_USE_STATE;
      const step = foldComputerUseState(prev, frame);
      if (step.state !== prev) this.set({ computerUseState: step.state });
      if (step.stoppedNow) this.platform.computerUseStopped(step.state.reason);
      return;
    }
    if (frame.type === "agent_cursor") {
      // Dedicated fast path: notify overlay & per-thread cursor subscribers without mutating HostSnapshot.
      const event = agentCursorEvent(frame, this.lastAgentCursors);
      for (const listener of this.agentCursorWatchers) listener(event);
      if (foldThreadAgentCursor(this.threadAgentCursors, frame, this.snapshot.state.threads[frame.threadId]?.subId)) this.notifyThreadAgentCursor(frame.threadId);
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
    if (this.joinedFeeds.some((feed) => feed.onFrame(frame))) return;
    if (frame.type === "error" && frame.subId !== undefined && this.pullRequestSubs.has(frame.subId)) {
      takeRefusedWatch(this.pullRequestSubs, frame.subId)?.onError?.(watchRefusal(frame));
      return;
    }
    if (frame.type === "pull_request_changed") {
      this.pullRequestSubs.get(frame.subId)?.cb(frame.detail);
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.vcsStatusSubs.has(frame.subId)) {
      takeRefusedWatch(this.vcsStatusSubs, frame.subId)?.onError?.(watchRefusal(frame));
      return;
    }
    if (frame.type === "vcs_status_changed") {
      this.vcsStatusSubs.get(frame.subId)?.cb(vcsStatusEvent(frame));
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.vcsBranchSubs.has(frame.subId)) {
      takeRefusedWatch(this.vcsBranchSubs, frame.subId)?.onError?.(watchRefusal(frame));
      return;
    }
    if (frame.type === "vcs_branch_changed") {
      this.vcsBranchSubs.get(frame.subId)?.cb(vcsBranchEvent(frame));
      return;
    }
    if (frame.type === "error" && frame.subId !== undefined && this.previewFrameSubs.has(frame.subId)) {
      const watch = takeRefusedWatch(this.previewFrameSubs, frame.subId);
      if (watch) {
        // A preview whose stream failed (for a remote thread: its link to that machine) keeps no picture from before
        // it (fail closed), until a fresh frame.
        watch.onDisconnect?.();
        watch.cb(previewUnsupported());
      }
      return;
    }
    if (this.previewFrameSubs.size > 0 && isPreviewSubscribeRefusal(frame)) {
      const active = [...this.previewFrameSubs.entries()];
      this.previewFrameSubs.clear();
      for (const [subId, watch] of active) {
        if (watch.subId === subId) watch.subId = null;
        watch.cb(previewUnsupported());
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
    if (frame.type === "live_view_remote_changed") {
      this.notifyLiveViewRemoteListeners(frame.state);
      return;
    }
    if (frame.type === "board_update") {
      this.boardListeners.get(threadKey(frame.boardId, frame.machine))?.(frame.update);
      return;
    }
    if (frame.type === "temporary_web_session_alert") {
      this.notifyTemporaryWebSessionAlertListeners(frame.alert);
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
        this.platform.timers.clearTimeout(usageWaiter.timer);
        if (usageWaiter.scoped) {
          usageWaiter.scoped(frame.ok ? (frame.value ?? null) : null);
          return;
        }
        const parsed = frame.ok ? parseUsageLedgerCommandValue(frame.value) : null;
        if (parsed) this.set({ usageLedger: parsed, usageLedgerUnavailable: false });
        usageWaiter.resolve(parsed);
        return;
      }
      if (this.outbox.onResult(frame)) this.flushOutbox();
      const r = this.pending.get(frame.reqId);
      if (r) { this.pending.delete(frame.reqId); r(frame); }
      return;
    }
    if (frame.type === "cards_reset" && frame.subId === this.snapshot.state.cardsSubId) {
      if (frame.machine) {
        this.machinesDropped.set(frame.machine.nodeId, Date.now() + CARDS_REPLAY_HOLD_MS);
      } else {
        this.cardsDropped = true;
        this.machinesDropped.clear();
      }
      if (this.foldsDescendants) this.pageReads.dropMachine(frame.machine?.nodeId);
      else this.pageReads.cancel(true);
      this.projectPages.reset(frame.machine?.nodeId);
      this.groupRollupsFeed.reset(frame.machine?.nodeId);
      if (!frame.machine) this.pageAnswers.length = 0;
      this.platform.recordCardsReset((this.snapshot.state.cardsResets ?? 0) + 1, frame.machine?.nodeId ?? null);
      this.platform.perfHook()?.("cards_reset");
      if (!frame.machine && !this.snapshot.fromCache) this.rememberUnfencedWatched(this.snapshot.state.cards);
      // Only a full reset replaces the cached view; a machine's reset leaves the local cards as they are.
      if (this.snapshot.fromCache && !frame.machine) this.set({ fromCache: false });
    }
    if (frame.type === "cards_caught_up" && frame.subId === this.snapshot.state.cardsSubId) {
      if (this.fullSync) {
        this.transientPageCards.clear();
        if (!this.pageAnswers.length) this.projectPages.reset();
      }
      for (const reply of this.pageAnswers.splice(0)) {
        if (reply.update) this.projectPages.merge(reply.pages);
        else this.projectPages.replace(reply.pages, reply.nodeId);
      }
      if (this.projectPages.supported) {
        this.projectPages.setFleetListSupport(this.hostFlags.fleetThreadPages);
        this.projectPages.archived.setSupport(this.subscribedArchivedPages);
      }
    }
    if (this.applyFullSync(frame)) return;
    if (frame.type === "thread_caught_up" && this.retryUnderNewReplayRule(frame)) return;
    this.flushStreamDrafts();
    const toolOutput = isToolOutputFrame(this.snapshot.state, frame);
    if (frame.type === "cards_caught_up" && frame.delta === true) {
      frame = { ...frame, cursor: applyCardCursorCaughtUp(this.snapshot.state.cardCursor, frame.cursor, true) };
    }
    const { state, outgoing } = apply(this.snapshot.state, frame);
    if (state !== this.snapshot.state) {
      if (toolOutput) this.setToolOutput(state);
      else this.setState(state);
    }
    for (const f of outgoing) this.send(f);
    this.followRemoteThreadRecovery(frame);
    if (frame.type === "thread_event" && frame.line.type === "input.accepted") {
      this.outbox.onAccepted(new Set([(frame.line as Extract<LogLine, { type: "input.accepted" }>).clientRequestId]));
    }
    if (frame.type === "thread_event_batch") {
      const accepted = collectAcceptedClientRequestIds(frame.lines, { includeEmpty: true });
      if (accepted.size > 0) this.outbox.onAccepted(accepted);
    }
    if (frame.type === "thread_caught_up" && !this.platform.documentHidden()) {
      if (this.cacheSavedFor === null) this.saveCache();
      else this.saveCacheLazily();
    }
    if (frame.type === "cards_caught_up" && frame.subId === this.snapshot.state.cardsSubId) {
      if (this.projectPages.partial && this.watched.size) void this.lookupProjectCards([...this.watched.keys()]);
      this.replayKnownUnfenced.clear();
      this.set({ fromCache: false });
      this.cardsDropped = false;
      this.releaseCaughtUpMachines();
      const perf = this.platform.perfHook();
      if (perf) perf("cards_caught_up", { cards: Object.keys(this.getSnapshot().state.cards).length });
      // The first full sync of a subscription is kept at once; the pushes after it can wait.
      if (this.cacheSavedFor === frame.subId) this.saveCacheLazily();
      else this.saveCache();
      this.cacheSavedFor = frame.subId;
      this.flushOutbox();
      this.subscribeViewsWaitingForTheirMachine();
      this.loadWatchedDescendants();
    }
  }

  /** Watched remote threads whose subscribe waited for their card's machine (a refusal emptied the cards, P1-01.5):
   * their cards are back once the feed has caught up, so they subscribe on their machine now. */
}
