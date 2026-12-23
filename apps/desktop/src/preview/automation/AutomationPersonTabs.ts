// Browser tabs the person opened, as the agent of the same thread may see and borrow them
// (docs/design/devlog/2026-12-23-browser-builtin-core-parity.md).
//
// Unclaimed: the thread's agent sees the tab's id, site and title, nothing else. Such a tab has no record in the agent
// tab registry, so every rule that asks the registry (network, dialogs, permissions, downloads) stays the person's.
// Claimed: the person mentioned the tab, or the agent asked for it by id. A record with origin "person" goes into the
// registry and the tab behaves like an agent tab, except that nothing the agent or its run does ever closes it.
// Released: when the run ends, the policy forbids the page or the host connection goes. The record leaves the registry in
// the same turn, which gives the person their rules back, and what the agent left on the page is cleared after that.
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { domainToUnicode } from "node:url";
import type { ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import type { AgentTab } from "./AutomationAgentTab.ts";
import { maskHousekeepingPairs } from "./AutomationActions.ts";
import { deadlineClock, refusal, relayDeadlinePassed, relayRequestSeq, type AgentTabRef, type AutomationPort, type AutomationRefusal, type UnclaimedTabSummary } from "./AutomationPort.ts";
import { MAX_AGENT_TABS, MAX_AGENT_TABS_PER_THREAD, runtimeTabIdFor, type AgentTabRenderer, type AutomationTabSource } from "./AutomationPortsContract.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { canonicalLoopbackOrigin, checkAgentUrlDns, checkAgentUrlSync, type AgentEgressOptions } from "./egressGuard.ts";

/** Unclaimed tabs one listing names, and how much of each title. */
const MAX_UNCLAIMED = 50;
const MAX_TITLE_CHARS = 200;
/** How long a claim waits for a hibernated tab's page, and for an earlier release of the same tab to finish. */
const WAKE_WAIT_MS = 10_000;
const RELEASE_WAIT_MS = 3_000;
/** How long a release waits for the agent's running steps before it clears the page anyway. */
const STEPS_WAIT_MS = 5_000;
const MAX_CLEAR_RETRY_MS = 30_000;
const POLL_MS = 50;

export interface PersonTabClaim {
  readonly tabId: string;
  /** The person mentioned this tab; the host checked it against the turn's own mentions. */
  readonly mentioned: boolean;
  readonly expectedOrigin?: string;
  readonly expectedUrl?: string;
  readonly deadlineAt?: number;
}

export type ClaimedPersonTab = Exclude<Awaited<ReturnType<AutomationPort["selectTab"]>>, AutomationRefusal>;

const pause = (ms: number): Promise<void> =>
  new Promise((resolve) => {
    const timer = setTimeout(resolve, ms);
    timer.unref?.();
  });

const addressOf = (state: DesktopPreviewTabState): string => (state.navStatus.kind === "Idle" ? "" : state.navStatus.url);

const webOriginOf = (url: string): string | null => {
  const parsed = URL.parse(url);
  return parsed !== null && (parsed.protocol === "http:" || parsed.protocol === "https:") ? parsed.origin : null;
};

const decoded = (text: string): string => {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
};

/** The page's own title, or "" when it only repeats the address: Chromium titles an untitled page with its address. */
export function titleWithoutAddress(title: string, url: string): string {
  const parsed = URL.parse(url);
  const shown = title.trim();
  if (parsed === null || shown === "") return "";
  const bare = (text: string) => decoded(text).toLowerCase().replace(/^[a-z][a-z0-9+.-]*:\/\//, "").replace(/^www\./, "");
  const text = bare(shown);
  // An international domain is written in its own script in a title and in ASCII in the address.
  const hosts = [parsed.host, parsed.host.replace(parsed.hostname, domainToUnicode(parsed.hostname))].map(bare);
  const file = bare(parsed.pathname.split("/").pop() ?? "");
  const repeats = /:\/\//.test(shown) || hosts.some((host) => text.startsWith(host) && /^(?:$|[/?#:])/.test(text.slice(host.length))) || (file.includes(".") && text.startsWith(file));
  return repeats ? "" : shown.slice(0, MAX_TITLE_CHARS);
}

export function createPersonTabs(deps: {
  readonly tabs: AutomationTabSource;
  readonly renderer: AgentTabRenderer;
  readonly agentTabs: Map<string, AgentTab>;
  readonly sessions: ReturnType<typeof createDeliverySessions>;
  readonly now: () => number;
  readonly isDestroyed: () => boolean;
  readonly egress?: AgentEgressOptions | undefined;
  readonly refOf: (runtimeTabId: string, tab: AgentTab) => AgentTabRef;
  /** The record is in the registry: tell the thread's port and start the tab's logs. */
  readonly opened: (runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState) => void;
  /** Ends every hold the agent has on the tab, reports it closed for the agent and takes the record out of the registry. */
  readonly detach: (runtimeTabId: string, tab: AgentTab) => void;
  /** Clears the routes and emulation left on a released page; false while it could not. */
  readonly clearPage: (runtimeTabId: string) => Promise<boolean>;
  readonly dropPage: (tab: AgentTab) => void;
}) {
  const { tabs, agentTabs } = deps;
  /** Released tabs whose page still carries something of the agent's. Out of the registry, so no agent call reaches them. */
  const releasing = new Map<string, AgentTab>();
  /** thread key -> attachment -> the last request whose claims ended there; a claim numbered up to it is too late. */
  const endedThrough = new Map<string, Map<string, number>>();
  let lastGeneration = 0;

  /** Above every generation used before, also by an earlier desktop process: the host remembers those (relay.rs). */
  const nextGeneration = (): number => (lastGeneration = Math.max(lastGeneration + 1, Math.floor(deps.now())));

  /** The thread's runtime id for a tab named by its own or its runtime id; null when it names another thread's tab. */
  const runtimeIdOf = (threadKey: string, tabId: string): string | null => {
    if (!tabId.startsWith("[")) return runtimeTabIdFor(threadKey, tabId);
    return bareTabId(threadKey, tabId) === null ? null : tabId;
  };

  /** Cookies and storage of the tab's partition outlive it. An incognito partition, or one nobody can name, does not count. */
  const isPersistent = (runtimeTabId: string): boolean => tabs.guestPartition?.(runtimeTabId)?.startsWith("persist:") === true;

  /** The page's address when an agent may know the tab exists, else why not. */
  const visible = (runtimeTabId: string, state: DesktopPreviewTabState): string | AutomationRefusal => {
    if (!isPersistent(runtimeTabId)) return refusal("restricted_url", "Agents may not use this tab.");
    const url = addressOf(state);
    if (webOriginOf(url) === null) return refusal("restricted_url", "Agents may only use web pages.");
    const allowed = checkAgentUrlSync(url, deps.egress);
    return "kind" in allowed ? allowed : url;
  };

  /** The thread's live tabs nobody claimed that an agent may know of. */
  const unclaimed = (threadKey: string): ReadonlyArray<{ readonly runtimeTabId: string; readonly url: string; readonly title: string }> => {
    const found: Array<{ runtimeTabId: string; url: string; title: string }> = [];
    for (const runtimeTabId of tabs.listLiveTabs?.() ?? []) {
      if (agentTabs.has(runtimeTabId) || bareTabId(threadKey, runtimeTabId) === null) continue;
      const state = tabs.state(runtimeTabId);
      if (state === null || state.webContentsId === null || state.navStatus.kind === "Idle") continue;
      const url = visible(runtimeTabId, state);
      if (typeof url === "string") found.push({ runtimeTabId, url, title: state.navStatus.title });
    }
    return found;
  };

  const listUnclaimed = (threadKey: string): ReadonlyArray<UnclaimedTabSummary> | AutomationRefusal => {
    const found = unclaimed(threadKey).slice(0, MAX_UNCLAIMED);
    if (found.length === 0) return [];
    const masked = maskHousekeepingPairs(
      deps.sessions,
      threadKey,
      found.flatMap((tab) => [webOriginOf(tab.url) ?? "", titleWithoutAddress(tab.title, tab.url)]),
      MAX_TITLE_CHARS * 2,
      MAX_UNCLAIMED * MAX_TITLE_CHARS * 4,
    );
    if ("kind" in masked) return masked;
    return found.map((tab, index) => ({
      tabId: tab.runtimeTabId,
      owner: "unclaimed" as const,
      origin: masked[index * 2] ?? "",
      title: masked[index * 2 + 1] ?? "",
    }));
  };

  /** Whether the request may still take a tab: not cancelled, in time, and its run not over. */
  const late = (threadKey: string, requestId: string, deadlineAt: number | undefined): AutomationRefusal | null => {
    if (deps.isDestroyed()) return refusal("disconnected", "This automation port was disposed.");
    const at = relayRequestSeq(requestId);
    if (relayDeadlinePassed(requestId, deadlineAt) || at === null || at.seq <= (endedThrough.get(threadKey)?.get(at.client) ?? 0)) {
      return refusal("expired", "The run or the call ended before the tab was claimed.");
    }
    return null;
  };

  /** Waits, within the call's own limits, until ready() says so. */
  const until = async (ready: () => boolean, ms: number, gaveUp: () => boolean): Promise<boolean> => {
    const end = deadlineClock() + ms;
    while (!ready()) {
      if (gaveUp() || deadlineClock() >= end) return false;
      await pause(POLL_MS);
    }
    return true;
  };

  const answerOf = (threadKey: string, runtimeTabId: string, tab: AgentTab, state: DesktopPreviewTabState): ClaimedPersonTab | AutomationRefusal => {
    const title = state.navStatus.kind === "Idle" ? "" : state.navStatus.title;
    const masked = maskHousekeepingPairs(deps.sessions, threadKey, [addressOf(state), title], 4_096, 8_192);
    if ("kind" in masked) return masked;
    return { tabRef: deps.refOf(runtimeTabId, tab), owner: threadKey, url: masked[0] ?? "", title: masked[1] ?? "" };
  };

  /** The claim is for the page the caller expects, when it says which. */
  const moved = (url: string, claim: PersonTabClaim): boolean =>
    (claim.expectedUrl !== undefined && URL.parse(claim.expectedUrl)?.href !== URL.parse(url)?.href) ||
    (claim.expectedOrigin !== undefined && webOriginOf(claim.expectedOrigin) !== webOriginOf(url));

  const personHolds = (runtimeTabId: string, state: DesktopPreviewTabState): boolean =>
    state.controller === "human" || tabs.isExplicitHumanTakeover?.(runtimeTabId) === true;

  /** Every condition of a new claim against the tab as it is now. The person's hold comes first: it hides the address. */
  const claimable = (threadKey: string, runtimeTabId: string, claim: PersonTabClaim): { readonly state: DesktopPreviewTabState; readonly url: string } | AutomationRefusal => {
    const state = tabs.state(runtimeTabId);
    if (state === null || state.webContentsId === null) return refusal("tab_closed", "This thread has no open tab with this id.");
    if (!isPersistent(runtimeTabId)) return refusal("restricted_url", "Agents may not use this tab.");
    if (!claim.mentioned && personHolds(runtimeTabId, state)) return refusal("user_in_control", "The person is using this tab.");
    const url = visible(runtimeTabId, state);
    if (typeof url !== "string") return url;
    if (moved(url, claim)) return refusal("stale_tab_mention", "The tab shows another page than expected.");
    const open = [...agentTabs.values()].filter((tab) => !tab.closed);
    if (open.length >= MAX_AGENT_TABS || open.filter((tab) => tab.threadKey === threadKey).length >= MAX_AGENT_TABS_PER_THREAD) {
      return refusal("tab_limit", "Too many agent tabs are open; close one first.");
    }
    return { state, url };
  };

  /** An agent tab, or a tab claimed before: the same reference, held for the newer request too. */
  const alreadyHeld = (threadKey: string, requestId: string, runtimeTabId: string, claim: PersonTabClaim): ClaimedPersonTab | AutomationRefusal | null => {
    const tab = agentTabs.get(runtimeTabId);
    if (tab === undefined || tab.closed || tab.threadKey !== threadKey) return null;
    const state = tabs.state(runtimeTabId) ?? tab.asleep?.state ?? null;
    if (state === null) return refusal("tab_closed", "This thread has no open tab with this id.");
    if (moved(addressOf(state), claim)) return refusal("stale_tab_mention", "The tab shows another page than expected.");
    const at = relayRequestSeq(requestId);
    if (tab.claim && at) tab.claim = { ...tab.claim, ...at };
    return answerOf(threadKey, runtimeTabId, tab, state);
  };

  const claimTab = async (threadKey: string, requestId: string, claim: PersonTabClaim, disposed: () => boolean): Promise<ClaimedPersonTab | AutomationRefusal> => {
    const over = () => (disposed() ? refusal("disconnected", "This automation port was disposed.") : late(threadKey, requestId, claim.deadlineAt));
    const stop = () => over() !== null;
    const runtimeTabId = runtimeIdOf(threadKey, claim.tabId);
    if (runtimeTabId === null) return refusal("not_owner", "This tab does not belong to this thread.");
    const first = over();
    if (first) return first;
    const held = alreadyHeld(threadKey, requestId, runtimeTabId, claim);
    if (held) return held;
    if (!(await until(() => !releasing.has(runtimeTabId), RELEASE_WAIT_MS, stop))) {
      return over() ?? refusal("unavailable", "The tab is still being given back from an earlier claim; try again.");
    }
    // A hidden tab the person left hibernates, and only its window can bring the page back.
    const settled = () => {
      const state = tabs.state(runtimeTabId);
      return state !== null && state.webContentsId !== null && state.navStatus.kind !== "Idle";
    };
    const bare = bareTabId(threadKey, runtimeTabId);
    if (tabs.state(runtimeTabId) === null && bare !== null) {
      if (deps.renderer.wake?.({ threadKey, tabId: bare, ...(claim.deadlineAt === undefined ? {} : { deadlineAt: claim.deadlineAt }) }) !== false) {
        await until(settled, WAKE_WAIT_MS, stop);
      }
    }
    const before = claimable(threadKey, runtimeTabId, claim);
    if ("kind" in before) return over() ?? before;
    if (deps.egress?.dnsCheck === true || deps.egress?.lookup !== undefined) {
      const denied = await checkAgentUrlDns(before.url, deps.egress);
      if (denied) return denied;
    }
    // From here to the record nothing waits: what is checked is what is claimed.
    const now = claimable(threadKey, runtimeTabId, claim);
    const at = relayRequestSeq(requestId);
    const ended = over();
    if (ended || at === null) return ended ?? refusal("expired", "The call ended before the tab was claimed.");
    if ("kind" in now) return now;
    if (now.url !== before.url && webOriginOf(now.url) !== webOriginOf(before.url)) return refusal("unavailable", "The tab moved to another site while it was being claimed; try again.");
    const raced = alreadyHeld(threadKey, requestId, runtimeTabId, claim);
    if (raced) return raced;
    if (bare === null || releasing.has(runtimeTabId)) return refusal("unavailable", "The tab could not be claimed; try again.");
    const popups = tabs.listPopups?.(runtimeTabId) ?? [];
    const claimedAt = deps.now();
    const tab: AgentTab = {
      threadKey, tabId: bare, origin: "person", seen: true, generation: nextGeneration(), surfaceGeneration: 1,
      // While the person types here every step waits for them; a takeover they asked for ends only when they say so.
      controller: tabs.isExplicitHumanTakeover?.(runtimeTabId) === true ? "human" : "agent",
      humanInputActive: now.state.controller === "human",
      webContentsId: now.state.webContentsId, url: now.url, lastNavKind: now.state.navStatus.kind,
      authorizedLoopbackOrigin: canonicalLoopbackOrigin(now.url), inFlightAgentNavOrigin: null,
      closed: false, kept: false, lastTouchAt: claimedAt, lastEffectStartedAt: claimedAt,
      claim: { ...at, privatePopups: new Set(popups.map((popup) => popup.tabId)), privateContents: new Set(popups.map((popup) => popup.webContents.id)) },
    };
    agentTabs.set(runtimeTabId, tab);
    deps.opened(runtimeTabId, tab, now.state);
    // A page that stays frozen fails the step that needs it; the claim itself holds.
    await tabs.wakeGuest?.(runtimeTabId).catch(() => undefined);
    return answerOf(threadKey, runtimeTabId, tab, tabs.state(runtimeTabId) ?? now.state);
  };

  const isPrivatePopup = (popupTabId: string): boolean => {
    const popup = tabs.getPopup?.(popupTabId);
    const claim = popup === undefined ? undefined : agentTabs.get(popup.openerTabId)?.claim;
    if (popup === undefined || claim === undefined) return false;
    // A popup that one of the person's popups opened is theirs as well.
    if (!claim.privatePopups.has(popupTabId) && popup.sourceWebContentsId !== undefined && claim.privateContents.has(popup.sourceWebContentsId)) {
      claim.privatePopups.add(popupTabId);
      claim.privateContents.add(popup.webContents.id);
    }
    return claim.privatePopups.has(popupTabId);
  };

  /** Clears what the agent left on a released page. Its record stays in releasing until that has landed. */
  const settlePage = async (runtimeTabId: string, tab: AgentTab): Promise<void> => {
    const gone = () => {
      const state = tabs.state(runtimeTabId);
      return deps.isDestroyed() || state === null || state.webContentsId !== tab.webContentsId;
    };
    await until(() => (tab.stepsInFlight ?? 0) === 0, STEPS_WAIT_MS, gone);
    let wait = 1_000;
    // A step that outlived the wait may still set something: the page counts as clear only once none runs.
    while (!gone() && (!(await deps.clearPage(runtimeTabId)) || (tab.stepsInFlight ?? 0) > 0)) {
      await pause(wait);
      wait = Math.min(wait * 2, MAX_CLEAR_RETRY_MS);
    }
    deps.dropPage(tab);
    if (releasing.get(runtimeTabId) === tab) releasing.delete(runtimeTabId);
    if (!deps.isDestroyed()) tabs.restoreForPerson?.(runtimeTabId);
  };

  /** One page goes back: out of the registry now, its dialogs to the person, and the agent's leftovers cleared after. */
  const giveBack = (runtimeTabId: string, tab: AgentTab): void => {
    releasing.set(runtimeTabId, tab);
    deps.detach(runtimeTabId, tab);
    tabs.giveDialogsBack?.(runtimeTabId);
    void settlePage(runtimeTabId, tab).catch(() => releasing.delete(runtimeTabId));
  };

  /** A popup of a claimed tab. Nobody ever saw a hidden one, so it closes; one the person can see stays theirs. */
  const giveBackPopup = (popup: ManagedPopupTabRecord): void => {
    const record = agentTabs.get(popup.tabId);
    if (popup.hidden) {
      if (record) deps.detach(popup.tabId, record);
      popup.close();
    } else if (record) giveBack(popup.tabId, record);
    else tabs.giveDialogsBack?.(popup.tabId);
  };

  const release = (runtimeTabId: string): void => {
    const tab = agentTabs.get(runtimeTabId);
    if (tab?.claim === undefined || tab.closed) return;
    const own = (tabs.listPopups?.(runtimeTabId) ?? []).filter((popup) => !isPrivatePopup(popup.tabId));
    giveBack(runtimeTabId, tab);
    for (const popup of own) giveBackPopup(popup);
  };

  /** Takes one page of the person's from the agent for good: a claimed tab, or a popup under one, private from now on. */
  const takeBack = (runtimeTabId: string): boolean => {
    if (agentTabs.get(runtimeTabId)?.claim !== undefined) {
      release(runtimeTabId);
      return true;
    }
    const popup = tabs.getPopup?.(runtimeTabId);
    const claim = popup === undefined ? undefined : agentTabs.get(popup.openerTabId)?.claim;
    if (popup === undefined || claim === undefined || popup.hidden) return false;
    claim.privatePopups.add(popup.tabId);
    claim.privateContents.add(popup.webContents.id);
    giveBackPopup(popup);
    return true;
  };

  const releaseWhere = (threadKey: string, matches: (claim: NonNullable<AgentTab["claim"]>) => boolean): void => {
    for (const [runtimeTabId, tab] of [...agentTabs]) {
      if (tab.threadKey === threadKey && tab.claim && matches(tab.claim)) release(runtimeTabId);
    }
  };

  /** Whether this id names one of the thread's unclaimed tabs, which its agent may already see in the list. */
  const isUnclaimed = (threadKey: string, tabId: string): boolean => {
    const runtimeTabId = runtimeIdOf(threadKey, tabId);
    return runtimeTabId !== null && unclaimed(threadKey).some((tab) => tab.runtimeTabId === runtimeTabId);
  };

  /** A run ended: gives back what the thread claimed up to that request. Another attachment's claims ended with it. */
  const releaseThrough = (threadKey: string, through: string): boolean => {
    const at = relayRequestSeq(through);
    if (at === null) return false;
    const ended = endedThrough.get(threadKey) ?? new Map<string, number>();
    endedThrough.set(threadKey, ended.set(at.client, Math.max(ended.get(at.client) ?? 0, at.seq)));
    releaseWhere(threadKey, (claim) => claim.client === at.client && claim.seq <= at.seq);
    return true;
  };

  return {
    isPrivatePopup,
    release,
    nextGeneration,
    releasingTab: (runtimeTabId: string): AgentTab | undefined => releasing.get(runtimeTabId),
    /** The port calls that know of the person's tabs, on top of the ones for agent tabs and popups. */
    actions: (threadKey: string, disposed: () => boolean, base: Pick<AutomationPort, "listTabs" | "selectTab">): Pick<AutomationPort, "listTabs" | "selectTab" | "claimPersonTab" | "releaseClaimedTabs" | "releasePersonTab"> => ({
      async listTabs() {
        const listed = await base.listTabs();
        if ("kind" in listed) return listed;
        const found = listUnclaimed(threadKey);
        if ("kind" in found) return found;
        return found.length > 0 ? { ...listed, unclaimed: found } : listed;
      },
      async selectTab(query) {
        const selected = await base.selectTab(query);
        const known = "kind" in selected && selected.reason === "tab_closed" && query.tabId !== undefined && isUnclaimed(threadKey, query.tabId);
        return known ? refusal("unclaimed_tab", "The person opened this tab; claim it before using it.") : selected;
      },
      claimPersonTab: (requestId, claim) => claimTab(threadKey, requestId, claim, disposed),
      releaseClaimedTabs: (through) => releaseThrough(threadKey, through),
      releasePersonTab: (ref) => {
        const tab = agentTabs.get(ref.tabId);
        return tab?.threadKey === threadKey && tab.generation === ref.generation && takeBack(ref.tabId);
      },
    }),
    /** The thread's host connection went: nothing it claimed stays claimed. */
    releaseThread(threadKey: string): void {
      endedThrough.delete(threadKey);
      releaseWhere(threadKey, () => true);
    },
  };
}

/** The tab id inside a runtime id of this thread's Browser tab, or null when the runtime id is not one. */
export function bareTabId(threadKey: string, runtimeTabId: string): string | null {
  let parts: unknown;
  try {
    parts = JSON.parse(runtimeTabId);
  } catch {
    return null;
  }
  const tabId = Array.isArray(parts) && parts.length === 4 ? (parts[3] as unknown) : null;
  return typeof tabId === "string" && tabId !== "" && runtimeTabIdFor(threadKey, tabId) === runtimeTabId ? tabId : null;
}
