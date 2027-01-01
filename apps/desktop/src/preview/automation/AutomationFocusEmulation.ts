// An agent works in tabs the person is not looking at. While it does, their pages behave as if they had the focus.
import type { AutomationCdpSession } from "./AutomationPortsContract.ts";

export const FOCUS_EMULATION_TIMEOUT_MS = 2_000;
/** How long a page keeps its emulated focus for the next call of the agent: a model takes its time between two. */
export const FOCUS_KEPT_MS = 120_000;

export interface LeaseDialogProbe {
  readonly hasOpen: () => boolean;
  readonly waitForOpen?: () => { readonly promise: Promise<unknown>; readonly cancel: () => void };
}

// CDP preserves send order. Claim before enabling so only the last lease to leave disables focus emulation.
export interface FocusEmulationClaim {
  readonly acquire: () => void;
  /** Leaves the set; true when this claim was held and no other lease still wants emulation on the tab. */
  readonly release: () => boolean;
  readonly tabId: string;
}

const focusEmulationWanted = new Map<string, Set<symbol>>();
const kept = new Map<string, { readonly timer: ReturnType<typeof setTimeout>; readonly off: () => void }>();

/** Without the agent on the tab the page's focus is its own again: the person took it, or it closed. */
export function keepFocusEmulationOnlyFor(tabId: string, tab: { readonly closed: boolean; readonly controller: string }): void {
  if (tab.closed || tab.controller !== "agent") endKeptFocusEmulation(tabId);
}

export function endKeptFocusEmulation(tabId: string): void {
  const held = kept.get(tabId);
  if (held === undefined) return;
  clearTimeout(held.timer);
  kept.delete(tabId);
  held.off();
}

/** The same for all tabs of one thread, whose connection ended, or of every thread. */
export function endKeptFocusEmulationOf(tabs: ReadonlyMap<string, { readonly threadKey: string }>, threadKey?: string): void {
  for (const [id, tab] of tabs) if (threadKey === undefined || tab.threadKey === threadKey) endKeptFocusEmulation(id);
}

export const focusEmulationClaim = (tabId: string): FocusEmulationClaim => {
  const token = Symbol("focus-emulation");
  let held = false;
  return {
    tabId,
    acquire: () => {
      held = true;
      clearTimeout(kept.get(tabId)?.timer);
      kept.delete(tabId);
      const wanted = focusEmulationWanted.get(tabId) ?? new Set<symbol>();
      wanted.add(token);
      focusEmulationWanted.set(tabId, wanted);
    },
    release: () => {
      if (!held) return false;
      held = false;
      const wanted = focusEmulationWanted.get(tabId);
      wanted?.delete(token);
      if (wanted && wanted.size > 0) return false;
      focusEmulationWanted.delete(tabId);
      return true;
    },
  };
};

export const focusEmulationClaimCount = (tabId: string): number => focusEmulationWanted.get(tabId)?.size ?? 0;

/**
 * A lease stops wanting focus emulation; the last one out turns it off. Without a claim, it always turns it off.
 * `keepForNext`: the agent goes on with the tab. A page that lost its focus here would close the text editor that the
 * agent's click opened, and its next text would reach nothing.
 */
export function releaseLeaseFocusEmulation(session: Pick<AutomationCdpSession, "send">, claim?: FocusEmulationClaim, keepForNext = false): void {
  if (claim !== undefined && !claim.release()) return;
  const off = () => void session.send("Emulation.setFocusEmulationEnabled", { enabled: false }).catch(() => undefined);
  if (claim === undefined || !keepForNext) return off();
  const timer = setTimeout(() => endKeptFocusEmulation(claim.tabId), FOCUS_KEPT_MS);
  timer.unref?.();
  kept.set(claim.tabId, { timer, off });
}

/** The end of a lease. Keys released through CDP need the page focused: emulation stays until `releasing` went out. */
export function endLeaseFocusEmulation(session: Pick<AutomationCdpSession, "send">, claim: FocusEmulationClaim, releasing: Promise<void> | null, agentGoesOn: () => boolean): void {
  const release = () => releaseLeaseFocusEmulation(session, claim, agentGoesOn());
  if (releasing) void releasing.then(release);
  else release();
}

// Dialogs block emulation commands. Release the claim on timeout or dialog open so
// a late enable still has a matching disable once the last lease leaves.
export async function enableLeaseFocusEmulation(
  session: Pick<AutomationCdpSession, "send">,
  isStillActive: () => boolean,
  dialogs?: LeaseDialogProbe,
  timeoutMs: number = FOCUS_EMULATION_TIMEOUT_MS,
  claim?: FocusEmulationClaim,
): Promise<boolean> {
  if (dialogs?.hasOpen() === true) return false;
  claim?.acquire();
  const enabled = session.send("Emulation.setFocusEmulationEnabled", { enabled: true }).then(
    () => true,
    () => false,
  );
  const dialogWait = dialogs?.waitForOpen?.();
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const outcome = await Promise.race([
      enabled.then((ok) => (ok ? ("enabled" as const) : ("failed" as const))),
      new Promise<"timeout">((resolve) => {
        timer = setTimeout(() => resolve("timeout"), timeoutMs);
      }),
      ...(dialogWait ? [dialogWait.promise.then(() => "dialog" as const)] : []),
    ]);
    if (outcome === "enabled" && isStillActive()) return true;
    releaseLeaseFocusEmulation(session, claim);
    return false;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    dialogWait?.cancel();
  }
}
