// HostClient layer 9: access refusal, connection state changes (reconnect and resubscribe), full sync and deferred remote
// panel watches. The pure transitions and resets live in @goat2/client connectionLifecycle.ts.
import { LOST_BEFORE_ANSWER, connectionTransition, detachWatches, failPendingCommands, foldFullSyncFrame, freshThreadSubscriptions, resumeViewsAwaitingMachine, reviseThreadViews, settlePendingWaiters, startCardsSubscription, syncDeferredPanelWatches } from "../connectionLifecycle.ts";
import { emptyState, emptyThread } from "../hostStore.ts";
import type { ClientFrame, HostFrame, MachineRef, ProjectCardRequest, ThreadCard } from "@goat2/contracts-rs";
import type { JoinedFeed } from "./platform.ts";
import type { HostAccessRefusal, HostConnectionState } from "../connectionLifecycle.ts";
import { type HostSnapshot, NO_STORAGE_CLEANUP, REMOTE_MACHINE_UNAVAILABLE } from "../clientSharedTypes.ts";
import { HostClientForge } from "./forge.ts";

import type { TimerPort } from "../ports.ts";
import { ProjectCardPager, type ProjectPageAnswer } from "../projectPages.ts";
import { ProjectReads, ProjectReadTimeout } from "./projectReads.ts";
import { cardFrameStep } from "../frameRouter.ts";
import { threadKey, threadKeyParts } from "../threadIdentity.ts";

const lost = () => new Error(LOST_BEFORE_ANSWER);

/** Steps of cards paging, each with everything below it: project pages, launch_pages/1, /2 and /3. */
const PAGING = { projects: 0, launches: 1, fleetLaunches: 2, descendants: 3 } as const;
type CardsPaging = (typeof PAGING)[keyof typeof PAGING];
/** Longest a first cards subscription waits for host_status before it goes out with project pages only. */
export const CARDS_STATUS_WAIT_MS = 250;

export abstract class HostClientConnection extends HostClientForge {
  /** What this connection's cards subscription asks the host to hold back; each connection learns it from its own
   * host_status. */
  private subscribedPaging: CardsPaging = PAGING.projects;
  /** The most this connection's host takes: one step less after each refusal (bad_frame). */
  private pagingLimit: CardsPaging = PAGING.descendants;
  private pageReadTimedOut = false;
  /** This connection's cards subscription leaves archived threads to pages (archived_pages/1). */
  protected subscribedArchivedPages = false;
  /** The host refused archivedPages, or its last status did not name it: the next connection starts without it. */
  private archivedUnsupported = false;
  /** This connection's host refused archivedPages: it is not asked again until the next connection. */
  private archivedRefused = false;
  private pushEnabled = false;
  /** The cards subscription sent with a field an older host refuses, until it is answered or replaced. */
  private pagedSubId: string | null = null;
  /** A first cards subscription waits this shortly for host_status, so the host does not send every card once
   * unpaged and once paged. */
  private cardsWaitTimer: ReturnType<TimerPort["setTimeout"]> | null = null;

  protected applyCardsCapabilities() {
    if (this.snapshot.connection !== "open") return;
    const flags = this.hostFlags;
    this.projectPages.setFleetListSupport(flags.fleetThreadPages);
    this.projectPages.foldJobs = flags.externalJobs;
    if (flags.push && !this.pushEnabled) {
      this.pushEnabled = true;
      // Desktop already batches renders per animation frame; 100 ms is the minimum host window.
      this.send({ type: "set_push", coalesceMs: 100 });
    }
    const offered = !flags.launchPages ? PAGING.projects : !flags.crossMachineLaunchPages ? PAGING.launches
      : !flags.descendantPages ? PAGING.fleetLaunches : PAGING.descendants;
    const wanted = Math.min(offered, this.pagingLimit) as CardsPaging;
    this.archivedUnsupported = !flags.archivedPages;
    if (this.cardsWaitTimer !== null) { this.sendWaitingCards(wanted); return; }
    this.projectPages.setCrossMachineLaunchSupport(this.subscribedPaging >= PAGING.fleetLaunches);
    if (wanted > this.subscribedPaging || (this.wantsArchivedPages && !this.subscribedArchivedPages)) {
      this.resubscribeCards(Math.max(wanted, this.subscribedPaging) as CardsPaging);
    }
  }

  /** Archived threads can be most of the first answer, so a subscription sent before host_status asks for their pages
   * too. Every host with paged subscriptions refuses an unknown field by subId, so an older one costs one more. */
  private get wantsArchivedPages() { return !this.archivedUnsupported && !this.archivedRefused; }

  /** A host that refuses a paging field (bad_frame on that subscription): ask without archivedPages, then for one step
   * less each time, for the rest of the connection. Returns whether the frame was that refusal. */
  protected refuseCardPages(frame: HostFrame): boolean {
    if (frame.type !== "error" || frame.code !== "bad_frame" || frame.subId === undefined || frame.subId !== this.pagedSubId) return false;
    if (this.subscribedArchivedPages) {
      this.archivedRefused = true;
      this.archivedUnsupported = true;
      this.resubscribeCards(this.subscribedPaging);
      return true;
    }
    this.pagingLimit = Math.max(PAGING.projects, this.subscribedPaging - 1) as CardsPaging;
    this.resubscribeCards(this.pagingLimit);
    return true;
  }

  /** The host holds descendants back on this subscription, so a read's cards leave its held set as it answers. */
  protected get foldsDescendants() { return this.subscribedPaging === PAGING.descendants; }

  /** Sends the first cards subscription of a connection that waited for its host_status. */
  protected sendWaitingCards(paging: CardsPaging = PAGING.projects) {
    if (this.cardsWaitTimer === null) return;
    this.platform.timers.clearTimeout(this.cardsWaitTimer);
    this.cardsWaitTimer = null;
    const subId = this.snapshot.state.cardsSubId;
    if (this.snapshot.connection === "open" && subId) this.subscribePagedCards(subId, paging);
  }

  private subscribePagedCards(subId: string, paging: CardsPaging) {
    const archivedPages = this.wantsArchivedPages;
    this.subscribedPaging = paging;
    this.subscribedArchivedPages = archivedPages;
    // The new answer replaces the cards that archived pages brought: their lists read again once it is here.
    this.projectPages.archived.setSupport(false);
    this.pagedSubId = paging > PAGING.projects || archivedPages ? subId : null;
    this.projectPages.setCrossMachineLaunchSupport(paging >= PAGING.fleetLaunches);
    this.send({
      type: "subscribe_cards",
      subId,
      after: null,
      includeRemote: true,
      projectPage: {
        kind: "initial",
        ...(paging >= PAGING.launches ? { launchChildren: true } : {}),
        ...(paging >= PAGING.fleetLaunches ? { crossMachineLaunchChildren: true } : {}),
        ...(paging >= PAGING.descendants ? { foldDescendants: true } : {}),
        ...(this.projectPages.foldJobs ? { foldExternalJobs: true } : {}),
        ...(archivedPages ? { archivedPages: true } : {}),
      },
    });
  }

  /** Replaces the cards subscription with a full one (the paged answer decides which cards this client holds). */
  private resubscribeCards(paging: CardsPaging) {
    const previous = this.snapshot.state.cardsSubId;
    if (previous) this.send({ type: "unsubscribe", subId: previous });
    const subId = this.nextSubId("cards");
    this.pageReads.cancel(false);
    this.pageAnswers.length = 0;
    this.setState({ ...this.snapshot.state, cardsSubId: subId, cardsCaughtUp: false });
    this.fullSync = startCardsSubscription(subId, true, this.snapshot.state.cardCursor).fullSync;
    this.subscribePagedCards(subId, paging);
  }

  /** One page read. On a foldDescendants subscription the answer counts at once, whatever became of the view that
   * asked: the host sends those cards only once. An answer that never came starts the subscription over, and a second
   * one ends holding descendants back for this connection. */
  private async readPage(request: ProjectCardRequest): Promise<ProjectPageAnswer> {
    const subId = this.snapshot.state.cardsSubId;
    try {
      const answer = await this.pageReads.request(request, this.commandTimeoutMs);
      if (this.foldsDescendants) {
        this.acceptPageCards(answer.cards, request);
        if (request.kind === "children" && subId) this.mergePages({ type: "card_page", subId, update: true, pages: [...answer.pages] }, true);
      }
      return answer;
    } catch (error) {
      if (error instanceof ProjectReadTimeout && this.foldsDescendants && this.snapshot.connection === "open" && this.snapshot.state.cardsSubId === subId) {
        if (this.pageReadTimedOut) this.pagingLimit = PAGING.fleetLaunches;
        this.pageReadTimedOut = true;
        this.resubscribeCards(Math.min(this.subscribedPaging, this.pagingLimit) as CardsPaging);
      }
      throw error;
    }
  }

  /** Merges pages now, or in their order once the full answer they follow is complete. */
  protected mergePages(frame: Extract<HostFrame, { type: "card_page" }>, answered = false) {
    if (this.fullSync || this.pageAnswers.length) this.pageAnswers.push(frame);
    else this.projectPages.merge(frame.pages, answered);
  }

  private acceptPageCards(cards: readonly ThreadCard[], request: ProjectCardRequest) {
    const subId = this.snapshot.state.cardsSubId;
    if (!subId) return;
    for (const card of cards) {
      const current = this.cardDraft?.cards ?? this.snapshot.state.cards;
      const key = threadKey(card.id, card.machine);
      if (request.kind === "next" || request.kind === "children" || request.kind === "list") this.transientPageCards.delete(key);
      else if (!current[key]) this.transientPageCards.add(key);
      // During a full answer the card counts as part of it, or the end of the answer would drop it.
      const full = this.foldsDescendants && this.fullSync?.subId === subId ? this.fullSync.cards : null;
      if (current[key] && current[key].cardSeq >= card.cardSeq && (!full || full.has(key))) continue;
      const step = cardFrameStep({ type: "card_changed", card, subId }, current, full);
      if (step) this.writeCard(step.key, step.card);
    }
    this.publishCards();
    this.subscribeViewsWaitingForTheirMachine();
  }

  /** An open thread shows its subagents and launched threads from the cards: loads the ones the host holds back. All
   * subagents (the Agents panel lists every one), and a first page of launched threads when none was sent. A failed read
   * is tried again when the thread is opened again. */
  protected loadWatchedDescendants(opened?: string) {
    if (!this.foldsDescendants || !this.projectPages.supported) return;
    for (const id of this.watched.keys()) {
      const remote = threadKeyParts(id);
      const [threadId, nodeId] = [remote?.threadId ?? id, remote?.nodeId];
      const subagents = this.projectPages.subagentPage(threadId, nodeId);
      if (subagents && !subagents.loading && (!subagents.failed || id === opened)) void this.projectPages.loadSubagents(threadId, nodeId);
      const launches = this.projectPages.launchPage(threadId, nodeId);
      if (launches && launches.remaining === launches.totalCount && !launches.loading && (!launches.failed || id === opened)) void this.projectPages.nextChildren(threadId, nodeId);
    }
  }

  protected readonly pageReads = new ProjectReads(
    this.sendFrame, this.platform.timers, () => this.nextSubId("project-page"),
    frame => this.groupRollupsFeed.receive(frame),
  );
  protected readonly pageAnswers: Extract<HostFrame, { type: "card_page" }>[] = [];
  readonly projectPages = new ProjectCardPager(
    request => this.readPage(request),
    (cards, request) => this.acceptPageCards(cards, request),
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
    this.stopWaitingCards();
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
    this.terminalScopes.clear();
    this.cache?.setRefusal?.(reason);
    this.cache?.clear?.();
    this.set({ state: emptyState(), fromCache: false, accessRefused: reason });
  }

  /** The feeds that follow the connection themselves: onOpen subscribes again, onClosed forgets the subscription. */
  private connectionFeeds(): ReadonlyArray<{ onOpen(): void; onClosed(): void }> {
    return [this.phonesFeed, this.pullRequestRefreshesFeed, this.artifactsFeed, this.memoryFeed, this.fleetSummaryFeed, this.fleetUsageFeed, this.attentionFeed, this.remoteProjectsFeed, this.threadGroupsFeed, this.groupRollupsFeed, this.hostStatusFeed, this.remoteSettingsFeeds, ...this.joinedFeeds];
  }

  /** Adds a feed whose code loads after the client. It opens, closes and hears frames like the client's own feeds. */
  joinFeed<F extends JoinedFeed>(make: (send: (frame: ClientFrame) => void, nextSubId: (prefix: string) => string) => F): F {
    const feed = make(this.sendFrame, this.nextSubId);
    this.joinedFeeds.push(feed);
    if (this.snapshot.connection === "open") feed.onOpen();
    return feed;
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
    const cardsSubId = this.nextSubId("cards");
    // Resubscribe every watched thread from its cursor with a fresh subId (older frames become stale).
    this.resumedSubs.clear();
    const threads = freshThreadSubscriptions(this.snapshot.state.threads, this.watched.keys(), (id) => emptyThread(id, null), () => this.nextSubId("thread"));
    const state = { ...this.snapshot.state, cardsSubId, cardsCaughtUp: false, threads };
    this.setState(state);
    // The host behind this address may have changed: launch pages wait for this connection's own host_status.
    this.pushEnabled = false;
    this.subscribedPaging = PAGING.projects;
    this.pagingLimit = PAGING.descendants;
    this.pageReadTimedOut = false;
    this.pagedSubId = null;
    this.subscribedArchivedPages = false;
    this.archivedRefused = false;
    const { after, fullSync } = startCardsSubscription(cardsSubId, this.snapshot.fromCache || this.projectPages.partial, state.cardCursor);
    this.fullSync = fullSync;
    // The host behind this address may not know the field: its own host_status turns it on again.
    this.projectPages.foldJobs = false;
    // includeRemote (R-D): remote machines' cards too; a machine-scoped cards_reset then resets that machine only
    // (store.ts). A host without remote cards ignores it and serves local cards.
    if (after === null && !this.cardsWaitForStatus) {
      this.subscribePagedCards(cardsSubId, PAGING.projects);
    } else if (after === null) {
      this.cardsWaitTimer = this.platform.timers.setTimeout(() => this.sendWaitingCards(), CARDS_STATUS_WAIT_MS);
    } else {
      this.send({ type: "subscribe_cards", subId: cardsSubId, after, includeRemote: true });
    }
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

  private stopWaitingCards() {
    if (this.cardsWaitTimer !== null) this.platform.timers.clearTimeout(this.cardsWaitTimer);
    this.cardsWaitTimer = null;
  }

  private resetAfterClose() {
    this.stopWaitingCards();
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
