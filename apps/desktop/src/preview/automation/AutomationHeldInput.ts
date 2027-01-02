// Release held input when a lease ends mid-gesture to avoid stuck buttons and keys.
// Follow GOAT 1 resetPressedInput in apps/server/src/preview/actionChannel.ts:113-128.
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPortsContract.ts";
import { onRelayRequestCancelled } from "./relayDeadline.ts";

type HeldButton = { readonly button: string; readonly x: number; readonly y: number };
type HeldKey = { readonly key: string; readonly code?: string; readonly vk?: number };

// Allow time for a frozen page to wake and for the key focus probe to finish.
export const HELD_RELEASE_WAIT_MS = 1_000;

export interface HeldInputSnapshot {
  readonly buttons: ReadonlyArray<HeldButton>;
  readonly keys: ReadonlyArray<HeldKey>;
}

export const NOT_DISPATCHED: Error = new Error("The CDP lease ended before the input went out.");

/** Thrown inside a send when an unfocused guest cannot take the input: nothing was sent anywhere. */
export class GuestInputRefusedError extends Error {
  override readonly name = "GuestInputRefusedError";
}

/** One snapshot of several, each button and key once (the first snapshot's press point wins); null when nothing is held. */
export function mergeHeldInput(snapshots: ReadonlyArray<HeldInputSnapshot | null>): HeldInputSnapshot | null {
  const buttons = new Map<string, HeldButton>();
  const keys = new Map<string, HeldKey>();
  for (const snapshot of snapshots) {
    for (const b of snapshot?.buttons ?? []) if (!buttons.has(b.button)) buttons.set(b.button, b);
    for (const k of snapshot?.keys ?? []) {
      const id = k.code !== undefined && k.code !== "" ? k.code : k.key;
      if (!keys.has(id)) keys.set(id, k);
    }
  }
  return buttons.size === 0 && keys.size === 0 ? null : { buttons: [...buttons.values()], keys: [...keys.values()] };
}

export interface HeldAgentInput {
  /** Records an input step whose receipt is dispatched or unknown (an unknown press may have landed). */
  note(method: string, params: Record<string, unknown>, receipt: "dispatched" | "unknown" | "unsent"): void;
  /** An intercepted HTML5 drop ended Chromium's drag, which consumed the press: nothing to release. */
  consumeButtons(): void;
  /** Puts back buttons a drop refused before sending took (the drag is still on). */
  restoreButtons(buttons: ReadonlyArray<HeldButton>): void;
  heldButtons(): ReadonlyArray<HeldButton>;
  /** Snapshot of what is held, cleared so it is released at most once; null when nothing is held. */
  take(): HeldInputSnapshot | null;
}

export function createHeldAgentInput(): HeldAgentInput {
  const buttons = new Map<string, HeldButton>();
  const keys = new Map<string, HeldKey>();
  return {
    note(method, params, receipt) {
      if (receipt === "unsent") return;
      const type = params["type"];
      if (method === "Input.dispatchMouseEvent") {
        const button = typeof params["button"] === "string" ? params["button"] : "left";
        const x = params["x"];
        const y = params["y"];
        if (type === "mousePressed" && button !== "none" && typeof x === "number" && typeof y === "number") {
          buttons.set(button, { button, x, y });
        } else if (type === "mouseReleased" && receipt === "dispatched") {
          buttons.delete(button);
        }
        return;
      }
      if (method !== "Input.dispatchKeyEvent" || typeof params["key"] !== "string") return;
      const key = params["key"];
      const code = typeof params["code"] === "string" ? params["code"] : undefined;
      const id = code !== undefined && code !== "" ? code : key;
      if (type === "keyDown" || type === "rawKeyDown") {
        const vk = params["windowsVirtualKeyCode"];
        keys.set(id, { key, ...(code !== undefined ? { code } : {}), ...(typeof vk === "number" ? { vk } : {}) });
      } else if (type === "keyUp" && receipt === "dispatched") {
        keys.delete(id);
      }
    },
    consumeButtons() {
      buttons.clear();
    },
    restoreButtons(restored) {
      for (const b of restored) if (!buttons.has(b.button)) buttons.set(b.button, b);
    },
    heldButtons() {
      return [...buttons.values()];
    },
    take() {
      if (buttons.size === 0 && keys.size === 0) return null;
      const snapshot = { buttons: [...buttons.values()], keys: [...keys.values()] };
      buttons.clear();
      keys.clear();
      return snapshot;
    },
  };
}

// Queue all releases before awaiting any so CDP orders them ahead of the next lease's input.
export async function releaseHeldAgentInput(
  held: HeldInputSnapshot,
  send: (method: string, params: Record<string, unknown>) => Promise<unknown>,
): Promise<void> {
  const calls: Array<Promise<unknown>> = [];
  const issue = (method: string, params: Record<string, unknown>) => {
    try {
      calls.push(send(method, params));
    } catch {
      // A session that throws synchronously is gone; nothing is held there any more.
    }
  };
  if (held.buttons.length > 0) issue("Input.cancelDragging", {});
  for (const { button, x, y } of held.buttons) {
    issue("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button, buttons: 0, clickCount: 1 });
  }
  for (const { key, code, vk } of held.keys) {
    issue("Input.dispatchKeyEvent", {
      type: "keyUp",
      key,
      ...(code !== undefined ? { code } : {}),
      ...(vk !== undefined ? { windowsVirtualKeyCode: vk, nativeVirtualKeyCode: vk } : {}),
    });
  }
  await Promise.allSettled(calls);
}


/** Waits while an input is down. A cancelled request, a dialog and the end of the lease end the hold. */
export async function waitWhileHeld(
  ms: number, tabId: string, tabs: Pick<AutomationTabSource, "waitForDialogOpen">, requestId: string, leaseOffs: Array<() => void>, leaseLive: () => boolean,
): Promise<void> {
  if (!leaseLive()) return;
  const dialog = tabs.waitForDialogOpen?.(tabId);
  let off = () => undefined as void;
  let timer: ReturnType<typeof setTimeout> | undefined;
  await new Promise<void>((resolve) => {
    timer = setTimeout(resolve, ms);
    leaseOffs.push(resolve);
    void dialog?.promise.then(() => resolve());
    off = onRelayRequestCancelled(requestId, resolve);
  });
  clearTimeout(timer);
  dialog?.cancel();
  off();
}

/** An agent input send on its way to the page; outlived once a new lease stopped waiting for it. */
export type InputFlight = { readonly done: Promise<void>; outlived: boolean };

// A late release could undo the next lease's press. Fence timed-out releases and defer
// cleanup of late presses until the live lease ends.
export function createHeldInputTracker(waitMs: number = HELD_RELEASE_WAIT_MS) {
  const pendingReleases = new Map<string, { readonly done: Promise<void>; readonly fences: ReadonlyArray<{ stale: boolean }> }>();
  const inFlight = new Map<string, Set<InputFlight>>();
  const deferred = new Map<string, HeldInputSnapshot[]>();
  /** Live CDP leases per tab across every port (a reconnect leaves the old port's sends in flight). */
  const liveLeases = new Map<string, number>();
  const settlesInTime = async (pending: Promise<unknown>): Promise<boolean> => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([pending.then(() => true), new Promise<boolean>((resolve) => (timer = setTimeout(() => resolve(false), waitMs)))]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
    }
  };
  const tracker = {
    openLease(tabId: string): () => void {
      liveLeases.set(tabId, (liveLeases.get(tabId) ?? 0) + 1);
      let open = true;
      return () => {
        if (!open) return;
        open = false;
        const left = (liveLeases.get(tabId) ?? 1) - 1;
        if (left > 0) liveLeases.set(tabId, left);
        else liveLeases.delete(tabId);
      };
    },
    hasLiveLease: (tabId: string): boolean => liveLeases.has(tabId),
    busy: (tabId: string): boolean => pendingReleases.has(tabId) || inFlight.has(tabId),
    trackRelease(tabId: string, fence: { stale: boolean }, sent: Promise<unknown>): void {
      const prev = pendingReleases.get(tabId);
      const entry = { done: Promise.all([prev?.done, sent]).then(() => undefined), fences: [...(prev?.fences ?? []), fence] };
      pendingReleases.set(tabId, entry);
      void entry.done.then(() => {
        if (pendingReleases.get(tabId) === entry) pendingReleases.delete(tabId);
      });
    },
    beginFlight(tabId: string): { readonly flight: InputFlight; readonly land: () => void } {
      let land: () => void = () => undefined;
      const flight: InputFlight = { done: new Promise<void>((resolve) => (land = resolve)), outlived: false };
      const set = inFlight.get(tabId) ?? new Set<InputFlight>();
      set.add(flight);
      inFlight.set(tabId, set);
      return {
        flight,
        land: () => {
          set.delete(flight);
          if (set.size === 0 && inFlight.get(tabId) === set) inFlight.delete(tabId);
          land();
        },
      };
    },
    async awaitSettled(tabId: string): Promise<void> {
      const flights = [...(inFlight.get(tabId) ?? [])];
      if (flights.length > 0 && !(await settlesInTime(Promise.all(flights.map((f) => f.done))))) {
        for (const flight of flights) flight.outlived = true;
      }
      const pending = pendingReleases.get(tabId);
      if (!pending || (await settlesInTime(pending.done))) return;
      for (const fence of pending.fences) fence.stale = true;
      if (pendingReleases.get(tabId) === pending) pendingReleases.delete(tabId);
    },
    defer(tabId: string, snapshot: HeldInputSnapshot): void {
      deferred.set(tabId, [...(deferred.get(tabId) ?? []), snapshot]);
    },
    takeDeferred(tabId: string): HeldInputSnapshot[] {
      const taken = deferred.get(tabId) ?? [];
      deferred.delete(tabId);
      return taken;
    },
    /** What a lease lets go of with. A page that is gone has nothing down. */
    releaser(
      tabId: string, tabs: Pick<AutomationTabSource, "dispatchDirectInput" | "withAgentInputInjection" | "hasOpenDialog" | "waitForDialogClosed">,
      session: Pick<AutomationCdpSession, "send">, pageGone: () => boolean,
    ) {
      const release = (snapshot: HeldInputSnapshot | null, outlived = false): Promise<void> | null => {
        if (snapshot === null || pageGone()) return null;
        // Outlived press landed after a newer lease started: defer so we don't release the newer lease's button.
        if (outlived && tracker.hasLiveLease(tabId)) {
          tracker.defer(tabId, snapshot);
          return null;
        }
        // The page takes no input behind a dialog. A lease that is live when it closes releases this at its end.
        if (tabs.hasOpenDialog?.(tabId) === true && tabs.waitForDialogClosed) {
          tracker.defer(tabId, snapshot);
          void tabs.waitForDialogClosed(tabId).promise.then(() => {
            if (!tracker.hasLiveLease(tabId)) release(mergeHeldInput(tracker.takeDeferred(tabId)));
          });
          return null;
        }
        const direct = tabs.dispatchDirectInput;
        const fence = { stale: false };
        // Route key releases through direct input because unfocused webviews drop root CDP key events.
        const run = () =>
          releaseHeldAgentInput(snapshot, async (method, params) =>
            fence.stale ? {} : method === "Input.dispatchKeyEvent" && direct && (await direct(tabId, method, params)) ? {} : fence.stale ? {} : session.send(method, params));
        const inject = tabs.withAgentInputInjection;
        const sent = (inject ? inject(tabId, run, { kind: "any" }).then(() => undefined).catch(() => run()) : run()).catch(() => undefined);
        tracker.trackRelease(tabId, fence, sent);
        return sent;
      };
      return release;
    },
  };
  return tracker;
}
