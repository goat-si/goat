// Input an agent CDP lease pressed and has not let go of yet, and the reset that lets go of it when the lease ends
// partway through a sequence: the person took the tab (a trusted Escape or click flips its controller to human), the
// host stopped the cell, or the deadline passed between a press and its release. Without it the page keeps a held
// mouse button or key. GOAT 1 parity: apps/server/src/preview/actionChannel.ts:113-128 resetPressedInput
// (Input.cancelDragging, then mouseReleased at the press point) used by actionClick.ts:12-19 and pointerInput.ts:77-94.

type HeldButton = { readonly button: string; readonly x: number; readonly y: number };
type HeldKey = { readonly key: string; readonly code?: string; readonly vk?: number };

/**
 * How long a new lease on the tab waits for a release still on its way (its injection window wakes a frozen page and
 * keys probe focus first), so the release cannot land after, and let go of, the next lease's press.
 */
export const HELD_RELEASE_WAIT_MS = 1_000;

export interface HeldInputSnapshot {
  readonly buttons: ReadonlyArray<HeldButton>;
  readonly keys: ReadonlyArray<HeldKey>;
}

/** Thrown inside a send when its lease ended before the input went out: nothing reached the page. */
export const NOT_DISPATCHED: Error = new Error("The CDP lease ended before the input went out.");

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
  note(method: string, params: Record<string, unknown>, receipt: "dispatched" | "unknown"): void;
  /** An intercepted HTML5 drop ended Chromium's drag, which consumed the press: nothing to release. */
  consumeButtons(): void;
  /** Puts back buttons a drop refused before sending took (the drag is still on). */
  restoreButtons(buttons: ReadonlyArray<HeldButton>): void;
  /** Buttons held now. */
  heldButtons(): ReadonlyArray<HeldButton>;
  /** Snapshot of what is held, cleared so it is released at most once; null when nothing is held. */
  take(): HeldInputSnapshot | null;
}

export function createHeldAgentInput(): HeldAgentInput {
  const buttons = new Map<string, HeldButton>();
  const keys = new Map<string, HeldKey>();
  return {
    note(method, params, receipt) {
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

/**
 * Lets go of a snapshot: Input.cancelDragging when a button is held (ends a drag the press started), mouseReleased per
 * button at its press point, keyUp per key. Every call is issued at once, in that order, so CDP keeps the order ahead
 * of anything the next lease sends; failures are swallowed (the page may be gone). Never throws.
 */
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

