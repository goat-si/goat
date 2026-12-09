// HostClient layer 9: access refusal, connection state changes (reconnect and resubscribe), full sync and deferred remote panel watches.
import { emptyState, emptyThread, type ThreadView } from "../store.ts";
import type { AccessRefusal, ConnectionState } from "../transport.ts";
import type { HostFrame, ThreadCard } from "../wire.ts";
import { NO_STORAGE_CLEANUP, REMOTE_MACHINE_UNAVAILABLE } from "./shared.ts";
import { HostClientForge } from "./forge.ts";

export abstract class HostClientConnection extends HostClientForge {
  protected onRefusal(reason: AccessRefusal) {
    if (this.cardPublishTimer !== null) { clearTimeout(this.cardPublishTimer); this.cardPublishTimer = null; }
    if (this.cardPublishFrame !== null && typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.cardPublishFrame);
    this.cardPublishFrame = null;
    this.cardDraft = null;
    this.fullSync = null;
    this.closedThreads = [];
    this.cache?.setRefusal?.(reason);
    this.cache?.clear?.();
    this.set({ state: emptyState(), fromCache: false, accessRefused: reason });
  }

  protected onState(s: ConnectionState) {
    if (this.cardDraft) this.publishCards();
    if (s === "open" || s === "connecting") {
      this.intentionallyClosed = false;
    }
    if (s === "open" && this.snapshot.accessRefused) {
      this.cache?.setRefusal?.(null);
      this.set({ accessRefused: null });
    }
    const prev = this.snapshot;
    if (prev.connection === "open" && s !== "open") this.clearBrowserOwners(null);
    const everConnected = prev.everConnected === true || s === "open";
    const disconnectCount =
      s === "closed" && prev.connection === "open" && !this.intentionallyClosed
        ? (prev.disconnectCount ?? 0) + 1
        : (prev.disconnectCount ?? 0);
    this.set({ connection: s, everConnected, disconnectCount, intentionallyClosed: this.intentionallyClosed });
    if (s !== prev.connection) for (const cb of this.connectionListeners) cb();
    if (s === "open") {
      this.resubscribingThreads = true;
      if (prev.state.cardsCaughtUp && !prev.fromCache) this.rememberUnfencedWatched(prev.state.cards);
      const cardsSubId = `cards-${++this.subCounter}`;
      let state = { ...this.snapshot.state, cardsSubId, cardsCaughtUp: false };
      // Resubscribe every watched thread from its cursor with a fresh subId (older frames become stale).
      this.resumedSubs.clear();
      const threads = { ...state.threads };
      for (const threadId of this.watched.keys()) {
        const prev = threads[threadId] ?? emptyThread(threadId, null);
        threads[threadId] = { ...prev, subId: `thread-${++this.subCounter}`, caughtUp: false, pageReqId: null, subscriptionError: null, subscriptionErrorCode: null };
      }
      state = { ...state, threads };
      this.setState(state);
      const after = this.snapshot.fromCache ? null : state.cardCursor;
      this.fullSync = after === null ? { subId: cardsSubId, cards: new Set(), bots: new Set() } : null;
      // includeRemote (R-D): remote machines' cards too; a machine-scoped cards_reset then resets that machine only
      // (store.ts). A host without remote cards ignores it and serves local cards.
      this.send({ type: "subscribe_cards", subId: cardsSubId, after, includeRemote: true });
      let resubscribed = threads;
      for (const t of Object.values(threads)) {
        if (!this.watched.has(t.threadId) || !t.subId) continue;
        const next = this.subscribeThreadView(t);
        if (next !== t) resubscribed = { ...resubscribed, [t.threadId]: next };
      }
      if (resubscribed !== threads) this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, ...resubscribed } });
      this.resubscribingThreads = false;
      this.flushOutbox();
      if (this.providerSubscribers() > 0) this.subscribeProviders();
      if (this.projectWatchers.size > 0) this.subscribeProjects();
      if (this.projectCloneWatchers.size > 0) this.subscribeProjectClones();
      if (this.fleetWatchers.size > 0) this.subscribeFleet();
      if (this.inboxWatchers.size > 0) {
        this.inboxResyncAttempts = 0;
        this.subscribeInbox();
      }
      if (this.usageWatchers > 0) this.subscribeUsage();
      this.phonesFeed.onOpen();
      this.pullRequestRefreshesFeed.onOpen();
      this.artifactsFeed.onOpen();
      this.memoryFeed.onOpen();
      this.fleetUsageFeed.onOpen();
      this.attentionFeed.onOpen();
      this.remoteProjectsFeed.onOpen();
      this.hostStatusFeed.onOpen();
      this.remoteSettingsFeeds.onOpen();
      this.remoteStorage.onOpen();
      this.machineInterest.onOpen();
      if (this.settingsWatchers.size > 0) this.subscribeSettings();
      if (this.cleanupWatchers.size > 0) this.subscribeStorageCleanup();
      for (const watch of this.terminalWatches) this.subscribeTerminal(watch);
      for (const watch of this.workspaceWatches) this.subscribeWorkspace(watch);
      for (const watch of this.pullRequestWatches) this.subscribePullRequestWatch(watch);
      for (const watch of this.vcsStatusWatches) this.subscribeVcsStatusWatch(watch);
      for (const watch of this.vcsBranchWatches) this.subscribeVcsBranchWatch(watch);
      for (const watch of this.previewFrameWatches) this.subscribePreviewFrameWatch(watch);
    } else if (s === "closed") {
      this.cleanupSubId = null;
      this.resetCleanupRuns();
      this.setCleanupFeed(NO_STORAGE_CLEANUP);
      this.remoteStorage.onClosed();
      this.inboxSubId = null;
      this.clearInboxPartial();
      this.inboxResyncAttempts = 0;
      this.clearInboxResyncTimer();
      this.usageSubId = null;
      for (const waiter of this.usagePending.values()) {
        clearTimeout(waiter.timer);
        waiter.resolve(null);
      }
      this.usagePending.clear();
      this.phonesFeed.onClosed();
      this.pullRequestRefreshesFeed.onClosed();
      this.artifactsFeed.onClosed();
      this.memoryFeed.onClosed();
      this.fleetUsageFeed.onClosed();
      this.attentionFeed.onClosed();
      this.remoteProjectsFeed.onClosed();
      this.hostStatusFeed.onClosed();
      this.remoteSettingsFeeds.onClosed();
      this.machineInterest.onClosed();
      this.resetMachineOpenStates();
      // The providers subscription ends with the connection: its list stays as history, a refusal does not carry over.
      if (this.providerSubscribers() > 0) {
        this.providersSubId = null;
        this.publishProviderFeed({ generation: this.providerFeed.generation + 1, status: "disconnected", refusal: null });
      }
      this.terminalSubs.clear();
      for (const watch of this.terminalWatches) watch.subId = null;
      this.workspaceSubs.clear();
      for (const watch of this.workspaceWatches) watch.subId = null;
      this.pullRequestSubs.clear();
      for (const watch of this.pullRequestWatches) watch.subId = null;
      this.vcsStatusSubs.clear();
      for (const watch of this.vcsStatusWatches) watch.subId = null;
      this.vcsBranchSubs.clear();
      for (const watch of this.vcsBranchWatches) watch.subId = null;
      this.previewDisconnectEpoch += 1;
      this.previewFrameSubs.clear();
      for (const watch of this.previewFrameWatches) {
        watch.subId = null;
        watch.onDisconnect?.();
      }
      this.terminalInput.clear();
      this.outbox.onDisconnect();
      for (const [reqId, resolve] of this.pending) {
        const readOnly = this.pendingReadOnly.delete(reqId);
        resolve({
          type: "command_result",
          reqId,
          ok: false,
          error: readOnly
            ? { code: "unavailable", reason: "disconnected", message: "Lost the connection to the host before it answered.", retryable: true }
            : { code: "unknown_outcome", reason: "disconnected", message: "Lost the connection before the host answered. The action may have completed; check its state before trying again.", retryable: false },
        });
      }
      this.pending.clear();
      this.pendingReadOnly.clear();
      this.gitActionProgressListeners.clear();
      this.forwardReadReqIds.clear();
      this.appearanceReqIds.clear();
      this.clientSettingsReqIds.clear();
      this.fleetUpdateReqIds.clear();
      for (const { reject, timer } of this.vcsPending.values()) {
        clearTimeout(timer);
        reject(new Error("Lost the connection to the host before it answered."));
      }
      this.vcsPending.clear();
      for (const waiter of this.agentPages.values()) { clearTimeout(waiter.timer); waiter.reject?.(new Error("Lost the connection to the host before it answered.")); }
      this.agentPages.clear();
      this.clearAllAgentCursorsInternal();
      this.clearBrowserOwners(null);
    }
  }

  protected subscribeViewsWaitingForTheirMachine() {
    if (this.cardDraft) this.publishCards();
    const s = this.snapshot.state;
    let threads: Record<string, ThreadView> | null = null;
    for (const [threadId, view] of Object.entries(s.threads)) {
      if (view.subscriptionError !== REMOTE_MACHINE_UNAVAILABLE || !view.subId || !this.watched.has(threadId)) continue;
      if (!s.cards[threadId]?.machine) continue;
      (threads ??= { ...s.threads })[threadId] = this.subscribeThreadView({ ...view, subscriptionError: null, subscriptionErrorCode: null });
    }
    if (threads) this.setState({ ...this.snapshot.state, threads });
  }

  /** The no-cursor subscription's answer (see fullSync). True when the frame is handled here. */
  protected applyFullSync(frame: HostFrame): boolean {
    const full = this.fullSync;
    if (!full || !("subId" in frame) || frame.subId !== full.subId) return false;
    const s = this.snapshot.state;
    switch (frame.type) {
      // card_changed is applied (and recorded in full.cards) by onFrame's card draft.
      case "bot_changed":
        full.bots.add(frame.bot.botId);
        return false;
      case "cards_reset":
        // A machine-scoped reset forgets only that machine's cards (its fresh ones follow); a full one forgets all.
        if (frame.machine) {
          const nodeId = frame.machine.nodeId;
          for (const id of full.cards) if (s.cards[id]?.machine?.nodeId === nodeId) full.cards.delete(id);
          return false;
        }
        full.cards.clear();
        full.bots.clear();
        return false;
      case "cards_caught_up": {
        let droppedCard = false;
        for (const id in s.cards) {
          if (!full.cards.has(id)) { droppedCard = true; break; }
        }
        let cards = s.cards;
        if (droppedCard) {
          const kept: Record<string, ThreadCard> = {};
          for (const id in s.cards) {
            const c = s.cards[id];
            if (c && full.cards.has(id)) kept[id] = c;
          }
          cards = kept;
        }
        let droppedBot = false;
        for (const id in s.bots) {
          if (!full.bots.has(id)) { droppedBot = true; break; }
        }
        let bots = s.bots;
        if (droppedBot) {
          const kept: typeof s.bots = {};
          for (const id in s.bots) {
            const b = s.bots[id];
            if (b && full.bots.has(id)) kept[id] = b;
          }
          bots = kept;
        }
        this.fullSync = null;
        // The host's answer is complete: the cached view is replaced (the real host sends no cards_reset here, which
        // is what cleared fromCache before, so the "Updating" line would never go away).
        this.set({ state: cards === s.cards && bots === s.bots ? s : { ...s, cards, bots }, fromCache: false });
        return false;
      }
      default:
        return false;
    }
  }

  protected syncDeferredRemotePanelWatches() {
    for (const watch of this.workspaceWatches) {
      if (watch.subId !== null) continue;
      const scope = this.workspaceScope(watch.scope);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribeWorkspace(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
    }
    for (const watch of this.terminalWatches) {
      if (watch.subId !== null) continue;
      const resolved = this.resolveTerminalScope(watch.terminalId, watch.scope);
      if (!resolved.machine) continue;
      if (this.remotePanels) {
        this.subscribeTerminal(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(resolved.machine);
        watch.receive({ type: "error", code: err.reason, message: err.message });
      }
    }
    for (const watch of this.pullRequestWatches) {
      if (watch.subId !== null) continue;
      const scope = this.panelThreadFields(watch.threadId, watch.machine);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribePullRequestWatch(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
    }
    for (const watch of this.vcsStatusWatches) {
      if (watch.subId !== null) continue;
      const scope = this.panelThreadFields(watch.threadId, watch.machine);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribeVcsStatusWatch(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
    }
    for (const watch of this.vcsBranchWatches) {
      if (watch.subId !== null) continue;
      const scope = this.panelThreadFields(watch.threadId, watch.machine);
      if (!scope.machine) continue;
      if (this.remotePanels) {
        this.subscribeVcsBranchWatch(watch);
      } else if (this.remotePanelsSupported === false) {
        const err = this.remotePanelsOutdatedError(scope.machine);
        watch.onError?.({ code: err.reason, message: err.message });
      }
    }
  }
}
