// Keeps the keyboard of the person at this machine out of a tab an agent holds. An agent's click moves the window's focus into the
// tab's guest, so the next key the person types in the app would land in the agent's page. The keyboard opens only when the
// person clicks into that page or takes the tab over. What a click opened closes again when the page loses the focus and
// with the agent's next step.
import type { DesktopPreviewTabState } from "./previewContracts.ts";
import type { TabStore } from "./TabLife.ts";

type StateListener = (tabId: string, state: DesktopPreviewTabState) => void;

export type AgentKeyboardShield = ReturnType<typeof createAgentKeyboardShield>;

export const createAgentKeyboardShield = (deps: {
  readonly store: TabStore;
  readonly now: () => number;
  /** The tab is an agent's and no person owns it (AutomationAgentTabLookups.ts). */
  readonly isHeldByAgent: (tabId: string) => boolean;
  readonly isTakenOver: (tabId: string) => boolean;
  /** A person is using the tab right now, by click, typing or takeover. */
  readonly isPersonActive: (tabId: string) => boolean;
}) => {
  const { store } = deps;
  /** Tabs whose page the person clicked into and has not left, with no step of the agent since. */
  const clickedIn = new Set<string>();
  const closedAt = new Map<string, number>();
  /** The value the renderer last received per tab. */
  const delivered = new Map<string, boolean>();
  const listeners = new Set<StateListener>();

  const shields = (tabId: string): boolean =>
    !clickedIn.has(tabId) && !deps.isTakenOver(tabId) && deps.isHeldByAgent(tabId);
  // Read at delivery and never stored: a state that arrives late or out of order still carries the current value.
  const stamped = (tabId: string, state: DesktopPreviewTabState): DesktopPreviewTabState => {
    const on = shields(tabId);
    if (store.get().has(tabId)) delivered.set(tabId, on);
    else delivered.delete(tabId);
    return on ? { ...state, keyboardShielded: true } : state;
  };
  const deliver = (tabId: string): void => {
    const state = store.get().get(tabId);
    if (state === undefined) return;
    const next = stamped(tabId, state);
    for (const listener of [...listeners]) store.deliverEvent("state-change", tabId, () => listener(tabId, next));
  };
  const sync = (tabId: string): void => {
    if ((delivered.get(tabId) ?? false) !== shields(tabId)) deliver(tabId);
  };
  const close = (tabId: string): void => {
    if (clickedIn.delete(tabId)) closedAt.set(tabId, deps.now());
    sync(tabId);
  };

  return {
    shields,
    /**
     * A scroll past an agent's page, to watch it, takes nothing over. Right after a person's click it is part of what they
     * do there; once the tab went back to the agent it is not, though they may still type where they clicked.
     */
    letsScroll: (tabId: string): boolean =>
      shields(tabId) || (deps.isHeldByAgent(tabId) && !deps.isTakenOver(tabId) && !deps.isPersonActive(tabId)),
    sync,
    isHeldByAgent: deps.isHeldByAgent,
    /** A key the guest saw at `seenAt` is no person's: main had already stopped theirs, so it is a late echo of the agent's. */
    stoppedKeysAt: (tabId: string, seenAt: number): boolean =>
      shields(tabId) && seenAt >= (closedAt.get(tabId) ?? Number.NEGATIVE_INFINITY),
    personPressed: (tabId: string): void => {
      clickedIn.add(tabId);
      sync(tabId);
    },
    /** The agent, or a paired person on another machine, acts on the tab. Letting go of held input after a takeover does not count. */
    agentActed: (tabId: string): void => {
      if (!deps.isPersonActive(tabId)) close(tabId);
    },
    /** A press for someone else landed and may have taken the window's focus, which no event tells a window in the background. */
    pressLanded: (tabId: string): void => {
      if (shields(tabId)) deliver(tabId);
    },
    handedBack: close,
    pageBlurred: close,
    forget: (tabId: string): void => {
      clickedIn.delete(tabId);
      closedAt.delete(tabId);
    },
    /** The state events a renderer gets, each with whether it must keep the keyboard out of the tab. */
    subscribeStates: (listener: StateListener): (() => void) => {
      const off = store.subscribe((tabId, state) => listener(tabId, stamped(tabId, state)));
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
        off();
      };
    },
  };
};
