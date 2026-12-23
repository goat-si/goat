// The automation port implementation (lane P3-B / P3-S): agent tabs, navigation, history, receipts, state events,
// leased CDP calls (admitLeaseCall + closed param/result schemas), observe() snapshots, ring logs, and popup adoption.
// dispose() ends only one port's subscriptions; the ledger and tabs survive across reconnects.
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { agentInputOptionsForCdp } from "../Input.ts";
import { createDocIdentityReader, createSecretFence, filterDraftElements, filterObservationByQuery, liveOriginOf } from "./AutomationSecretFence.ts";
import { normalizePreviewUrl } from "../previewUrl.ts";
import { isSensitiveField, redactText, REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import { createDeliverySessions } from "./DeliverySession.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeLogs, finalizeObservation, logsSlots, observationSlots, type ObservationLimits } from "./Observation.ts";
import { buildObservationDraft } from "./ObservationDraftBuilder.ts";
import { createAutomationActions } from "./AutomationActions.ts";
import { createAgentScopeKeeper, type AgentScopeFields } from "./AutomationAgentScope.ts";
import { createInspectActions } from "./AutomationInspectActions.ts";
import { agentProfileRefusal, createLeapfrogActions, rendererProfileId } from "./AutomationLeapfrogActions.ts";
import { createAutomationCollabGuards } from "./AutomationCollabGuards.ts";
import { enableLeaseFocusEmulation, focusEmulationClaim, maskPendingDialogForThread, observeOpenDialogFastPath, raceCdpSendWithDialog, releaseLeaseFocusEmulation, runWithDragIntercept } from "./AutomationLeaseHelpers.ts";
import { isRendererGone } from "../RendererCrashRecovery.ts";
import { createHeldAgentInput, createHeldInputTracker, GuestInputRefusedError, mergeHeldInput, NOT_DISPATCHED, releaseHeldAgentInput, type HeldInputSnapshot, type InputFlight } from "./AutomationHeldInput.ts";
import { createAutomationLiveControl } from "./AutomationLiveControl.ts";
import { attachAdoptedPopupLifecycle, createAutomationPopupActions, scrubPopupObservationDraft, syntheticPopupTabState } from "./AutomationPopupBridge.ts";
import { canonicalLoopbackOrigin, checkAgentUrlDns, checkAgentUrlSync, type AgentEgressOptions } from "./egressGuard.ts";
import { admitLeaseCall, AUTOMATION_PORT_VERSION, CDP_ALLOWED_EVENTS, createBoundedQueue, createReceiptLedger, deadlineClock, DispatchExpiredError, EFFECTING_CDP_METHODS, newAutomationEpoch, projectCdpEvent, projectCdpResult, refusal, relayDeadlinePassed, toAutomationNavState, type AgentTabRef, type AutomationController, type AutomationEvent, type AutomationPort, type AutomationReceipt, type AutomationRefusal, type CdpLease, type SurfaceResetReason } from "./AutomationPort.ts";
import { MAX_AGENT_TABS, MAX_AGENT_TABS_PER_THREAD, runtimeTabIdFor, type AgentTabRenderer, type AutomationCdpSession, type AutomationTabSource } from "./AutomationPortsContract.ts";
import { createLogCollectors, LOG_TIMESTAMP_THRESHOLD_MS } from "./AutomationPortLogs.ts";
import type { AgentTab } from "./AutomationAgentTab.ts";
import { createAgentTabSleep } from "./AutomationAgentTabSleep.ts";
import { createPersonTabs } from "./AutomationPersonTabs.ts";
import { EffectRefusedError } from "./AutomationRoutes.ts";
import { createAgentActivityTracker, finalizeAgentTabOpen } from "./AutomationTabReadiness.ts";
import { importLocalStorageInIsolatedWorld, type LocalStorageImportInput } from "./localStorageImport.ts";
import { dispatchVirtualClipboardPaste, type VirtualClipboardPasteInput } from "./virtualClipboardPaste.ts";

export { MAX_AGENT_TABS, MAX_AGENT_TABS_PER_THREAD, parseThreadKey, runtimeTabIdFor, type AgentTabRenderer, type AgentTabRendererReadyResult, type AutomationCdpSession, type AutomationTabSource, type ObserveSources } from "./AutomationPortsContract.ts";

export type AutomationPorts = ReturnType<typeof createAutomationPorts>;

export function createAutomationPorts(deps: {
  readonly tabs: AutomationTabSource;
  readonly renderer: AgentTabRenderer;
  readonly epoch?: string;
  readonly newTabId?: () => string;
  readonly now?: () => number;
  /** How long openAgentTab waits for the guest before answering unknown (the open still settles when it attaches). */
  readonly openWaitMs?: number;
  /** Bounded wait after guest attach for the initial navigation to commit before settling openAgentTab (DF-804). */
  readonly openCommitWaitMs?: number;
  readonly egress?: AgentEgressOptions;
  /** Notifies Manager when a tab's agent CDP lease or stepsInFlight transitions between idle and active. */
  readonly onAgentActivityChange?: (runtimeTabId: string, active: boolean) => void;
}) {
  const openWaitMs = deps.openWaitMs ?? 30_000;
  const openCommitWaitMs = Math.max(0, deps.openCommitWaitMs ?? 5_000);
  const isInitialNavSettled = (state: DesktopPreviewTabState | null): boolean =>
    state !== null && (state.navStatus.kind === "Success" || state.navStatus.kind === "LoadFailed");
  const epoch = deps.epoch ?? newAutomationEpoch();
  const now = deps.now ?? Date.now;
  const newTabId = deps.newTabId ?? (() => crypto.randomUUID());
  const ledger = createReceiptLedger(epoch);
  /** The redaction delivery sessions, one per thread (DeliverySession.ts); memory only (owner decision A). */
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  /** Post-fill fence (R1-P1-1): blocks evaluate/screenshots after secret fills until navigation. */
  const fence = createSecretFence();
  const collabGuards = createAutomationCollabGuards();
  const readDoc = createDocIdentityReader(deps.tabs);

  const { start: startLogs, pending: pendingLogs } = createLogCollectors({
    tabs: deps.tabs, now, isDestroyed: () => destroyed,
    onDocument: (runtimeTabId) => { if (fence.hasTabFence(runtimeTabId)) void fence.learnCurrentDoc(runtimeTabId, readDoc); },
  });
  /** runtime tab id -> agent tab. */
  const agentTabs = new Map<string, AgentTab>();
  const emulation = createAgentScopeKeeper({ tabs: deps.tabs, tabOf: (id) => agentTabs.get(id) ?? personTabs.releasingTab(id), tabIds: () => agentTabs.keys(), egress: deps.egress });
  const listeners = new Set<(event: AutomationEvent, threadKey: string) => void>();
  /** Opens waiting for their guest: runtime tab id -> settle. */
  const pendingOpens = new Map<string, (tab: AgentTab) => void>();
  /** Attached opens waiting for initial navigation commit / loading guard readiness (DF-804). */
  const pendingInitialCommits = new Map<string, () => void>();
  let destroyed = false;
  const liveControls = new Set<ReturnType<typeof createAutomationLiveControl>>();
  const clearLiveControlTab = (runtimeTabId: string) => {
    for (const lc of liveControls) lc.forgetTab(runtimeTabId);
  };
  /** Every live lease of every port, so destroy() can end them (review P3 on 6f21f94). */
  const allLeases = new Set<(reason: AutomationRefusal["reason"]) => void>();
  const activity = createAgentActivityTracker({ agentTabs, isDestroyed: () => destroyed, ...(deps.onAgentActivityChange ? { onChange: deps.onAgentActivityChange } : {}) });
  /** P3-09: held-input releases, in-flight agent input and outlived presses per tab (AutomationHeldInput.ts). */
  const heldInput = createHeldInputTracker();
  /** Idle agent tabs may hibernate; the agent's next step wakes them (AutomationAgentTabSleep.ts). */
  const sleep = createAgentTabSleep({ agentTabs, now, state: (id) => deps.tabs.state(id), ...(deps.tabs.guestPartition ? { guestPartition: (id: string) => deps.tabs.guestPartition?.(id) ?? null } : {}), busy: (id) => pendingOpens.has(id) || pendingInitialCommits.has(id) || heldInput.hasLiveLease(id) || heldInput.busy(id), fenced: (id) => fence.hasTabFence(id), ...(deps.renderer.wake ? { wake: deps.renderer.wake } : {}),
    dropGuest: (id, tab) => { tab.logs?.stop(); tab.logs = undefined; tab.network = undefined; tab.networkIdle = undefined; pendingLogs.delete(id); emulation.drop(tab); clearLiveControlTab(id); collabGuards.clearTab(id); },
    closeTab: (id, tab) => { if (tab.claim) return personTabs.release(id); deps.renderer.close({ threadKey: tab.threadKey, tabId: tab.tabId }); finalizeClosedTab(id, tab, deps.tabs.state(id)); } });
  /** Per-popup navigation listener cleanups keyed by popup runtime tabId. */
  const popupCleanups = new Map<string, () => void>();
  const refOf = (runtimeTabId: string, tab: Pick<AgentTab, "threadKey" | "generation">): AgentTabRef => ({ threadId: tab.threadKey, tabId: runtimeTabId, generation: tab.generation });
  const emit = (runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState | null, reset?: SurfaceResetReason, ownerReport = true) => {
    const nav = state ? toAutomationNavState(state.navStatus, state) : { phase: "idle" as const, canGoBack: false, canGoForward: false };
    const event: Extract<AutomationEvent, { kind: "state" }> = {
      kind: "state",
      ref: refOf(runtimeTabId, tab),
      surfaceGeneration: tab.surfaceGeneration,
      controller: tab.controller,
      ...(ownerReport ? {} : { ownerReport: false }),
      nav,
      ...(reset ? { reset } : {}),
    };
    for (const listener of [...listeners]) listener(event, tab.threadKey);
    emulation.afterState(runtimeTabId, tab);
  };
  /** The agent's hold on a tab ends: the page is gone, or (stillOpen) the person keeps it and only its secret fence stays. */
  const finalizeClosedTab = (runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState | null, stillOpen = false) => {
    if (tab.closed) return;
    if (!stillOpen) tab.closed = true;
    tab.asleep = undefined; sleep.forget(runtimeTabId);
    const cleanupPopup = popupCleanups.get(runtimeTabId);
    if (cleanupPopup) { popupCleanups.delete(runtimeTabId); cleanupPopup(); }
    tab.remoteHumanTakeover = false;
    if (!stillOpen) { emulation.drop(tab); fence.onTabClosed(runtimeTabId); }
    clearLiveControlTab(runtimeTabId);
    collabGuards.clearTab(runtimeTabId);
    tab.logs?.stop();
    tab.logs = undefined;
    pendingLogs.delete(runtimeTabId);
    ledger.forThread(tab.threadKey).forgetTab(runtimeTabId);
    // The page lives on, so its leases end as a lost hold: that lets go of pressed buttons and keys, which "closed" does not.
    if (stillOpen) { tab.controller = "none"; emit(runtimeTabId, tab, state, undefined, false); }
    // Out of the registry first: whoever hears of it finds the person's rules back.
    agentTabs.delete(runtimeTabId);
    emit(runtimeTabId, tab, state, "closed");
    activity.clearTab(runtimeTabId);
    const settle = pendingOpens.get(runtimeTabId);
    if (settle) { pendingOpens.delete(runtimeTabId); settle(tab); }
    const settleCommit = pendingInitialCommits.get(runtimeTabId);
    if (settleCommit) { pendingInitialCommits.delete(runtimeTabId); settleCommit(); }
  };
  const personTabs = createPersonTabs({
    tabs: deps.tabs, renderer: deps.renderer, agentTabs, sessions, now, isDestroyed: () => destroyed, refOf, egress: deps.egress,
    opened: (id, tab, state) => { emit(id, tab, state, "opened"); tab.logsStarting = true; void startLogs(id, tab).finally(() => (tab.logsStarting = false)); },
    detach: (id, tab) => finalizeClosedTab(id, tab, deps.tabs.state(id), true),
    clearPage: async (id) => (await emulation.routes.clear(id)) && (await emulation.requestClear(id)),
    dropPage: emulation.drop,
  });
  const offTabs = deps.tabs.subscribe((runtimeTabId, state) => {
    const tab = agentTabs.get(runtimeTabId);
    if (tab === undefined && deps.tabs.state(runtimeTabId) === null) fence.onTabClosed(runtimeTabId); // a released tab keeps its fence until it closes
    if (tab === undefined || tab.closed) return;
    tab.seen = true;
    // A closed tab is gone from the store; its last event is the closed one.
    if (deps.tabs.state(runtimeTabId) === null) {
      if (!tab.asleep) finalizeClosedTab(runtimeTabId, tab, state); // a sleeping tab keeps its record until it wakes or closes
      return;
    }
    // The live indicator delimits input episodes; sticky ownership persists after idle.
    // Input.ts absorbs content-matched remote CDP echoes before writing TabStore, so any
    // state.controller === "human" here is confirmed local desktop input and unconditionally
    // revokes remote takeover (Rules 1 & 4).
    const localRevokedRemote = state.controller === "human" && tab.remoteHumanTakeover === true;
    if (localRevokedRemote) {
      tab.remoteHumanTakeover = false;
      tab.incidentalHumanGesture = false;
      tab.generation += 1;
      for (const lc of liveControls) void lc.releaseHeldOnLocalTakeover(runtimeTabId);
    }
    const humanEpisode = state.controller === "human" && (!tab.humanInputActive || tab.controller !== "human" || localRevokedRemote);
    if (humanEpisode) collabGuards.noteHumanEpisode(runtimeTabId);
    tab.humanInputActive = state.controller === "human";
    let reset: SurfaceResetReason | undefined;
    if (state.controller === "human") {
      const explicit = deps.tabs.isExplicitHumanTakeover?.(runtimeTabId) === true;
      const incidental = !localRevokedRemote && !explicit && deps.tabs.isIncidentalHumanInput?.(runtimeTabId) === true;
      if (tab.controller === "agent") tab.incidentalHumanGesture = incidental;
      else if (!incidental) tab.incidentalHumanGesture = false;
      tab.controller = "human";
    } else if (state.controller === "none" && tab.controller === "human" && tab.remoteHumanTakeover !== true && deps.tabs.isExplicitHumanTakeover?.(runtimeTabId) !== true) {
      if (tab.incidentalHumanGesture === true && deps.tabs.isIncidentalHumanInput?.(runtimeTabId) === true) {
        tab.incidentalHumanGesture = false;
        tab.controller = "agent";
        tab.surfaceGeneration += 1;
        collabGuards.markNeedsFreshObserve(runtimeTabId);
        reset = "returned";
      } else {
        tab.incidentalHumanGesture = false;
      }
    }
    const wasGone = tab.rendererGone === true, crashed = (tab.rendererGone = isRendererGone(state.navStatus)) && !wasGone; // a dead renderer makes refs, leases and collectors as stale as a new guest does
    if (state.webContentsId !== null && (state.webContentsId !== tab.webContentsId || crashed)) {
      if (tab.webContentsId !== null) {
        tab.generation += 1;
        tab.remoteHumanTakeover = false;
        clearLiveControlTab(runtimeTabId);
        reset = "guest_replaced";
        if (state.webContentsId !== tab.webContentsId) fence.onGuestReplaced(runtimeTabId); // a crashed guest keeps its history, and a failed-closed fence
        collabGuards.clearTab(runtimeTabId);
        // A new guest: a new collector (the old one's entries belong to the old page).
        tab.logs?.stop(); tab.logs = undefined; tab.network = undefined; tab.networkIdle = undefined;
        emulation.drop(tab);
        pendingLogs.delete(runtimeTabId);
      } else reset = "opened";
      tab.webContentsId = state.webContentsId;
      tab.surfaceGeneration += 1;
    }
    const url = state.navStatus.kind === "Idle" ? null : state.navStatus.url;
    const urlChanged = url !== null && url !== tab.url;
    if (reset === undefined && state.navStatus.kind === "Loading" && (urlChanged || (tab.lastNavKind !== undefined && tab.lastNavKind !== "Loading"))) {
      tab.surfaceGeneration += 1;
      reset = "navigated";
    }
    tab.url = url; tab.lastNavKind = state.navStatus.kind; // a same-URL main-frame load (a reload) is a new surface too
    if (state.navStatus.kind === "Success") {
      const committedLoopback = canonicalLoopbackOrigin(state.navStatus.url);
      if (tab.inFlightAgentNavOrigin !== null && committedLoopback === tab.inFlightAgentNavOrigin) tab.inFlightAgentNavOrigin = null;
      else if (tab.inFlightAgentNavOrigin === null && tab.authorizedLoopbackOrigin !== null && committedLoopback !== tab.authorizedLoopbackOrigin) tab.authorizedLoopbackOrigin = null;
    }
    if ((urlChanged || state.navStatus.kind === "Success") && !tab.closed && fence.hasTabFence(runtimeTabId)) {
      void fence.learnCurrentDoc(runtimeTabId, readDoc);
    }
    emit(runtimeTabId, tab, state, reset, tab.controller !== "human" || humanEpisode || reset === "guest_replaced");
    sleep.afterState(runtimeTabId, tab, state);
    // (Re)start the collector whenever the tab has a guest and none runs: after the first attach and after a
    // reattach (DevTools closed, a recovered session) the next state event restarts it (review P2 on a2706b1).
    if (tab.webContentsId !== null && tab.logs === undefined && !tab.logsStarting) {
      tab.logsStarting = true;
      void startLogs(runtimeTabId, tab).finally(() => (tab.logsStarting = false));
    }
    if (tab.webContentsId !== null) {
      const settle = pendingOpens.get(runtimeTabId);
      if (settle) { pendingOpens.delete(runtimeTabId); settle(tab); }
      if (isInitialNavSettled(state)) {
        const settleCommit = pendingInitialCommits.get(runtimeTabId);
        if (settleCommit) { pendingInitialCommits.delete(runtimeTabId); settleCommit(); }
      }
    }
  });

  const portFor = (threadKey: string): AutomationPort => {
    let disposed = false;
    const ends = new Set<() => void>();
    /** This port's subscribers (lease events go only to the port that holds the lease). */
    const own = new Set<(event: AutomationEvent) => void>();
    /** Live leases of this port: lease id -> its tab and end (one per tab: review P2 on 6f21f94). */
    const leases = new Map<string, { readonly tabId: string; readonly end: (reason: AutomationRefusal["reason"]) => void }>();
    let leaseSeq = 0;
    const offState = (() => {
      // A state change that ends the agent's hold on a tab ends its leases.
      const onState = (event: AutomationEvent, eventThread: string) => {
        if (eventThread !== threadKey || event.kind !== "state") return;
        for (const lease of [...leases.values()]) {
          if (lease.tabId !== event.ref.tabId) continue;
          if (event.reset === "closed") lease.end("tab_closed");
          else if (event.reset === "guest_replaced") lease.end("stale_generation");
          else if (event.controller === "human") lease.end("user_in_control");
          else if (event.controller !== "agent") lease.end("not_in_control");
        }
      };
      listeners.add(onState);
      return () => listeners.delete(onState);
    })();
    const threadLedger = () => ledger.forThread(threadKey);
    const liveWithOwner = (
      ref: AgentTabRef,
      allowHumanOwner: boolean,
      allowAsleep = false,
    ): { tab: AgentTab; state: DesktopPreviewTabState } | AutomationRefusal => {
      if (disposed || destroyed) return refusal("disconnected", "This automation port was disposed.");
      if (ref.threadId !== threadKey) return refusal("not_owner", `Tab ${ref.tabId} is not this thread's.`);
      const tab = agentTabs.get(ref.tabId);
      const state = deps.tabs.state(ref.tabId);
      if (tab === undefined || tab.threadKey !== threadKey) return refusal(tab ? "not_owner" : "tab_closed", `Tab ${ref.tabId} is not an open agent tab of this thread.`);
      if (tab.closed || (state === null && !tab.asleep)) return refusal("tab_closed", `Tab ${ref.tabId} is closed.`);
      if (tab.generation !== ref.generation) return refusal("stale_generation", `Tab ${ref.tabId} is at generation ${tab.generation}, not ${ref.generation}.`);
      if (tab.asleep && !allowAsleep) return refusal("unavailable", `Tab ${ref.tabId} was asleep and its page is not back yet; try again.`);
      if (tab.controller === "human" || state?.controller === "human") {
        if (!allowHumanOwner || tab.remoteHumanTakeover !== true) return refusal("user_in_control", "The person has control of this tab.");
      } else if (tab.controller !== "agent") return refusal("not_in_control", `Tab ${ref.tabId} is not under agent control.`);
      tab.lastTouchAt = now();
      return { tab, state: state ?? (tab.asleep as NonNullable<AgentTab["asleep"]>).state };
    };
    const live = (ref: AgentTabRef): { tab: AgentTab; state: DesktopPreviewTabState } | AutomationRefusal =>
      liveWithOwner(ref, false);
    /** Asked right before a page call that waited: the tab may have closed, been given back or got a new guest meanwhile. */
    const held = (ref: AgentTabRef) => (): boolean => agentTabs.get(ref.tabId)?.generation === ref.generation;
    /** Reserve, run, settle: a throw after dispatch began answers unknown (it may have reached the page). */
    const effect = async (
      requestId: string,
      fingerprint: string,
      ref: AgentTabRef,
      run: () => Promise<void>,
      deadlineAt?: number,
      skipCollabGuard = false,
    ): Promise<AutomationReceipt> => {
      const reservation = threadLedger().reserve(requestId, fingerprint);
      if (reservation.kind !== "new") return reservation.receipt;
      const touched = agentTabs.get(ref.tabId);
      if (touched) {
        const at = now();
        touched.lastEffectAt = at;
        // Download waits start at the agent's latest page action; emulate, route and unroute start no download.
        if (!skipCollabGuard) touched.lastEffectStartedAt = at;
      }
      // Expired before anything ran: settled as refused, so a repeat of the id answers the same (P3-S relay).
      const expired = () => threadLedger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      if (relayDeadlinePassed(requestId, deadlineAt)) return expired();
      if (!skipCollabGuard) {
        const blocked = collabGuards.checkMutationAllowed(ref.tabId);
        if (blocked) return threadLedger().settle(requestId, blocked);
      }
      if (touched) { touched.stepsInFlight = (touched.stepsInFlight ?? 0) + 1; activity.sync(ref.tabId); }
      try {
        await run();
        return threadLedger().settle(requestId, { kind: "dispatched", requestId, ref, at: now() });
      } catch (error) {
        if (error instanceof DispatchExpiredError) return expired();
        if (error instanceof EffectRefusedError) return threadLedger().settle(requestId, error.refusal);
        if (!skipCollabGuard) collabGuards.latchUnknownEffect(ref.tabId, requestId, fingerprint.split("|", 1)[0] ?? "effect", now());
        return threadLedger().settle(requestId, { kind: "unknown", requestId, ref, at: now(), reason: "lost_channel" });
      } finally {
        if (touched) { touched.stepsInFlight = Math.max(0, (touched.stepsInFlight ?? 1) - 1); activity.sync(ref.tabId); }
      }
    };
    /**
     * The debugger session for a page write that runs script outside the leased calls: refused, with nothing sent, on a page
     * a secret was filled into and while an unknown effect or a person's edits must be read back first.
     */
    const pageWriteSession = async (ref: AgentTabRef, what: string): Promise<AutomationCdpSession | AutomationRefusal> => {
      const admitted = () => {
        const checked = live(ref);
        return "kind" in checked ? checked : (collabGuards.checkMutationAllowed(ref.tabId) ?? checked);
      };
      const first = admitted();
      if ("kind" in first) return first;
      const cdp = await deps.tabs.cdp(ref.tabId);
      if (cdp === null || typeof cdp === "string" || cdp.devtoolsOpen()) return refusal("unavailable", `CDP session unavailable for ${what}.`);
      const origin = liveOriginOf(first.state, first.tab.url);
      if (await fence.isFenced(ref.tabId, threadKey, origin, readDoc, typeof deps.tabs.mainFrameHistoryEntryId === "function")) {
        return refusal("redaction_refused", `The ${what} is unavailable after filling a secret until the filled page navigates to a new document or closes.`);
      }
      // The person may have taken the tab, or the page moved, while the document was read.
      const last = admitted();
      if ("kind" in last) return last;
      return liveOriginOf(last.state, last.tab.url) === origin ? cdp : refusal("stale_generation", `The page changed before the ${what}; nothing was sent.`);
    };
    const needsDnsCheck = deps.egress?.dnsCheck === true || deps.egress?.lookup !== undefined;
    const notYet = (what: string) => refusal("method_not_allowed", `${what} is not available on this desktop build yet.`);
    const liveControl = createAutomationLiveControl({
      threadKey,
      tabs: deps.tabs,
      agentTabs,
      getSession: async (runtimeTabId) => {
        const res = await deps.tabs.cdp(runtimeTabId);
        return typeof res === "object" && res !== null ? res : null;
      },
      isDisposed: () => disposed || destroyed,
      emitState: (runtimeTabId, tab, state) => emit(runtimeTabId, tab as AgentTab, state),
      validateNavigationUrl: async (url) => {
        const checkedUrl = checkAgentUrlSync(url, deps.egress);
        if ("kind" in checkedUrl) return checkedUrl;
        if (needsDnsCheck) {
          const dnsBad = await checkAgentUrlDns(checkedUrl.normalized, deps.egress);
          if (dnsBad) return dnsBad;
        }
        return checkedUrl;
      },
      onAfterNavigate: async (runtimeTabId) => { if (fence.hasTabFence(runtimeTabId)) await fence.learnCurrentDoc(runtimeTabId, readDoc); },
    });
    liveControls.add(liveControl);
    const actions = createAutomationActions({
      threadKey,
      tabs: deps.tabs,
      agentTabs,
      sessions,
      fence,
      collabGuards,
      now,
      isDisposed: () => disposed || destroyed,
      refOf,
      live,
      liveForLiveFrame: liveWithOwner,
      ledger: threadLedger,
      emitState: (runtimeTabId, tab, state) => emit(runtimeTabId, tab as AgentTab, state),
      effect,
    });

    const port: AutomationPort = {
      version: AUTOMATION_PORT_VERSION,
      threadId: threadKey,
      epoch,
      async openAgentTab({ requestId, url, deadlineAt, profile }) {
        if (disposed || destroyed) return refusal("disconnected", "This automation port was disposed.");
        if (relayDeadlinePassed(requestId, deadlineAt)) return refusal("expired", "The deadline passed before the browser acted.");
        const checkedUrl = checkAgentUrlSync(url, deps.egress);
        if ("kind" in checkedUrl) return checkedUrl;
        if (needsDnsCheck) { const dnsBad = await checkAgentUrlDns(checkedUrl.normalized, deps.egress); if (dnsBad) return dnsBad; }
        const badProfile = profile ? agentProfileRefusal(deps.tabs, threadKey, profile) : null; if (badProfile) return badProfile;
        const reservation = threadLedger().reserveOpen(requestId, url);
        if (reservation.kind === "refused") return reservation.receipt;
        if (reservation.kind === "unknown") return reservation.receipt;
        if (reservation.kind === "tab") return reservation.ref;
        // The cap applies to new opens only, after the id lookup, so a retry of an earlier open still answers its tab
        // (review P1 on c5db94a); the refusal is settled, so a retry of this id answers it too.
        const open = [...agentTabs.values()].filter((each) => !each.closed);
        if (open.filter((each) => each.threadKey === threadKey).length >= MAX_AGENT_TABS_PER_THREAD || open.length >= MAX_AGENT_TABS) {
          const refused = refusal("tab_limit", "Too many agent tabs are open; close one first.");
          threadLedger().settleOpen(requestId, refused);
          return refused;
        }
        const tabId = newTabId();
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId);
        if (runtimeTabId === null) {
          const refused = refusal("not_owner", "The thread key is not a scoped thread key.");
          threadLedger().settleOpen(requestId, refused);
          return refused;
        }
        if (deps.renderer.ensureReady) {
          let ready: { readonly ok: true } | { readonly ok: false; readonly reason: "unavailable" | "expired" | "disconnected"; readonly diagnostic: string };
          try {
            ready = await deps.renderer.ensureReady({ requestId, ...(deadlineAt === undefined ? {} : { deadlineAt }) });
          } catch {
            ready = { ok: false, reason: "unavailable", diagnostic: "The desktop renderer could not be prepared; nothing was sent." };
          }
          if (disposed || destroyed) {
            const refused = refusal("disconnected", "This automation port was disposed.");
            threadLedger().settleOpen(requestId, refused);
            return refused;
          }
          if (relayDeadlinePassed(requestId, deadlineAt)) {
            const expired = refusal("expired", "The deadline passed before the browser acted.");
            threadLedger().settleOpen(requestId, expired);
            return expired;
          }
          if (!ready.ok) {
            const refused = refusal(ready.reason, ready.diagnostic);
            threadLedger().settleOpen(requestId, refused);
            return refused;
          }
          const openAfterReady = [...agentTabs.values()].filter((each) => !each.closed);
          if (openAfterReady.filter((each) => each.threadKey === threadKey).length >= MAX_AGENT_TABS_PER_THREAD || openAfterReady.length >= MAX_AGENT_TABS) {
            const refused = refusal("tab_limit", "Too many agent tabs are open; close one first.");
            threadLedger().settleOpen(requestId, refused);
            return refused;
          }
        }
        const loopbackOrigin = canonicalLoopbackOrigin(checkedUrl.normalized);
        const openAt = now();
        const tab: AgentTab = { threadKey, tabId, origin: "agent", seen: false, generation: 1, surfaceGeneration: 0, controller: "agent", humanInputActive: false, webContentsId: null, url: null, authorizedLoopbackOrigin: loopbackOrigin, inFlightAgentNavOrigin: loopbackOrigin, closed: false, kept: false, lastTouchAt: openAt, lastEffectStartedAt: openAt };
        agentTabs.set(runtimeTabId, tab);
        const startedAt = deadlineClock();
        const attached = new Promise<AgentTab>((resolve) => pendingOpens.set(runtimeTabId, resolve));
        const completed = attached.then((settled) =>
          finalizeAgentTabOpen({
            settled, requestId, runtimeTabId, threadKey, url, startedAt, openWaitMs, openCommitWaitMs,
            ...(profile ? { profile } : {}), ...(deadlineAt !== undefined ? { deadlineAt } : {}),
            tabs: deps.tabs, pendingInitialCommits, now,
            isInitialNavSettled: () => isInitialNavSettled(deps.tabs.state(runtimeTabId)),
            isCancelled: () => destroyed || disposed,
            refOf: () => refOf(runtimeTabId, settled),
            closeUnready: () => { deps.renderer.close({ threadKey, tabId }); finalizeClosedTab(runtimeTabId, settled, deps.tabs.state(runtimeTabId)); },
            settleOpen: (outcome, alive) => threadLedger().settleOpen(requestId, outcome, alive),
          }),
        );
        // A profile tab opens on about:blank and loads the page only after its partition was read back (AutomationLeapfrogActions.ts).
        const openDispatch = deps.renderer.open({ threadKey, tabId, url: profile ? "about:blank" : url, ...(profile ? { profileId: rendererProfileId(profile) } : {}), ...(deadlineAt === undefined ? {} : { deadlineAt }) });
        if (openDispatch === false || openDispatch === "unavailable") {
          // Main dropped it before anything reached the renderer: expired or no ready renderer (nothingSent: true).
          tab.closed = true;
          agentTabs.delete(runtimeTabId);
          pendingOpens.delete(runtimeTabId);
          const refused =
            openDispatch === false
              ? refusal("expired", "The deadline passed before the browser acted.")
              : refusal("unavailable", "No desktop renderer window is ready to open an agent tab; nothing was sent.");
          threadLedger().settleOpen(requestId, refused);
          return refused;
        }
        let timer: ReturnType<typeof setTimeout> | undefined;
        const waited = await Promise.race([
          attached,
          new Promise<null>((resolve) => (timer = setTimeout(() => resolve(null), openWaitMs))),
        ]);
        clearTimeout(timer);
        if (waited === null) {
          // The renderer never created the tab (no window, an older web build, still loading): forget it and settle the
          // open as not alive, so nothing leaks and a retry opens nothing (review P2 on ba281b4).
          if (!tab.seen) {
            tab.closed = true;
            agentTabs.delete(runtimeTabId);
            pendingOpens.delete(runtimeTabId);
            threadLedger().settleOpen(requestId, refOf(runtimeTabId, tab), false);
            return { kind: "unknown", requestId, reason: "not_in_ledger" };
          }
          // Created but not attached yet: unknown; completed settles ledger only after profile landing + DOM readiness.
          return { kind: "unknown", requestId, reason: "lost_channel" };
        }
        return await completed;
      },
      async closeAgentTab(requestId, ref, options) {
        const checked = liveWithOwner(ref, false, true); // a sleeping tab closes without waking
        if ("kind" in checked) return checked;
        if (checked.tab.origin === "person" && options?.byPerson !== true) return refusal("user_owned_tab", "The person opened this tab; only they close it.");
        const deadlineAt = options?.deadlineAt;
        return effect(
          requestId,
          `close|${ref.tabId}`,
          ref,
          async () => {
            const popup = deps.tabs.getPopup?.(ref.tabId);
            if (popup) {
              finalizeClosedTab(ref.tabId, checked.tab, checked.state);
              popup.close();
              return;
            }
            if (deps.renderer.close({ threadKey, tabId: checked.tab.tabId, ...(deadlineAt === undefined ? {} : { deadlineAt }) }) === false)
              throw new DispatchExpiredError();
            // BD-101: synchronously retire the closed tab before resolving closeAgentTab so listTabs() has zero ghost tabs.
            finalizeClosedTab(ref.tabId, checked.tab, checked.state);
          },
          deadlineAt,
          true,
        );
      },
      async wakeAgentTab(ref, deadlineAt) {
        if (!disposed && !destroyed && ref.threadId === threadKey && agentTabs.get(ref.tabId)?.generation === ref.generation) await sleep.wake(ref.tabId, deadlineAt);
      },
      async navigate(requestId, ref, url, options) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        const checkedUrl = checkAgentUrlSync(url, deps.egress);
        if ("kind" in checkedUrl) return checkedUrl;
        if (needsDnsCheck) { const dnsBad = await checkAgentUrlDns(checkedUrl.normalized, deps.egress); if (dnsBad) return dnsBad; }
        const deadlineAt = options?.deadlineAt;
        return effect(
          requestId,
          `navigate|${ref.tabId}|${url}`,
          ref,
          async () => {
            if (fence.hasTabFence(ref.tabId)) await fence.learnCurrentDoc(ref.tabId, readDoc);
            // A cancel or the deadline can land while the document is read: check again before the tab moves.
            if (relayDeadlinePassed(requestId, deadlineAt) || !held(ref)()) throw new DispatchExpiredError();
            const loopbackOrigin = canonicalLoopbackOrigin(checkedUrl.normalized);
            checked.tab.authorizedLoopbackOrigin = loopbackOrigin;
            checked.tab.inFlightAgentNavOrigin = loopbackOrigin;
            try {
              await deps.tabs.navigate(ref.tabId, url, deadlineAt, held(ref));
            } finally {
              if (checked.tab.inFlightAgentNavOrigin === loopbackOrigin) checked.tab.inFlightAgentNavOrigin = null;
              if (fence.hasTabFence(ref.tabId)) await fence.learnCurrentDoc(ref.tabId, readDoc);
            }
          },
          deadlineAt,
        );
      },
      async history(requestId, ref, direction, options) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        const can = direction === "back" ? checked.state.canGoBack : checked.state.canGoForward;
        if (!can) return refusal("no_history_entry", `Tab ${ref.tabId} has no ${direction} entry.`);
        const deadlineAt = options?.deadlineAt;
        return effect(
          requestId,
          `history|${ref.tabId}|${direction}`,
          ref,
          async () => {
            if (fence.hasTabFence(ref.tabId)) await fence.learnCurrentDoc(ref.tabId, readDoc);
            // A cancel or the deadline can land while the document is read: check again before the tab moves.
            if (relayDeadlinePassed(requestId, deadlineAt) || !held(ref)()) throw new DispatchExpiredError();
            try {
              await (direction === "back" ? deps.tabs.goBack(ref.tabId, deadlineAt, held(ref)) : deps.tabs.goForward(ref.tabId, deadlineAt, held(ref)));
            } finally {
              if (fence.hasTabFence(ref.tabId)) await fence.learnCurrentDoc(ref.tabId, readDoc);
            }
          },
          deadlineAt,
        );
      },
      async cdp(ref) {
        await heldInput.awaitSettled(ref.tabId);
        const checked = live(ref);
        if ("kind" in checked) return checked;
        const session = await deps.tabs.cdp(ref.tabId);
        if (session === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (session === "unavailable") return refusal("lease_lost", "The tab's debugger is not available.");
        if (session === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
        const recheck = live(ref);
        if ("kind" in recheck) return recheck;
        // One live lease per tab and port: a new one ends the previous (its listeners come off the shared debugger).
        const superseded = [...leases.values()].filter((lease) => lease.tabId === ref.tabId);
        for (const lease of superseded) lease.end("lease_lost");
        if (superseded.length > 0 || heldInput.busy(ref.tabId)) {
          // The superseded lease may hold input or still be sending a press: let go of it before this lease's input.
          await heldInput.awaitSettled(ref.tabId);
          const afterRelease = live(ref);
          if ("kind" in afterRelease) return afterRelease;
          for (const lease of [...leases.values()]) if (lease.tabId === ref.tabId) lease.end("lease_lost");
        }
        const leaseId = `lease-${++leaseSeq}`;
        let leaseLive = true;
        let focusEmulated = false;
        const focusClaim = focusEmulationClaim(ref.tabId);
        const offs: Array<() => void> = [];
        // P3-09: what this lease pressed and has not released; let go of when the lease ends partway (takeover, Stop,
        // deadline), on the leased session itself, as GOAT 1's resetPressedInput (actionChannel.ts:113-128).
        const held = createHeldAgentInput();
        let endedBy: AutomationRefusal["reason"] | null = null;
        const releaseHeld = (snapshot: HeldInputSnapshot | null, outlived = false): Promise<void> | null => {
          // A closed or replaced page holds nothing of ours any more.
          if (snapshot === null || endedBy === "tab_closed" || endedBy === "stale_generation") return null;
          // A press a newer lease stopped waiting for landed after that lease's own input: while it is live, releasing now
          // would let go of its button, so it lets go of both when it ends.
          if (outlived && heldInput.hasLiveLease(ref.tabId)) {
            heldInput.defer(ref.tabId, snapshot);
            return null;
          }
          const direct = deps.tabs.dispatchDirectInput;
          // Stale once a new lease stopped waiting for it: then it must not let go of that lease's press.
          const fence = { stale: false };
          // Keys go the way the agent's own keys go (an unfocused webview drops root CDP keys); mouse calls are issued at once.
          const run = () =>
            releaseHeldAgentInput(snapshot, async (method, params) =>
              fence.stale ? {} : method === "Input.dispatchKeyEvent" && direct && (await direct(ref.tabId, method, params)) ? {} : fence.stale ? {} : session.send(method, params));
          const inject = deps.tabs.withAgentInputInjection;
          // A wake that fails (the page stayed frozen) never ran the release: send it on the session anyway.
          const sent = (inject ? inject(ref.tabId, run, { kind: "any" }).catch(() => run()) : run()).catch(() => undefined);
          heldInput.trackRelease(ref.tabId, fence, sent);
          return sent;
        };
        /** Notes an input step; one that landed after the lease ended (the person took over mid-send) is let go at once. */
        const noteHeld = (method: string, params: Record<string, unknown>, receipt: "dispatched" | "unknown", flight?: InputFlight) => {
          held.note(method, params, receipt);
          if (!leaseLive) releaseHeld(held.take(), flight?.outlived === true);
        };
        /** A lease a controller change ended says so (user_in_control, not_in_control), so the host hears of the takeover. */
        const truthful = (refused: AutomationRefusal): AutomationRefusal =>
          refused.reason === "lease_lost" && !leaseLive && (endedBy === "user_in_control" || endedBy === "not_in_control")
            ? refusal(endedBy, `The CDP lease ended: ${endedBy}.`)
            : refused;
        const endLease = (reason: AutomationRefusal["reason"] | null) => {
          if (!leaseLive) return;
          leaseLive = false;
          endedBy = reason;
          const releasing = releaseHeld(mergeHeldInput([held.take(), ...heldInput.takeDeferred(ref.tabId)]));
          if (focusEmulated) {
            focusEmulated = false;
            // Keys released through CDP need the page focused: keep emulation until the release went out.
            if (releasing) void releasing.then(() => releaseLeaseFocusEmulation(session, focusClaim));
            else releaseLeaseFocusEmulation(session, focusClaim);
          }
          leases.delete(leaseId);
          closeSharedLease();
          allLeases.delete(endLease);
          activity.closeLease(ref.tabId);
          for (const off of offs.splice(0)) off();
          if (reason !== null) for (const listener of [...own]) listener({ kind: "lease_lost", ref, leaseId, reason });
        };
        leases.set(leaseId, { tabId: ref.tabId, end: endLease });
        const closeSharedLease = heldInput.openLease(ref.tabId);
        allLeases.add(endLease);
        activity.openLease(ref.tabId);
        offs.push(
          session.onDetach(() => endLease("lease_lost")),
          session.onEvent((method, params) => {
            if (!leaseLive || !CDP_ALLOWED_EVENTS.has(method)) return;
            const current = agentTabs.get(ref.tabId);
            if (current === undefined || current.closed || current.generation !== ref.generation || current.controller !== "agent") return;
            const projected = projectCdpEvent(method, params);
            if (projected === null) return;
            for (const listener of [...own]) listener({ kind: "cdp", ref, leaseId, method, params: projected });
          }),
        );
        const waitForDialogOpen = deps.tabs.waitForDialogOpen;
        focusEmulated = await enableLeaseFocusEmulation(
          session,
          () => leaseLive && !disposed && !destroyed,
          {
            hasOpen: () => deps.tabs.hasOpenDialog?.(ref.tabId) === true,
            ...(waitForDialogOpen ? { waitForOpen: () => waitForDialogOpen(ref.tabId) } : {}),
          },
          undefined,
          focusClaim,
        );
        let leaseEffectStarted = false; const lease: CdpLease = {
          leaseId,
          ref,
          async send(method, params, requestId) {
            const tab = agentTabs.get(ref.tabId);
            const state = deps.tabs.state(ref.tabId);
            const admitted = admitLeaseCall({
              boundThreadId: threadKey,
              ref,
              current: tab && !tab.closed && state ? { threadId: tab.threadKey, generation: tab.generation, controller: state.controller === "human" ? "human" : tab.controller, devtoolsOpen: session.devtoolsOpen() } : null,
              leaseLive: leaseLive && !disposed && !destroyed,
              method,
              ...(params ? { params } : {}),
              ...(requestId ? { requestId } : {}),
            });
            if ("kind" in admitted) return truthful(admitted);
            const rawFrameId = typeof admitted.params["frameId"] === "string" ? admitted.params["frameId"] : undefined;
            const cdpParams =
              rawFrameId !== undefined
                ? Object.fromEntries(Object.entries(admitted.params).filter(([k]) => k !== "frameId"))
                : admitted.params;
            if (!EFFECTING_CDP_METHODS.has(method)) {
              try {
                return { result: projectCdpResult(method, await session.send(method, cdpParams, rawFrameId)) ?? {} };
              } catch {
                // The lease cannot tell a protocol error from a gone debugger: it ends, and the agent leases again.
                endLease("lease_lost");
                return refusal("lease_lost", `${method} failed on the page.`);
              }
            }
            const reservation = threadLedger().reserve(requestId as string, `cdp|${ref.tabId}|${method}|${JSON.stringify(admitted.params)}`);
            if (reservation.kind !== "new") return reservation.kind === "refused" ? reservation.receipt : { result: {}, receipt: reservation.receipt };
            const guardBlocked = collabGuards.checkMutationAllowed(ref.tabId, { allowDialogAnswer: method === "Page.handleJavaScriptDialog" });
            if (guardBlocked) return threadLedger().settle(requestId as string, guardBlocked) as AutomationRefusal;
            // Until this send settles (and noteHeld ran), a new lease on the tab waits: a press landing late is released first.
            const inFlight = heldInput.beginFlight(ref.tabId); if (tab) { const at = now(); tab.lastEffectAt = at; if (!leaseEffectStarted) { tab.lastEffectStartedAt = at; leaseEffectStarted = true; } }
            try {
              if (method === "Page.handleJavaScriptDialog" && deps.tabs.answerJavaScriptDialog) {
                const answered = deps.tabs.answerJavaScriptDialog(ref.tabId, {
                  accept: admitted.params["accept"] === true,
                  ...(typeof admitted.params["promptText"] === "string" ? { promptText: admitted.params["promptText"] } : {}),
                });
                if (answered) {
                  return { result: {}, receipt: threadLedger().settle(requestId as string, { kind: "dispatched", requestId: requestId as string, ref, at: now() }) };
                }
              }
              const inputOpts = agentInputOptionsForCdp(method, cdpParams);
              const innerSend = async (): Promise<unknown> => {
                // The injection wake and the direct path's focus probe wait: input of a lease that ended meanwhile (the
                // person took over, a newer lease stopped waiting) must not reach the page, checked right before each send.
                const admit = () => { if (!(leaseLive && !disposed && !destroyed)) throw NOT_DISPATCHED; };
                admit();
                if ((method === "Input.dispatchKeyEvent" || method === "Input.insertText" || method === "Input.imeSetComposition") && deps.tabs.dispatchDirectInput && await deps.tabs.dispatchDirectInput(ref.tabId, method, cdpParams, admit)) return {};
                admit();
                return session.send(method, cdpParams, rawFrameId);
              };
              const runSend = () => raceCdpSendWithDialog(deps.tabs, ref.tabId, method, innerSend);
              const raw = inputOpts !== null && deps.tabs.withAgentInputInjection ? await deps.tabs.withAgentInputInjection(ref.tabId, runSend, inputOpts) : await runSend();
              const result = projectCdpResult(method, raw) ?? {};
              noteHeld(method, cdpParams, "dispatched", inFlight.flight);
              return { result, receipt: threadLedger().settle(requestId as string, { kind: "dispatched", requestId: requestId as string, ref, at: now() }) };
            } catch (error) {
              if (error === NOT_DISPATCHED) {
                return threadLedger().settle(requestId as string, truthful(refusal("lease_lost", `The CDP lease ended before ${method} went out.`))) as AutomationRefusal;
              }
              if (error instanceof GuestInputRefusedError) return threadLedger().settle(requestId as string, truthful(refusal("unavailable", error.message))) as AutomationRefusal;
              if (method === "Page.handleJavaScriptDialog" && /No dialog is showing/i.test(error instanceof Error ? error.message : String(error))) {
                return threadLedger().settle(requestId as string, refusal("unavailable", "No JavaScript dialog is currently open.")) as AutomationRefusal;
              }
              noteHeld(method, cdpParams, "unknown", inFlight.flight);
              collabGuards.latchUnknownEffect(ref.tabId, requestId as string, method, now());
              return { result: {}, receipt: threadLedger().settle(requestId as string, { kind: "unknown", requestId: requestId as string, ref, at: now(), reason: "lost_channel" }) };
            } finally {
              inFlight.land();
            }
          },
          withDragIntercept: (run) => {
            const inject = deps.tabs.withAgentInputInjection;
            return runWithDragIntercept({
              session, ref, now, reserve: (id, fp) => threadLedger().reserve(id, fp), settle: (id, rc) => threadLedger().settle(id, rc),
              // An intercepted drop ends Chromium's drag, which consumed the press (Playwright sends no mouseReleased then).
              run: (state) => run({ ...state, dispatchIntercepted: async (type, x, y, id, text) => {
                // Taken before the drop goes out: a takeover while it is in flight must not reset a drag it ended.
                const pressed = type === "drop" ? held.heldButtons() : [];
                if (type === "drop") held.consumeButtons();
                const answer = await state.dispatchIntercepted(type, x, y, id, text);
                // Refused before sending: the drag is still on, so its press is still ours to release.
                if (type === "drop" && "kind" in answer && leaseLive) held.restoreButtons(pressed);
                else if (type === "drop" && "kind" in answer) releaseHeld(pressed.length > 0 ? { buttons: pressed, keys: [] } : null);
                return answer;
              } }),
              checkMutationAllowed: () => collabGuards.checkMutationAllowed(ref.tabId), latchUnknown: (id) => collabGuards.latchUnknownEffect(ref.tabId, id, "Input.dispatchDragEvent", now()),
              admit: (p, id) => { const t = agentTabs.get(ref.tabId), s = deps.tabs.state(ref.tabId), a = admitLeaseCall({ boundThreadId: threadKey, ref, current: t && !t.closed && s ? { threadId: t.threadKey, generation: t.generation, controller: t.controller, devtoolsOpen: session.devtoolsOpen() } : null, leaseLive: leaseLive && !disposed && !destroyed, method: "Input.dispatchDragEvent", params: { type: p["type"], x: p["x"], y: p["y"], data: { items: [], dragOperationsMask: 1 } }, requestId: id }); return "kind" in a ? truthful(a) : null; },
              ...(inject ? { withPointerInjection: (fn: () => Promise<unknown>) => inject(ref.tabId, fn, { kind: "pointer" }) } : {}),
            });
          },
          end() { endLease(null); },
        };
        return lease;
      },
      async observe(ref, options) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        if (deps.tabs.hasOpenDialog?.(ref.tabId) === true) {
          const readCookies = deps.tabs.readCookies;
          const alerts = deps.tabs.recentAlerts?.(ref.tabId);
          const fast = await observeOpenDialogFastPath({ ref, threadKey, surfaceGeneration: checked.tab.surfaceGeneration, isPopup: checked.tab.isPopup === true, fallbackUrl: checked.tab.url, state: checked.state, dialog: deps.tabs.observedDialog?.(ref.tabId) ?? null, ...(alerts && alerts.length > 0 ? { recentAlerts: alerts } : {}), ...(readCookies ? { readCookies: () => readCookies(ref.tabId) } : {}), ...(options?.limits ? { requestedLimits: options.limits } : {}), sessions });
          if (!("kind" in fast)) collabGuards.markObserved(ref.tabId); return fast;
        }
        let scopeNodeId: number | null | undefined;
        if (options?.scope !== undefined) {
          if (!deps.tabs.querySelector) return refusal("unavailable", "Selector lookup is not wired on this desktop build.");
          const queried = await deps.tabs.querySelector(ref.tabId, options.scope);
          if (queried === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
          if (queried === "unavailable") return refusal("unavailable", "Scope lookup failed; try again.");
          if (queried === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
          scopeNodeId = queried.backendNodeId;
        }
        const sources = await deps.tabs.observeSources(ref.tabId);
        if (sources === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (sources === "unavailable") return refusal("unavailable", "The page could not be read (too large, or the debugger failed); try again.");
        if (sources === null) return refusal("tab_closed", `Tab ${ref.tabId} has no live page.`);
        const recheck = live(ref);
        if ("kind" in recheck) return recheck;
        const { draft: initialDraft, sensitiveValues: baseSensitiveValues } = buildObservationDraft({
          ref, surfaceGeneration: recheck.tab.surfaceGeneration, title: sources.title, snapshot: sources.snapshot, ax: sources.ax, frameTree: sources.frameTree, isSensitiveField, ...(sources.viewport ? { viewport: sources.viewport } : {}),
        });
        const stitched = typeof sources.stitchOopifs === "function" ? await sources.stitchOopifs(initialDraft) : null;
        let draft = stitched ? stitched.draft : initialDraft;
        const sensitiveValues = stitched && stitched.sensitiveValues.length > 0 ? [...baseSensitiveValues, ...stitched.sensitiveValues] : baseSensitiveValues;
        const allCookies = stitched?.cookies && stitched.cookies.length > 0 ? [...sources.cookies, ...stitched.cookies] : sources.cookies;
        if (!sessions.remember(threadKey, sensitiveValues, allCookies))
          return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
        const masking = sessions.masking(threadKey);
        if ("kind" in masking) return masking;
        // Caller limits may only lower the defaults.
        const limits = { ...DEFAULT_OBSERVATION_LIMITS };
        for (const key of Object.keys(limits) as Array<keyof ObservationLimits>) {
          const asked = options?.limits?.[key];
          if (typeof asked === "number" && Number.isFinite(asked) && asked >= 0) limits[key] = Math.min(limits[key], Math.floor(asked));
        }
        if (recheck.tab.isPopup === true) {
          draft = scrubPopupObservationDraft(draft);
          if (draft.url) recheck.tab.url = draft.url;
        }
        const dialog = deps.tabs.hasOpenDialog?.(ref.tabId) === true ? (deps.tabs.observedDialog?.(ref.tabId) ?? null) : null;
        const recentAlerts = deps.tabs.recentAlerts?.(ref.tabId);
        const baseDraft = { ...draft, ...(dialog !== null ? { dialog } : {}), ...(recentAlerts && recentAlerts.length > 0 ? { recentAlerts } : {}) };
        const filteredDraft =
          scopeNodeId !== undefined || options?.interactiveOnly === true || options?.fullPage === false
            ? { ...baseDraft, elements: filterDraftElements(baseDraft.elements, { ...(scopeNodeId !== undefined ? { scopeNodeId, ...(draft.frames[0] ? { scopeFrameId: draft.frames[0].frameId } : {}) } : {}), ...(options?.interactiveOnly !== undefined ? { interactiveOnly: options.interactiveOnly } : {}), ...(options?.fullPage !== undefined ? { fullPage: options.fullPage } : {}) }) }
            : baseDraft;
        const finalized = finalizeObservation(filteredDraft, masking, limits);
        // The whole observation is masked and admitted first, so neither the delivery verdict nor which elements
        // come back depends on a query guess; the query then picks from the delivered values.
        const delivery = sessions.admit(threadKey, observationSlots(finalized));
        if ("kind" in delivery) return delivery;
        const observation = filterObservationByQuery(finalized, options?.query);
        collabGuards.markObserved(ref.tabId, observation.elements);
        return { ...observation, delivery };
      },
      async logs(ref, since) {
        const checked = live(ref);
        if ("kind" in checked) return checked;
        const started = await startLogs(ref.tabId, checked.tab);
        if (started === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
        if (started !== true) return refusal("unavailable", "The tab's logs could not be read; try again.");
        await checked.tab.logs?.enableConsole();
        const recheck = live(ref);
        if ("kind" in recheck) return recheck;
        const collector = recheck.tab.logs ?? pendingLogs.get(ref.tabId);
        if (collector === undefined) return refusal("unavailable", "The tab's logs could not be read; try again.");
        const masking = sessions.masking(threadKey);
        if ("kind" in masking) return masking;
        let sinceSeq = 0;
        let sinceTimestampMs: number | undefined;
        if (typeof since === "number") {
          if (Number.isFinite(since)) {
            if (since >= LOG_TIMESTAMP_THRESHOLD_MS) sinceTimestampMs = since;
            else sinceSeq = since;
          }
        } else if (since && typeof since === "object") {
          if (typeof since.since === "number" && Number.isFinite(since.since)) sinceSeq = since.since;
          if (typeof since.sinceTimestampMs === "number" && Number.isFinite(since.sinceTimestampMs)) {
            sinceTimestampMs = since.sinceTimestampMs;
          }
        }
        const logs = finalizeLogs({ ref, entries: collector.entries, dropped: collector.dropped, since: sinceSeq, ...(sinceTimestampMs !== undefined ? { sinceTimestampMs } : {}) }, masking);
        const delivery = sessions.admit(threadKey, logsSlots(logs));
        if ("kind" in delivery) return delivery;
        return { ...logs, delivery };
      },
      ...actions,
      ...createInspectActions({
        threadKey, tabs: deps.tabs, sessions, fence, effect, live, now, requestEmulationClear: emulation.requestClear,
        startRecording: (id) => { const t = agentTabs.get(id); return t ? startLogs(id, t) : Promise.resolve("unavailable" as const); },
        consoleErrorsOf: async (id) => {
          await agentTabs.get(id)?.logs?.enableConsole();
          return agentTabs.get(id)?.logs?.entries.filter((e) => e.kind === "console.error" || e.kind === "exception").length ?? 0;
        },
      }),
      ...createLeapfrogActions({ threadKey, tabs: deps.tabs, sessions, fence, effect, live, agentTabs, routes: emulation.routes, now, startRecording: (id) => { const t = agentTabs.get(id); return t ? startLogs(id, t) : Promise.resolve("unavailable" as const); } }),
      ...personTabs.actions(threadKey, () => disposed || destroyed, createAutomationPopupActions({
        threadKey, isDisposed: () => disposed || destroyed, agentTabs, sessions, refOf,
        ...(deps.tabs.listPopups ? { listPopups: deps.tabs.listPopups } : {}),
        ...(deps.tabs.getPopup ? { getPopup: deps.tabs.getPopup } : {}),
        ...(deps.tabs.adoptPopup ? { adoptPopup: deps.tabs.adoptPopup } : {}),
        isPrivatePopup: (id) => personTabs.isPrivatePopup(id) || personTabs.releasingTab(id) !== undefined, nextGeneration: personTabs.nextGeneration,
        onPopupAdopted: (popup, record) => attachAdoptedPopupLifecycle({
          popup, tab: record as AgentTab, isDestroyed: () => destroyed, popupCleanups,
          emit: (id, tab, state, reset) => emit(id, tab as AgentTab, state, reset),
          startLogs: (id, tab) => startLogs(id, tab as AgentTab),
          onNavigated: (id) => { if (fence.hasTabFence(id)) void fence.learnCurrentDoc(id, readDoc); },
        }),
        onPopupClosed: (popup, record) => { if (agentTabs.get(popup.tabId) === record) finalizeClosedTab(popup.tabId, record as AgentTab, syntheticPopupTabState(popup)); else fence.onTabClosed(popup.tabId); },
      }, actions)),
      humanTakeControl: liveControl.humanTakeControl, humanReleaseControl: liveControl.humanReleaseControl, humanInput: liveControl.humanInput, humanNavigate: liveControl.humanNavigate,
      verifyHumanEdits: (ref, node, frameId, requestId) => collabGuards.verifyHumanEdit(ref.tabId, node, requestId, async (expected) => node !== null && actions.matchElementValue ? actions.matchElementValue(ref, node, expected, frameId) : refusal("unavailable", "Element value matching is not wired on this desktop build.")),
      noteAgentFieldWrite: (ref, node, value) => collabGuards.noteAgentFieldWrite(ref.tabId, node, value),
      async requestHandoff() { return notYet("requestHandoff()"); },
      async importLocalStorage(ref: AgentTabRef, input: LocalStorageImportInput) {
        const cdp = await pageWriteSession(ref, "localStorage import");
        return "kind" in cdp ? cdp : importLocalStorageInIsolatedWorld({ send: (m, p) => cdp.send(m, p ?? {}) }, input);
      },
      async pasteVirtualClipboard(ref: AgentTabRef, input: VirtualClipboardPasteInput) {
        const cdp = await pageWriteSession(ref, "virtual clipboard paste");
        if ("kind" in cdp) return cdp;
        return dispatchVirtualClipboardPaste({ sendForFrame: async (m, p, f) => m === "Input.insertText" && f === undefined && (await deps.tabs.dispatchDirectInput?.(ref.tabId, m, p ?? {})) ? {} : cdp.send(m, p ?? {}, f) }, input);
      },
      receipt(requestId) { return threadLedger().get(requestId); },
      async pendingDialog(ref) { const checked = live(ref); if ("kind" in checked) return checked; const raw = deps.tabs.hasOpenDialog?.(ref.tabId) === true ? (deps.tabs.observedDialog?.(ref.tabId) ?? null) : null; return raw ? maskPendingDialogForThread(sessions, threadKey, raw) : null; },
      subscribe(listener, options) {
        if (disposed || destroyed) return () => undefined;
        let ended = false;
        // A listener that throws ends its own subscription; nothing escapes into the main process (review P2 on ba281b4).
        const deliver = (event: AutomationEvent) => {
          if (ended) return;
          try {
            listener(event);
          } catch {
            end();
          }
        };
        const queue = createBoundedQueue(options?.maxQueued ?? Number.NaN, deliver, () => end());
        let scheduled = false;
        const onEvent = (event: AutomationEvent, eventThread: string) => {
          if (eventThread !== threadKey) return;
          queue.push(event);
          if (!scheduled) {
            scheduled = true;
            queueMicrotask(() => {
              scheduled = false;
              queue.drain();
            });
          }
        };
        const end = () => {
          if (ended) return;
          ended = true;
          listeners.delete(onEvent);
          own.delete(onOwn);
          ends.delete(end);
        };
        const onOwn = (event: AutomationEvent) => onEvent(event, threadKey);
        listeners.add(onEvent);
        own.add(onOwn);
        ends.add(end);
        return end;
      },
      readTabFavicon(ref: AgentTabRef) {
        if (disposed || ref.threadId !== threadKey || agentTabs.get(ref.tabId)?.threadKey !== threadKey || !held(ref)()) return null;
        const state = deps.tabs.state(ref.tabId);
        const fav = state?.favicon;
        if (!state || !fav || !fav.dataUrl.startsWith("data:image/png;base64,") || fav.dataUrl.length > 12_288) return null;
        const currentUrl = state.navStatus.kind === "Success" || state.navStatus.kind === "Loading" ? state.navStatus.url : "";
        let currentOrigin: string | null = null;
        try {
          const parsed = new URL(currentUrl);
          currentOrigin = parsed.protocol === "http:" || parsed.protocol === "https:" ? parsed.origin : null;
        } catch {
          currentOrigin = null;
        }
        return currentOrigin !== null && fav.pageUrl === currentOrigin ? { origin: currentOrigin, dataUrl: fav.dataUrl } : null;
      },
      dispose() {
        if (disposed) return;
        disposed = true;
        for (const lease of [...leases.values()]) lease.end("disconnected");
        offState();
        liveControls.delete(liveControl);
        void liveControl.disposeAll();
        emulation.disposeThread(threadKey);
        personTabs.releaseThread(threadKey);
        for (const end of [...ends]) end();
      },
    };
    return port;
  };

  return {
    epoch,
    portFor,
    isAgentTab: (runtimeTabId: string): boolean => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed; },
    agentThreadKey: (runtimeTabId: string): string | null => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed ? t.threadKey : null; },
    /** A tab the person opened and the agent claimed; and a popup the person had open under one. Both keep the person's own habits. */
    isClaimedPersonTab: (runtimeTabId: string): boolean => agentTabs.get(runtimeTabId)?.claim !== undefined,
    isPrivatePopup: personTabs.isPrivatePopup,
    /** For an agent's page helper, asked when it starts: whether the agent that held the tab then still does. Never, without a record. */
    holder: (runtimeTabId: string): (() => boolean) => { const t = agentTabs.get(runtimeTabId); return () => t !== undefined && agentTabs.get(runtimeTabId) === t; },
    /** An agent tab that must not hibernate now; the guest of a tab that may is about to close (AutomationAgentTabSleep.ts). */
    keepAgentTabAwake: (runtimeTabId: string): boolean => sleep.keepAwake(runtimeTabId),
    noteAgentTabSleeping: (runtimeTabId: string): void => sleep.noteSleeping(runtimeTabId),
    /** The renderer closed a tab: a sleeping agent tab (no guest, so no store event) closes for the agent too. */
    tabClosed: (runtimeTabId: string): void => { const t = agentTabs.get(runtimeTabId); if (t?.asleep && !t.closed) finalizeClosedTab(runtimeTabId, t, t.asleep.state); },
    /** Hibernation poster & live recording secret guard (P4-E / R1-P1-1 / B4). */
    posterSecretGuard: (runtimeTabId: string): { readonly fenced: boolean; readonly filledSecrets: ReadonlyArray<string> } =>
      ({ fenced: fence.hasTabFence(runtimeTabId), filledSecrets: fence.allFilledSecrets() }),
    onFilledSecretsChanged: (listener: () => void): (() => void) => fence.onSecretsChanged(listener),
    authorizedLoopbackOrigin: (runtimeTabId: string): string | null => { const t = agentTabs.get(runtimeTabId); return t !== undefined && !t.closed ? t.authorizedLoopbackOrigin : null; },
    isExplicitAgentLoopbackNav: (runtimeTabId: string, targetUrl: string): boolean => { const t = agentTabs.get(runtimeTabId); return Boolean(t && !t.closed && t.inFlightAgentNavOrigin !== null && canonicalLoopbackOrigin(targetUrl) === t.inFlightAgentNavOrigin); },
    /** App quit: stop following tab state; every port answers disconnected and waiting opens settle. */
    destroy(): void {
      destroyed = true;
      fence.clear(); sleep.dispose();
      collabGuards.clearAll();
      for (const endLease of [...allLeases]) endLease("disconnected");
      activity.clearAll();
      for (const lc of [...liveControls]) { liveControls.delete(lc); void lc.disposeAll(); }
      for (const tab of agentTabs.values()) { tab.logs?.stop(); tab.logs = undefined; }
      for (const cleanup of [...popupCleanups.values()]) cleanup();
      popupCleanups.clear(); pendingLogs.clear(); offTabs(); listeners.clear();
      for (const [runtimeTabId, settle] of [...pendingOpens]) { pendingOpens.delete(runtimeTabId); const tab = agentTabs.get(runtimeTabId); if (tab) { tab.closed = true; settle(tab); } }
      for (const [runtimeTabId, settleCommit] of [...pendingInitialCommits]) { pendingInitialCommits.delete(runtimeTabId); settleCommit(); }
    },
  };
}
