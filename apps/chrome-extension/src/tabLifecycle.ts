// Saved-Group safe tab & group lifecycle manager:
// - Agent-opened tabs placed in "GOAT" Chrome tab group via serialized enqueueGroupOp queue
//   (skipping pinned tabs)
// - list_tabs reads non-incognito non-restricted metadata ONLY (zero debugger attach)
// - claim_user_tab binds in-place WITHOUT moving into agent group; fails closed with
//   stale_tab_mention on URL/origin/title drift
// - close_tab refuses user-owned claimed tabs without explicit authorization, and ALWAYS calls
//   chrome.tabs.ungroup(tabId) BEFORE chrome.tabs.remove(tabId) so Saved Tab Groups leave zero
//   orphan chips
// - Dissolves empty agent groups on disconnect
// - Detects user drag-out from "GOAT" group -> human.yield { reason: "tab_dragged_out" }

import {
  BridgeOperationError,
  PROTOCOL_VERSION,
  toErrorMessage,
  type ExternalTabSummary,
  type TabRemovedFrame,
  type TabUpdatedFrame,
} from "./protocol.ts";
import {
  assertTrackedInspectableTab,
  committedTabUrl,
  originOfTabUrl,
  pendingTabUrl,
  tabGroupIdOrNull,
  toExternalTabSummary,
} from "./tabSummary.ts";
import type { UrlGuard } from "./urlGuard.ts";
import { WindowStates } from "./windowStates.ts";

export const AGENT_TAB_GROUP_TITLE = "GOAT";
export const AGENT_TAB_GROUP_COLOR: chrome.tabGroups.ColorEnum = "blue";
const TAB_GROUP_ID_NONE = -1;
/** How long a person's drag may hold a tab before Chrome lets it be edited again. */
const DRAG_RETRY_MS = 300;

/** Tries once more when Chrome refuses because the person is dragging the tab. */
async function onceDropped<T>(op: () => Promise<T>): Promise<T> {
  try {
    return await op();
  } catch (err) {
    if (!/cannot be edited right now/iu.test(toErrorMessage(err))) throw err;
    await new Promise((resolve) => setTimeout(resolve, DRAG_RETRY_MS));
    return op();
  }
}

const refused = (code: string, message: string): BridgeOperationError =>
  new BridgeOperationError({ code, message, nothingSent: true });

const hostGoneError = (nothingSent: boolean): BridgeOperationError =>
  new BridgeOperationError({ code: "disconnected", message: "The host went away while the tab was being opened.", nothingSent });

export interface TabLifecycleChromeApi {
  readonly getTab: (tabId: number) => Promise<chrome.tabs.Tab | null>;
  readonly queryTabs: (query: chrome.tabs.QueryInfo) => Promise<chrome.tabs.Tab[]>;
  readonly createTab: (props: chrome.tabs.CreateProperties) => Promise<chrome.tabs.Tab>;
  readonly removeTab: (tabId: number) => Promise<void>;
  readonly discardTab?: (tabId: number) => Promise<chrome.tabs.Tab | undefined>;
  readonly groupTabs: (options: chrome.tabs.GroupOptions) => Promise<number>;
  readonly ungroupTab: (tabId: number) => Promise<void>;
  readonly updateTabGroup: (
    groupId: number,
    props: chrome.tabGroups.UpdateProperties,
  ) => Promise<chrome.tabGroups.TabGroup>;
  readonly queryTabGroups: (query: chrome.tabGroups.QueryInfo) => Promise<chrome.tabGroups.TabGroup[]>;
  readonly getWindow: (windowId: number) => Promise<chrome.windows.Window | null>;
  readonly isAllowedFileSchemeAccess: () => Promise<boolean>;
}

export interface TabLifecycleCallbacks {
  /** Answers false when the frame could not be sent. */
  readonly emitTabUpdated: (frame: TabUpdatedFrame) => unknown;
  readonly emitTabRemoved: (frame: TabRemovedFrame) => void;
  readonly onTabDraggedOut: (tabId: number) => Promise<void>;
  /** Whether the person took this very tab, other than by pausing the agent as a whole. */
  readonly isHeldByPerson?: (tabId: number) => boolean;
  readonly onSessionStateChanged?: (snapshot: TabLifecycleSessionSnapshot) => void;
}

export interface TabLifecycleSessionSnapshot {
  readonly agentTabIds: readonly number[];
  readonly claimedTabIds: readonly number[];
  readonly groupIdByThread: Readonly<Record<string, number>>;
  readonly threadByTabId: Readonly<Record<string, string>>;
  readonly expectedGroupByTabId: Readonly<Record<string, number>>;
}

export class TabLifecycleManager {
  private readonly api: TabLifecycleChromeApi;
  private readonly urlGuard: UrlGuard;
  private readonly callbacks: TabLifecycleCallbacks;

  private readonly agentTabIds = new Set<number>();
  private readonly claimedTabIds = new Set<number>();
  private readonly groupIdByThread = new Map<string, number>();
  private readonly threadByTabId = new Map<number, string>();
  private readonly expectedGroupByTabId = new Map<number, number>();
  private readonly windowStates: WindowStates;
  private groupQueue: Promise<void> = Promise.resolve();
  private readonly making = new Set<Promise<unknown>>();
  /** The tabs that exist but belong to nobody except the opening that made them. A claim ends that. */
  private readonly openingTabIds = new Set<number>();
  /** Counts the withdrawals, so a tab being made knows that it is not wanted any more, also when the next one is again. */
  private withdrawals = 0;
  private withdrawalError = hostGoneError;

  constructor(
    api: TabLifecycleChromeApi,
    urlGuard: UrlGuard,
    callbacks: TabLifecycleCallbacks,
  ) {
    this.api = api;
    this.windowStates = new WindowStates((windowId) => api.getWindow(windowId));
    this.urlGuard = urlGuard;
    this.callbacks = callbacks;
  }

  rehydrate(snapshot: Partial<TabLifecycleSessionSnapshot>): void {
    if (Array.isArray(snapshot.agentTabIds)) {
      for (const id of snapshot.agentTabIds) {
        if (typeof id === "number") this.agentTabIds.add(id);
      }
    }
    if (Array.isArray(snapshot.claimedTabIds)) {
      for (const id of snapshot.claimedTabIds) {
        if (typeof id === "number") this.claimedTabIds.add(id);
      }
    }
    if (snapshot.groupIdByThread && typeof snapshot.groupIdByThread === "object") {
      for (const [threadKey, groupId] of Object.entries(snapshot.groupIdByThread)) {
        if (typeof groupId === "number") {
          this.groupIdByThread.set(threadKey, groupId);
        }
      }
    }
    if (snapshot.threadByTabId && typeof snapshot.threadByTabId === "object") {
      for (const [rawTabId, threadKey] of Object.entries(snapshot.threadByTabId)) {
        const tabId = Number(rawTabId);
        if (Number.isInteger(tabId) && typeof threadKey === "string" && threadKey.length > 0) {
          this.threadByTabId.set(tabId, threadKey);
        }
      }
    }
    if (snapshot.expectedGroupByTabId && typeof snapshot.expectedGroupByTabId === "object") {
      for (const [rawTabId, groupId] of Object.entries(snapshot.expectedGroupByTabId)) {
        const tabId = Number(rawTabId);
        if (Number.isInteger(tabId) && typeof groupId === "number") {
          this.expectedGroupByTabId.set(tabId, groupId);
        }
      }
    }
  }

  getSessionSnapshot(): TabLifecycleSessionSnapshot {
    const groupObj: Record<string, number> = {};
    for (const [threadKey, groupId] of this.groupIdByThread) {
      groupObj[threadKey] = groupId;
    }
    const threadObj: Record<string, string> = {};
    for (const [tabId, threadKey] of this.threadByTabId) {
      threadObj[String(tabId)] = threadKey;
    }
    const expectedGroupObj: Record<string, number> = {};
    for (const [tabId, groupId] of this.expectedGroupByTabId) {
      expectedGroupObj[String(tabId)] = groupId;
    }
    return {
      agentTabIds: [...this.agentTabIds],
      claimedTabIds: [...this.claimedTabIds],
      groupIdByThread: groupObj,
      threadByTabId: threadObj,
      expectedGroupByTabId: expectedGroupObj,
    };
  }

  getTrackedTabIds(): Set<number> {
    return new Set<number>([...this.agentTabIds, ...this.claimedTabIds]);
  }

  isAgentOwned(tabId: number): boolean {
    return this.agentTabIds.has(tabId);
  }

  isClaimedUserTab(tabId: number): boolean {
    return this.claimedTabIds.has(tabId) && !this.agentTabIds.has(tabId);
  }

  getTabIdsForThread(threadKey: string): number[] {
    const out: number[] = [];
    for (const [tabId, key] of this.threadByTabId) {
      if (key === threadKey) out.push(tabId);
    }
    return out;
  }

  /**
   * Open an agent-owned tab and place it in the thread's `"GOAT"` tab group via serialized queue
   * (skipping pinned tabs).
   */
  async openTab(threadKey: string, url: string): Promise<ExternalTabSummary> {
    const made = this.makeTab(threadKey, url, this.withdrawals);
    this.making.add(made);
    return made.finally(() => this.making.delete(made));
  }

  isMakingTab(): boolean {
    return this.making.size > 0;
  }

  /** The host went away: tabs it asked for a moment ago go too, and then the groups left empty. */
  async handleHostGone(): Promise<void> {
    this.withdrawOpenings(hostGoneError);
    await Promise.allSettled(this.making);
    await this.dissolveEmptyAgentGroups();
  }

  /** The tabs being opened are not wanted any more: each closes again, or is never created. */
  withdrawOpenings(error: (nothingSent: boolean) => BridgeOperationError): void {
    this.withdrawals += 1;
    this.withdrawalError = error;
  }

  private assertStillWanted(withdrawals: number, nothingSent: boolean): void {
    if (withdrawals !== this.withdrawals) throw this.withdrawalError(nothingSent);
  }

  private async makeTab(threadKey: string, url: string, withdrawals: number): Promise<ExternalTabSummary> {
    const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);
    const check = this.urlGuard.checkUrl(url, { allowFileScheme, allowAboutBlank: true });
    if (!check.allowed) {
      throw refused(check.code, check.message);
    }

    this.assertStillWanted(withdrawals, true);
    const failed = (message: string, nothingSent: boolean) =>
      new BridgeOperationError({ code: "open_tab_failed", message, nothingSent });
    // Rejects when no tab came to be, for example while the browser has no window.
    const created = await this.api.createTab({ url, active: false }).catch((err: unknown) => {
      this.assertStillWanted(withdrawals, true);
      throw failed(toErrorMessage(err), true);
    });
    const tabId = created.id;
    if (tabId === undefined) {
      throw failed("Chrome did not return a tab id for the newly created tab.", false);
    }

    this.agentTabIds.add(tabId);
    this.threadByTabId.set(tabId, threadKey);
    this.openingTabIds.add(tabId);

    let assignedGroupId: number | null = null;
    if (created.pinned !== true) {
      assignedGroupId = await this.enqueueGroupOp(async () =>
        withdrawals === this.withdrawals ? this.assignTabToAgentGroup(threadKey, tabId, created.windowId) : null,
      );
      if (assignedGroupId !== null) {
        this.expectedGroupByTabId.set(tabId, assignedGroupId);
      }
    }

    this.notifyStateChanged();
    const refreshed = (await this.api.getTab(tabId)) ?? created;
    const summary = await this.buildSummary(refreshed, check.normalizedOrigin, assignedGroupId);
    if (withdrawals !== this.withdrawals && this.openingTabIds.has(tabId)) await this.closeTab(tabId, { unlessTaken: true });
    this.openingTabIds.delete(tabId);
    this.assertStillWanted(withdrawals, false);
    return summary;
  }

  /**
   * List visible non-incognito, non-restricted tabs WITHOUT attaching `chrome.debugger`.
   */
  async listTabs(): Promise<ExternalTabSummary[]> {
    const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);
    const tabs = await this.api.queryTabs({});
    const windowMinCache = new Map<number, boolean | undefined>();
    const results: ExternalTabSummary[] = [];

    for (const tab of tabs) {
      if (tab.id === undefined || tab.incognito) continue;
      const decision = this.urlGuard.checkTab(tab, { allowFileScheme, allowAboutBlank: false });
      if (!decision.allowed) continue;

      if (!windowMinCache.has(tab.windowId)) {
        windowMinCache.set(tab.windowId, await this.windowStates.isMinimized(tab.windowId));
      }
      const windowMinimized = windowMinCache.get(tab.windowId);
      this.windowStates.noteAnswered(tab.id, windowMinimized);
      results.push(
        toExternalTabSummary({
          tab,
          origin: decision.normalizedOrigin,
          groupId: tabGroupIdOrNull(tab),
          windowMinimized,
          agentOwned: this.agentTabIds.has(tab.id),
          incognito: false,
        }),
      );
    }

    return results;
  }

  /** Read live metadata for a tracked tab via `chrome.tabs.get` without attaching `chrome.debugger`. */
  async getTabSummary(externalTabId: number): Promise<ExternalTabSummary> {
    const tracked = this.agentTabIds.has(externalTabId) || this.claimedTabIds.has(externalTabId);
    const raw = tracked ? await this.api.getTab(externalTabId) : null;
    const tab = assertTrackedInspectableTab(externalTabId, tracked, raw);
    return this.buildSummary(tab, originOfTabUrl(committedTabUrl(tab)), tabGroupIdOrNull(tab));
  }

  /**
   * Bind an existing user tab IN-PLACE without moving it into the `"GOAT"` agent group.
   * Fails closed with `stale_tab_mention` on URL, origin, or title drift.
   */
  async claimUserTab(params: {
    readonly threadKey: string;
    readonly externalTabId: number;
    readonly expectedUrl?: string;
    readonly expectedOrigin?: string;
    readonly expectedTitle?: string;
  }): Promise<ExternalTabSummary> {
    const tab = await this.api.getTab(params.externalTabId);
    if (!tab || tab.id === undefined) {
      throw refused("tab_closed", `Tab ${params.externalTabId} no longer exists.`);
    }

    const allowFileScheme = await this.api.isAllowedFileSchemeAccess().catch(() => false);
    const decision = this.urlGuard.checkTab(tab, { allowFileScheme, allowAboutBlank: false });
    if (!decision.allowed) {
      throw refused(decision.code, decision.message);
    }

    if (tab.discarded === true) {
      throw refused("tab_discarded", `Tab ${params.externalTabId} is discarded and must be reloaded before claiming.`);
    }

    const currentUrl =
      typeof tab.url === "string" && tab.url.length > 0 ? tab.url : (pendingTabUrl(tab) ?? "about:blank");
    const currentTitle = tab.title ?? "";

    if (params.expectedUrl !== undefined && currentUrl !== params.expectedUrl) {
      throw refused("stale_tab_mention", "Tab URL changed since listTabs(); re-list and confirm before claiming.");
    }
    if (
      params.expectedOrigin !== undefined &&
      decision.normalizedOrigin !== params.expectedOrigin
    ) {
      throw refused("stale_tab_mention", "Tab origin changed since listTabs(); re-list and confirm before claiming.");
    }
    if (params.expectedTitle !== undefined && currentTitle !== params.expectedTitle) {
      throw refused("stale_tab_mention", "Tab title changed since listTabs(); re-list and confirm before claiming.");
    }

    // Bind in-place: do NOT move user tab into agent tab group!
    if (!this.agentTabIds.has(tab.id)) {
      this.claimedTabIds.add(tab.id);
    }
    this.threadByTabId.set(tab.id, params.threadKey);
    this.openingTabIds.delete(tab.id);
    this.notifyStateChanged();

    return this.buildSummary(tab, decision.normalizedOrigin, tabGroupIdOrNull(tab));
  }

  /**
   * Fail-closed ownership gate checked BEFORE detaching or removing a tab.
   * Agent-owned tabs may always be closed; claimed user tabs require explicit `allowUserOwned: true`;
   * arbitrary untracked user tabs are ALWAYS refused.
   */
  assertCanCloseTab(
    externalTabId: number,
    options: { readonly allowUserOwned?: boolean } = {},
  ): void {
    if (this.isAgentOwned(externalTabId)) {
      return;
    }
    if (this.claimedTabIds.has(externalTabId)) {
      if (options.allowUserOwned === true) {
        return;
      }
      throw refused("user_owned_tab", "Refused to close a user-owned claimed tab without explicit authorization.");
    }
    throw refused("user_owned_tab", "Refused to close an untracked user tab that was not opened or claimed by GOAT.");
  }

  /**
   * Close an agent-owned tab. Refuses to close any user-owned claimed tab (without explicit
   * authorization) or arbitrary untracked tab.
   * ALWAYS ungroups the tab before removing it so Saved Tab Groups leave zero orphan chips.
   */
  async closeTab(
    externalTabId: number,
    options: { readonly allowUserOwned?: boolean; readonly unusedByPerson?: boolean; readonly unlessTaken?: boolean } = {},
  ): Promise<void> {
    this.assertCanCloseTab(externalTabId, options);

    const tab = await this.api.getTab(externalTabId);
    if (!tab) {
      this.cleanupTrackedTab(externalTabId);
      return;
    }

    // Kept is a tab a thread claimed meanwhile, or the person went to, dragged out or took. Asked again for each step, also
    // after a drag, and with nothing awaited between the answer and the step.
    const readNow = async () => (options.unlessTaken === true ? this.api.getTab(externalTabId) : tab);
    const isTaken = (now: chrome.tabs.Tab): boolean =>
      options.unlessTaken === true &&
      (!this.openingTabIds.has(externalTabId) ||
        this.callbacks.isHeldByPerson?.(externalTabId) === true ||
        now.active ||
        this.isOutOfGroup(externalTabId, now));
    let isKept = false;
    await this.enqueueGroupOp(() =>
      onceDropped(async () => {
        const now = await readNow();
        isKept = now !== null && isTaken(now);
        if (isKept || now?.groupId === undefined || now.groupId === TAB_GROUP_ID_NONE) return;
        // Clear expected group before ungrouping so our own ungroup does not look like a user drag-out.
        const expected = this.expectedGroupByTabId.get(externalTabId);
        this.expectedGroupByTabId.delete(externalTabId);
        await this.api.ungroupTab(externalTabId).catch((err: unknown) => {
          // Still in its group, so the next look at it can tell whether the person drags it out.
          if (expected !== undefined) this.expectedGroupByTabId.set(externalTabId, expected);
          throw err;
        });
      }).catch(() => {}),
    );
    if (isKept) return;
    // Unloading skips "leave this page?". A page a person may have used keeps asking, without holding up other tabs.
    const skipsQuestion = this.isAgentOwned(externalTabId) && options.unusedByPerson === true;
    const unloaded = skipsQuestion ? await this.api.discardTab?.(externalTabId).catch(() => undefined) : undefined;
    await onceDropped(async () => {
      const now = await readNow();
      isKept = now !== null && isTaken(now);
      if (now !== null && !isKept) await this.api.removeTab(unloaded?.id ?? externalTabId);
    });
    if (isKept) return;

    this.cleanupTrackedTab(externalTabId);
  }

  /**
   * Dissolve empty agent groups cleanly (e.g., on native port disconnect).
   */
  async dissolveEmptyAgentGroups(): Promise<void> {
    await this.enqueueGroupOp(async () => {
      for (const [threadKey, groupId] of [...this.groupIdByThread.entries()]) {
        const tabs = await this.api.queryTabs({ groupId }).catch(() => []);
        const hasTrackedAgentTab = tabs.some(
          (t) => t.id !== undefined && this.agentTabIds.has(t.id),
        );
        if (tabs.length === 0 || !hasTrackedAgentTab) {
          this.groupIdByThread.delete(threadKey);
        }
      }
    });
    this.notifyStateChanged();
  }

  syncBlockedHosts(hosts: readonly string[]): void {
    this.urlGuard.setBlockedHosts(hosts);
  }

  /**
   * Handle `chrome.tabs.onUpdated`: detect user drag-out from `"GOAT"` group -> `human.yield`,
   * and emit `tab.updated` for tracked tabs.
   */
  handleTabUpdated(
    tabId: number,
    _changeInfo: chrome.tabs.TabChangeInfo,
    tab: chrome.tabs.Tab,
  ): void {
    if (!this.agentTabIds.has(tabId) && !this.claimedTabIds.has(tabId)) {
      return;
    }

    if (this.isOutOfGroup(tabId, tab)) void this.yieldDraggedOut(tabId);
    void this.emitTabUpdatedWithWindowState(tabId, tab);
  }

  private isOutOfGroup(tabId: number, tab: chrome.tabs.Tab): boolean {
    const expected = this.expectedGroupByTabId.get(tabId);
    return expected !== undefined && this.agentTabIds.has(tabId) && tab.groupId !== expected;
  }

  /** A person dragged the tab out of its "GOAT" group, unless the update is from before GOAT put it there. */
  private async yieldDraggedOut(tabId: number): Promise<void> {
    const now = await this.api.getTab(tabId).catch(() => null);
    if (now === null || !this.isOutOfGroup(tabId, now)) return;
    this.expectedGroupByTabId.delete(tabId);
    await this.callbacks.onTabDraggedOut(tabId);
  }

  handleTabRemoved(tabId: number): void {
    const wasTracked = this.agentTabIds.has(tabId) || this.claimedTabIds.has(tabId);
    this.cleanupTrackedTab(tabId);
    if (wasTracked) {
      this.callbacks.emitTabRemoved({
        v: PROTOCOL_VERSION,
        t: "tab.removed",
        tabId,
      });
    }
  }

  /**
   * A window was moved, resized, minimized, restored or focused. Chrome sends no tab update for that, so the host
   * hears about each tracked tab whose window went to or came back from minimized.
   */
  async handleWindowsChanged(): Promise<void> {
    for (const tabId of new Set([...this.agentTabIds, ...this.claimedTabIds])) {
      const tab = await this.api.getTab(tabId).catch(() => null);
      if (!tab || !this.windowStates.isNews(tabId, await this.windowStates.isMinimized(tab.windowId))) continue;
      await this.emitTabUpdatedWithWindowState(tabId, tab);
    }
  }

  private async emitTabUpdatedWithWindowState(tabId: number, seen: chrome.tabs.Tab): Promise<void> {
    const minimized = await this.windowStates.isMinimized(seen.windowId);
    // The update waited for the tab's commands: an address from back then could undo a later navigation at the host.
    const tab = (await this.api.getTab(tabId).catch(() => null)) ?? seen;
    const sent = this.callbacks.emitTabUpdated({
      v: PROTOCOL_VERSION,
      t: "tab.updated",
      tabId,
      ...(tab.url !== undefined ? { url: tab.url } : {}),
      ...(tab.title !== undefined ? { title: tab.title } : {}),
      ...(tab.status !== undefined ? { status: tab.status } : {}),
      discarded: tab.discarded === true,
      ...(minimized !== undefined ? { minimized } : {}),
    });
    if (sent !== false) this.windowStates.noteReported(tabId, minimized);
  }

  private async assignTabToAgentGroup(
    threadKey: string,
    tabId: number,
    windowId: number,
  ): Promise<number | null> {
    // Re-check pinned state right before grouping (Chrome unpins tabs when grouped)
    const current = await this.api.getTab(tabId);
    if (!current || current.pinned === true) {
      return null;
    }

    let groupId = this.groupIdByThread.get(threadKey);
    if (groupId !== undefined) {
      const existingTabs = await this.api.queryTabs({ groupId }).catch(() => []);
      const sameWindow = existingTabs.some((t) => t.windowId === windowId);
      if (!sameWindow) {
        groupId = undefined;
      }
    }

    if (groupId === undefined) {
      // Reuse existing "GOAT" group in the same window if one already exists
      const groups = await this.api
        .queryTabGroups({ title: AGENT_TAB_GROUP_TITLE, windowId })
        .catch(() => []);
      const firstGroup = groups[0];
      if (firstGroup !== undefined) {
        groupId = firstGroup.id;
      }
    }

    try {
      const place = groupId !== undefined ? { groupId, tabIds: tabId } : { tabIds: tabId, createProperties: { windowId } };
      const assigned = await onceDropped(() => this.api.groupTabs(place));
      const look = { title: AGENT_TAB_GROUP_TITLE, color: AGENT_TAB_GROUP_COLOR, collapsed: false };
      await onceDropped(() => this.api.updateTabGroup(assigned, look));
      this.groupIdByThread.set(threadKey, assigned);
      return assigned;
    } catch {
      return null;
    }
  }

  private cleanupTrackedTab(tabId: number): void {
    this.openingTabIds.delete(tabId);
    this.windowStates.forget(tabId);
    const changed =
      this.agentTabIds.delete(tabId) ||
      this.claimedTabIds.delete(tabId) ||
      this.threadByTabId.delete(tabId) ||
      this.expectedGroupByTabId.delete(tabId);
    if (changed) {
      this.notifyStateChanged();
    }
  }

  private notifyStateChanged(): void {
    this.callbacks.onSessionStateChanged?.(this.getSessionSnapshot());
  }

  private async buildSummary(
    tab: chrome.tabs.Tab,
    origin: string,
    groupId: number | null,
  ): Promise<ExternalTabSummary> {
    const id = tab.id ?? -1;
    const windowMinimized = await this.windowStates.isMinimized(tab.windowId);
    this.windowStates.noteAnswered(id, windowMinimized);
    return toExternalTabSummary({ tab, origin, groupId, windowMinimized, agentOwned: this.agentTabIds.has(id) });
  }

  private enqueueGroupOp<T>(op: () => Promise<T>): Promise<T> {
    const next = this.groupQueue.then(op, op);
    this.groupQueue = next.then(
      () => undefined,
      () => undefined,
    );
    return next;
  }
}
