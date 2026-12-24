// HostClient layer 9: access refusal, connection state changes (reconnect and resubscribe), full sync and deferred remote
// panel watches. The pure transitions and resets live in @goat2/client connectionLifecycle.ts.
import { LOST_BEFORE_ANSWER, connectionTransition, detachWatches, failPendingCommands, foldFullSyncFrame, freshThreadSubscriptions, resumeViewsAwaitingMachine, reviseThreadViews, settlePendingWaiters, startCardsSubscription, syncDeferredPanelWatches } from "../connectionLifecycle.ts";
import { emptyState, emptyThread } from "../hostStore.ts";
import type { HostFrame, MachineRef } from "@goat2/contracts-rs";
import type { HostAccessRefusal, HostConnectionState } from "../connectionLifecycle.ts";
import { type HostSnapshot, NO_STORAGE_CLEANUP, REMOTE_MACHINE_UNAVAILABLE } from "../clientSharedTypes.ts";
import { HostClientForge } from "./forge.ts";

import { ProjectCardPager } from "../projectPages.ts";
import { ProjectReads } from "./projectReads.ts";
import { cardFrameStep } from "../frameRouter.ts";
import { threadKey, threadKeyParts } from "../threadIdentity.ts";

const lost = () => new Error(LOST_BEFORE_ANSWER);

export abstract class HostClientConnection extends HostClientForge {
  /** This connection's cards subscription asks for launch pages; each connection learns them from its own host_status. */
  private subscribedLaunchPages = false;
  /** This connection's cards subscription asks for cross-machine launch rollup (launch_pages/2). */
  private subscribedCrossMachineLaunchPages = false;
  /** This connection's host refused launch pages: it is not asked again until the next connection. */
  private launchRefused = false;
  /** This connection's host refused crossMachineLaunchChildren: falls back to same-machine launchChildren. */
  private crossMachineLaunchRefused = false;
  /** This connection's cards subscription leaves archived threads to pages (archived_pages/1). */
  protected subscribedArchivedPages = false;
  /** This connection's host refused archivedPages: it is not asked again until the next connection. */
  private archivedRefused = false;
  /** The cards subscription sent with archivedPages, until it is replaced. */
  private archivedSubId: string | null = null;
  /** The host refused archivedPages, or its last status did not name it: the next connection starts without it. */
  private archivedUnsupported = false;
  private pushEnabled = false;
  /** The cards subscription sent with launchChildren, until it is answered or replaced. */
  private launchSubId: string | null = null;

  protected applyCardsCapabilities() {
    if (this.snapshot.connection !== "open") return;
    this.projectPages.setFleetListSupport(this.hostFlags.fleetThreadPages);
    if (this.hostFlags.push && !this.pushEnabled) {
      this.pushEnabled = true;
      // Desktop already batches renders per animation frame; 100 ms is the minimum host window.
      this.send({ type: "set_push", coalesceMs: 100 });
    }
    const wantLaunch = this.hostFlags.launchPages && !this.launchRefused;
    const wantCrossMachine = wantLaunch && this.hostFlags.crossMachineLaunchPages && !this.crossMachineLaunchRefused;
    this.projectPages.setCrossMachineLaunchSupport(wantCrossMachine);
    this.archivedUnsupported = !this.hostFlags.archivedPages;
    const wantArchived = this.hostFlags.archivedPages && !this.archivedRefused;
    const hasLaunch = !wantLaunch || (this.subscribedLaunchPages && (!wantCrossMachine || this.subscribedCrossMachineLaunchPages));
    if (hasLaunch && (!wantArchived || this.subscribedArchivedPages)) return;
    this.resubscribeCards(wantLaunch, wantCrossMachine, wantArchived);
  }

  /** A host that refuses archivedPages, launchChildren or crossMachineLaunchChildren (bad_frame on that subscription):
   * fall back cleanly for the rest of the connection, the newest field first. Returns whether the frame was that
   * refusal. */
  protected refuseCardPages(frame: HostFrame): boolean {
    if (frame.type !== "error" || frame.code !== "bad_frame" || frame.subId === undefined) return false;
    if (frame.subId === this.archivedSubId) {
      this.archivedRefused = true;
      this.archivedUnsupported = true;
      this.resubscribeCards(this.subscribedLaunchPages, this.subscribedCrossMachineLaunchPages, false);
      return true;
    }
    if (frame.subId !== this.launchSubId) return false;
    if (this.subscribedCrossMachineLaunchPages) {
      this.crossMachineLaunchRefused = true;
      this.projectPages.setCrossMachineLaunchSupport(false);
      this.resubscribeCards(true, false, false);
    } else {
      this.launchRefused = true;
      this.projectPages.setCrossMachineLaunchSupport(false);
      this.resubscribeCards(false, false, false);
    }
    return true;
  }

  /** Replaces the cards subscription with a full one (the paged answer decides which cards this client holds). */
  private resubscribeCards(launchChildren: boolean, crossMachineLaunchChildren: boolean, archivedPages: boolean) {
    this.subscribedLaunchPages = launchChildren;
    this.subscribedArchivedPages = archivedPages;
    // The new answer replaces the cards that archived pages brought: their lists read again once it is here.
    this.projectPages.archived.setSupport(false);
    this.subscribedCrossMachineLaunchPages = launchChildren && crossMachineLaunchChildren;
    this.projectPages.setCrossMachineLaunchSupport(this.subscribedCrossMachineLaunchPages);
    const previous = this.snapshot.state.cardsSubId;
    if (previous) this.send({ type: "unsubscribe", subId: previous });
    const subId = `cards-${++this.subCounter}`;
    this.pageReads.cancel(false);
    this.pageAnswers.length = 0;
    this.setState({ ...this.snapshot.state, cardsSubId: subId, cardsCaughtUp: false });
    this.fullSync = startCardsSubscription(subId, true, this.snapshot.state.cardCursor).fullSync;
    this.launchSubId = launchChildren ? subId : null;
    this.archivedSubId = archivedPages ? subId : null;
    this.send({
      type: "subscribe_cards",
      subId,
      after: null,
      includeRemote: true,
      projectPage: {
        kind: "initial",
        ...(launchChildren ? { launchChildren: true } : {}),
        ...(launchChildren && crossMachineLaunchChildren ? { crossMachineLaunchChildren: true } : {}),
        ...(archivedPages ? { archivedPages: true } : {}),
      },
    });
  }
  protected readonly pageReads = new ProjectReads(
    frame => this.send(frame), this.platform.timers, () => `project-page-${++this.subCounter}`,
  );
  protected readonly pageAnswers: Extract<HostFrame, { type: "card_page" }>[] = [];
  readonly projectPages = new ProjectCardPager(
    request => this.pageReads.request(request, this.commandTimeoutMs),
    (cards, request) => {
      const subId = this.snapshot.state.cardsSubId;
      if (!subId) return;
      for (const card of cards) {
        const current = this.cardDraft?.cards ?? this.snapshot.state.cards;
        const key = threadKey(card.id, card.machine);
        if (request.kind === "next" || request.kind === "children" || request.kind === "list") this.transientPageCards.delete(key);
        else if (!current[key]) this.transientPageCards.add(key);
        if (current[key] && current[key].cardSeq >= card.cardSeq) continue;
        const step = cardFrameStep({ type: "card_changed", card, subId }, current, null);
        if (step) this.writeCard(step.key, step.card);
      }
      this.publishCards();
      this.subscribeViewsWaitingForTheirMachine();
    },
  );

  override async searchThreads(...args: Parameters<HostClientForge["searchThreads"]>) {
    const result = await super.searchThreads(...args);
    if (result.ok && this.projectPages.partial && !args[1]?.aborted) {
      // Resolve message-only and title hits before UI project filtering and ranking.
      const keys = result.value.matches.map(hit => threadKey(hit.threadId, hit.host ? { nodeId: hit.host } : null));
      if (!await this.lookupProjectCards(keys)) throw new Error("Could not load matching thread cards");
    }
    return result;
  }

  async lookupProjectCards(keys: readonly string[]): Promise<boolean> {
    const groups = new Map<string | undefined, string[]>();
    const cards = this.cardDraft?.cards ?? this.snapshot.state.cards;
    for (const key of keys) {
      if (cards[key]) continue;
      const remote = threadKeyParts(key);
      const ids = groups.get(remote?.nodeId) ?? [];
      ids.push(remote?.threadId ?? key);
      groups.set(remote?.nodeId, ids);
    }
    return (await Promise.all([...groups].map(([node, ids]) => this.projectPages.lookup(ids, node)))).every(Boolean);
  }

  override close() {
    this.pageReads.cancel(false);
    this.projectPages.disconnect();
    this.cache?.flush?.();
    super.close();
  }

  /** Resets reconnect backoff and triggers an immediate reconnect attempt (H-41). */
  reconnectNow(): void {
    if (this.intentionallyClosed) return;
    this.transport.reconnectNow?.();
  }

  protected onRefusal(reason: HostAccessRefusal) {
    if (this.cardPublishTimer !== null) { this.platform.timers.clearTimeout(this.cardPublishTimer); this.cardPublishTimer = null; }
    if (this.cardPublishFrame !== null) this.platform.cancelAnimationFrame(this.cardPublishFrame);
    this.cardPublishFrame = null;
    this.cardDraft = null;
    this.discardStreamDrafts();
    this.fullSync = null;
    this.closedThreads = [];
    this.pageReads.cancel(false);
    this.pageAnswers.length = 0;
    this.projectPages.reset();
    this.transientPageCards.clear();
    this.cache?.setRefusal?.(reason);
    this.cache?.clear?.();
    this.set({ state: emptyState(), fromCache: false, accessRefused: reason });
  }

  /** The feeds that follow the connection themselves: onOpen subscribes again, onClosed forgets the subscription. */
  private connectionFeeds(): ReadonlyArray<{ onOpen(): void; onClosed(): void }> {
    return [this.phonesFeed, this.pullRequestRefreshesFeed, this.artifactsFeed, this.memoryFeed, this.fleetUsageFeed, this.attentionFeed, this.remoteProjectsFeed, this.threadGroupsFeed, this.hostStatusFeed, this.remoteSettingsFeeds];
  }

  protected onState(s: HostConnectionState) {
    if (this.cardDraft) this.publishCards();
    this.flushStreamDrafts();
    const change = connectionTransition(this.snapshot, s, this.intentionallyClosed);
    this.intentionallyClosed = change.intentionallyClosed;
    if (change.acceptsDevice) {
      this.cache?.setRefusal?.(null);
      this.set({ accessRefused: null });
    }
    const prev = this.snapshot;
    if (change.leftOpen) this.clearBrowserOwners(null);
    this.set({ connection: s, everConnected: change.everConnected, disconnectCount: change.disconnectCount, intentionallyClosed: change.intentionallyClosed });
    if (change.changed) for (const cb of this.connectionListeners) cb();
    if (s === "open") this.resubscribeAfterOpen(prev);
    else if (s === "closed") this.resetAfterClose();
  }

  private resubscribeAfterOpen(prev: HostSnapshot) {
    this.resubscribingThreads = true;
    if (prev.state.cardsCaughtUp && !prev.fromCache) this.rememberUnfencedWatched(prev.state.cards);
    const cardsSubId = `cards-${++this.subCounter}`;
    // Resubscribe every watched thread from its cursor with a fresh subId (older frames become stale).
    this.resumedSubs.clear();
    const threads = freshThreadSubscriptions(this.snapshot.state.threads, this.watched.keys(), (id) => emptyThread(id, null), () => `thread-${++this.subCounter}`);
    const state = { ...this.snapshot.state, cardsSubId, cardsCaughtUp: false, threads };
    this.setState(state);
    // The host behind this address may have changed: launch pages wait for this connection's own host_status.
    this.pushEnabled = false;
    this.subscribedLaunchPages = false;
    this.subscribedCrossMachineLaunchPages = false;
    this.launchRefused = false;
    this.crossMachineLaunchRefused = false;
    this.launchSubId = null;
    this.archivedRefused = false;
    const { after, fullSync } = startCardsSubscription(cardsSubId, this.snapshot.fromCache || this.projectPages.partial, state.cardCursor);
    this.fullSync = fullSync;
    // Unlike launch pages, archived threads do not wait for host_status: they can be most of the first answer. Every
    // host with paged subscriptions refuses an unknown field by subId (refuseCardPages), so an older one costs one
    // more subscription.
    this.subscribedArchivedPages = after === null && !this.archivedUnsupported;
    this.archivedSubId = this.subscribedArchivedPages ? cardsSubId : null;
    // includeRemote (R-D): remote machines' cards too; a machine-scoped cards_reset then resets that machine only
    // (store.ts). A host without remote cards ignores it and serves local cards.
    this.send({ type: "subscribe_cards", subId: cardsSubId, after, includeRemote: true,
      ...(after === null ? { projectPage: { kind: "initial" as const, ...(this.subscribedArchivedPages ? { archivedPages: true } : {}) } } : {}),
    });
    const resubscribed = reviseThreadViews(threads, (t) => (this.watched.has(t.threadId) && t.subId ? this.subscribeThreadView(t) : t));
    if (resubscribed) this.setState({ ...this.snapshot.state, threads: { ...this.snapshot.state.threads, ...resubscribed } });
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
    for (const feed of this.connectionFeeds()) feed.onOpen();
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
    if (this.lastClientPresence) {
      this.send({ type: "set_client_presence", seq: ++this.clientPresenceSeq, ...this.lastClientPresence });
    }
  }

  private resetAfterClose() {
    this.pageReads.cancel(false);
    this.pageAnswers.length = 0;
    this.projectPages.disconnect();
    this.remoteThreadRecovery.clear();
    this.cleanupSubId = null;
    this.resetCleanupRuns();
    this.setCleanupFeed(NO_STORAGE_CLEANUP);
    this.remoteStorage.onClosed();
    this.inboxSubId = null;
    this.clearInboxPartial();
    this.inboxResyncAttempts = 0;
    this.clearInboxResyncTimer();
    this.usageSubId = null;
    settlePendingWaiters(this.usagePending, this.timers.clearTimeout, (waiter) => waiter.resolve(null));
    for (const feed of this.connectionFeeds()) feed.onClosed();
    this.machineInterest.onClosed();
    this.resetMachineOpenStates();
    // The providers subscription ends with the connection: its list stays as history, a refusal does not carry over.
    if (this.providerSubscribers() > 0) {
      this.providersSubId = null;
      this.publishProviderFeed({ generation: this.providerFeed.generation + 1, status: "disconnected", refusal: null });
    }
    detachWatches(this.terminalSubs, this.terminalWatches);
    detachWatches(this.workspaceSubs, this.workspaceWatches);
    detachWatches(this.pullRequestSubs, this.pullRequestWatches);
    detachWatches(this.vcsStatusSubs, this.vcsStatusWatches);
    detachWatches(this.vcsBranchSubs, this.vcsBranchWatches);
    this.previewDisconnectEpoch += 1;
    detachWatches(this.previewFrameSubs, this.previewFrameWatches, (watch) => watch.onDisconnect?.());
    this.terminalInput.clear();
    this.outbox.onDisconnect();
    failPendingCommands(this.pending, this.pendingReadOnly);
    this.gitActionProgressListeners.clear();
    this.forwardReadReqIds.clear();
    this.appearanceReqIds.clear();
    this.clientSettingsReqIds.clear();
    this.fleetUpdateReqIds.clear();
    settlePendingWaiters(this.vcsPending, this.timers.clearTimeout, (waiter) => waiter.reject(lost()));
    settlePendingWaiters(this.agentPages, this.timers.clearTimeout, (waiter) => waiter.reject?.(lost()));
    settlePendingWaiters(this.threadFinds, this.timers.clearTimeout, (waiter) => waiter.reject(lost()));
    this.clearAllAgentCursorsInternal();
    this.clearBrowserOwners(null);
  }

  protected subscribeViewsWaitingForTheirMachine() {
    if (this.cardDraft) this.publishCards();
    const s = this.snapshot.state;
    const threads = resumeViewsAwaitingMachine(s.threads, s.cards, (id) => this.watched.has(id), REMOTE_MACHINE_UNAVAILABLE, (view) => this.subscribeThreadView(view));
    if (threads) this.setState({ ...this.snapshot.state, threads });
  }

  /** The no-cursor subscription's answer (see fullSync; card_changed is recorded in it by onFrame's card draft). Always
   * false: the frame still goes on to the store. */
  protected applyFullSync(frame: HostFrame): boolean {
    if (!this.fullSync) return false;
    const s = this.snapshot.state;
    const caughtUp = foldFullSyncFrame(this.fullSync, frame, s.cards, s.bots);
    if (!caughtUp) return false;
    this.fullSync = null;
    // The host's answer is complete: the cached view is replaced (the real host sends no cards_reset here, which
    // is what cleared fromCache before, so the "Updating" line would never go away).
    this.set({ state: caughtUp.cards === s.cards && caughtUp.bots === s.bots ? s : { ...s, ...caughtUp }, fromCache: false });
    return false;
  }

  protected syncDeferredRemotePanelWatches() {
    const support = { remotePanels: this.hostFlags.remotePanels, remotePanelsSupported: this.hostFlags.remotePanelsSupported };
    const outdated = (machine: MachineRef) => {
      const err = this.remotePanelsOutdatedError(machine);
      return { code: err.reason, message: err.message };
    };
    const threadMachine = (watch: { readonly threadId?: string | undefined; readonly machine?: MachineRef | undefined }) => this.panelThreadFields(watch.threadId, watch.machine).machine;
    syncDeferredPanelWatches(this.workspaceWatches, support, (w) => this.workspaceScope(w.scope).machine, (w) => this.subscribeWorkspace(w), (w, m) => w.receive({ type: "error", ...outdated(m) }));
    syncDeferredPanelWatches(this.terminalWatches, support, (w) => this.resolveTerminalScope(w.terminalId, w.scope).machine, (w) => this.subscribeTerminal(w), (w, m) => w.receive({ type: "error", ...outdated(m) }));
    syncDeferredPanelWatches(this.pullRequestWatches, support, threadMachine, (w) => this.subscribePullRequestWatch(w), (w, m) => w.onError?.(outdated(m)));
    syncDeferredPanelWatches(this.vcsStatusWatches, support, threadMachine, (w) => this.subscribeVcsStatusWatch(w), (w, m) => w.onError?.(outdated(m)));
    syncDeferredPanelWatches(this.vcsBranchWatches, support, threadMachine, (w) => this.subscribeVcsBranchWatch(w), (w, m) => w.onError?.(outdated(m)));
  }
}
