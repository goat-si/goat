// Lease & dialog helpers for AutomationPorts.ts:
// - BD-209-R1: race effecting CDP input calls against JS dialog open events so confirm()/prompt()
//   never deadlock click/key dispatch, and mask pendingDialog messages through DeliverySession.
// - BT-E03a: Playwright-style Input.setInterceptDrags + Input.dragIntercepted capture kept strictly
//   inside the desktop process (sanitized, never exposing raw DragData to untrusted lease callers).
import { REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPorts.ts";
import { refusal, type AutomationReceipt, type AutomationRefusal, type CdpLease } from "./AutomationPort.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import type { Cookies } from "./pageSecrets.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { scrubPopupObservationDraft } from "./AutomationPopupBridge.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, observationSlots, type Observation, type ObservationDraft, type ObservationLimits, type ObservationMasking } from "./Observation.ts";
import type { Delivery } from "./DeliverySession.ts";

export interface SanitizedDragData {
  readonly items: ReadonlyArray<{ readonly mimeType: string; readonly data: string; readonly title: string }>;
  readonly dragOperationsMask: number;
}

const MAX_INTERCEPTED_DRAG_ITEMS = 16;
const MAX_INTERCEPTED_DRAG_STR = 65_536;

export function sanitizeInterceptedDragData(raw: unknown): SanitizedDragData {
  const obj = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const rawItems = Array.isArray(obj["items"]) ? obj["items"] : [];
  const items: Array<{ readonly mimeType: string; readonly data: string; readonly title: string }> = [];
  for (const entry of rawItems) {
    if (items.length >= MAX_INTERCEPTED_DRAG_ITEMS) break;
    if (!entry || typeof entry !== "object") continue;
    const item = entry as Record<string, unknown>;
    const mimeType = typeof item["mimeType"] === "string" ? item["mimeType"].slice(0, 256) : "";
    if (!mimeType || mimeType.split(";")[0]?.trim().toLowerCase() === "text/uri-list") continue;
    const data = typeof item["data"] === "string" ? item["data"].slice(0, MAX_INTERCEPTED_DRAG_STR) : "";
    const title = typeof item["title"] === "string" ? item["title"].slice(0, 1024) : "";
    items.push({ mimeType, data, title });
  }
  const mask =
    typeof obj["dragOperationsMask"] === "number" && Number.isFinite(obj["dragOperationsMask"])
      ? obj["dragOperationsMask"]
      : 1;
  return { items, dragOperationsMask: mask };
}

export async function raceCdpSendWithDialog(
  tabs: Pick<AutomationTabSource, "hasOpenDialog" | "waitForDialogOpen">,
  tabId: string,
  method: string,
  innerSend: () => Promise<unknown>,
): Promise<unknown> {
  if (method === "Page.handleJavaScriptDialog" || method === "DOM.scrollIntoViewIfNeeded") {
    return innerSend();
  }
  if (tabs.hasOpenDialog?.(tabId) === true) {
    return {};
  }
  if (typeof tabs.waitForDialogOpen !== "function") {
    return innerSend();
  }
  const dialogWait = tabs.waitForDialogOpen(tabId);
  try {
    const sendPromise = innerSend();
    // Suppress late rejection if the dialog waiter wins and the tab closes before CDP settles.
    void sendPromise.catch(() => undefined);
    const raced = await Promise.race([
      sendPromise.then((value) => ({ kind: "cdp" as const, value })),
      dialogWait.promise.then(() => ({ kind: "dialog" as const })),
    ]);
    return raced.kind === "dialog" ? {} : raced.value;
  } finally {
    dialogWait.cancel();
  }
}

export function maskPendingDialogForThread(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  raw: { readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string },
): { readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string } {
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return { type: raw.type, message: REDACTION_REPLACEMENT };
  const obsMasking = masking as ObservationMasking;
  let value = obsMasking.redactText(obsMasking.maskDynamic(raw.message)).slice(0, DEFAULT_OBSERVATION_LIMITS.maxRunChars);
  const slot = {
    get: () => value,
    set: (next: string) => {
      value = next;
    },
    max: DEFAULT_OBSERVATION_LIMITS.maxRunChars,
  };
  const admitted = sessions.admit(threadKey, [slot]);
  if ("kind" in admitted) return { type: raw.type, message: REDACTION_REPLACEMENT };
  return { type: raw.type, message: value };
}

/** B1b: Fast-path observe() while a JS dialog is open so renderer-blocking CDP snapshots never hang. */
export async function observeOpenDialogFastPath(input: {
  readonly ref: CdpLease["ref"];
  readonly threadKey: string;
  readonly surfaceGeneration: number;
  readonly isPopup: boolean;
  readonly fallbackUrl: string | null;
  readonly state: DesktopPreviewTabState;
  readonly dialog: { readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string } | null;
  readonly readCookies?: () => Promise<Cookies | null>;
  readonly requestedLimits?: Partial<ObservationLimits>;
  readonly sessions: ReturnType<typeof createDeliverySessions>;
}): Promise<(Observation & { readonly delivery: Delivery }) | AutomationRefusal> {
  if (typeof input.readCookies === "function") {
    const cookies = await input.readCookies().catch(() => null);
    if (cookies && cookies.length > 0 && !input.sessions.remember(input.threadKey, [], cookies)) {
      return refusal("redaction_history_lost", "The masking memory for this thread exceeded its bounds.");
    }
  }
  const masking = input.sessions.masking(input.threadKey);
  if ("kind" in masking) return masking;
  const limits = { ...DEFAULT_OBSERVATION_LIMITS };
  for (const key of Object.keys(limits) as Array<keyof ObservationLimits>) {
    const asked = input.requestedLimits?.[key];
    if (typeof asked === "number" && Number.isFinite(asked) && asked >= 0) {
      limits[key] = Math.min(limits[key], Math.floor(asked));
    }
  }
  const nav = input.state.navStatus;
  const url = "url" in nav && typeof nav.url === "string" ? nav.url : (input.fallbackUrl ?? "");
  const title = "title" in nav && typeof nav.title === "string" ? nav.title : "";
  let draft: ObservationDraft = {
    ref: input.ref,
    surfaceGeneration: input.surfaceGeneration,
    url,
    title,
    frames: [{ frameId: "main", parentFrameId: null, url }],
    elements: [],
    ...(input.dialog !== null ? { dialog: input.dialog } : {}),
  };
  if (input.isPopup) {
    draft = scrubPopupObservationDraft(draft);
  }
  const observation = finalizeObservation(draft, masking, limits);
  const delivery = input.sessions.admit(input.threadKey, observationSlots(observation));
  if ("kind" in delivery) return delivery;
  return { ...observation, delivery };
}

export type DragInterceptState = {
  readonly wasIntercepted: () => boolean;
  readonly dispatchIntercepted: (
    type: "dragEnter" | "dragOver" | "drop" | "dragCancel",
    x: number,
    y: number,
    requestId: string,
    fallbackText?: string,
  ) => Promise<{ readonly result: Record<string, never>; readonly receipt?: AutomationReceipt } | AutomationRefusal>;
};

export async function runWithDragIntercept<T>(input: {
  readonly session: AutomationCdpSession;
  readonly admit: (params: Record<string, unknown>, requestId: string) => AutomationRefusal | null;
  readonly reserve: (requestId: string, fingerprint: string) => { readonly kind: "new" } | { readonly kind: "replay"; readonly receipt: AutomationReceipt } | { readonly kind: "refused"; readonly receipt: AutomationRefusal };
  readonly settle: (requestId: string, receipt: AutomationReceipt) => AutomationReceipt;
  readonly checkMutationAllowed: () => AutomationRefusal | null;
  readonly latchUnknown: (requestId: string) => void;
  readonly withPointerInjection?: (run: () => Promise<unknown>) => Promise<unknown>;
  readonly ref: CdpLease["ref"];
  readonly now: () => number;
  readonly run: (state: DragInterceptState) => Promise<T>;
}): Promise<T> {
  const dispatchDrag = async (
    params: Record<string, unknown>,
    requestId: string,
  ): Promise<{ readonly result: Record<string, never>; readonly receipt?: AutomationReceipt } | AutomationRefusal> => {
    const refused = input.admit(params, requestId);
    if (refused) return refused;
    const reservation = input.reserve(requestId, `cdp|${input.ref.tabId}|Input.dispatchDragEvent|${JSON.stringify(params)}`);
    if (reservation.kind !== "new") return reservation.kind === "refused" ? reservation.receipt : { result: {}, receipt: reservation.receipt };
    const blocked = input.checkMutationAllowed();
    if (blocked) return input.settle(requestId, blocked) as AutomationRefusal;
    try {
      const send = () => input.session.send("Input.dispatchDragEvent", params);
      await (input.withPointerInjection ? input.withPointerInjection(send) : send());
      return { result: {}, receipt: input.settle(requestId, { kind: "dispatched", requestId, ref: input.ref, at: input.now() }) };
    } catch {
      input.latchUnknown(requestId);
      return { result: {}, receipt: input.settle(requestId, { kind: "unknown", requestId, ref: input.ref, at: input.now(), reason: "lost_channel" }) };
    }
  };
  let interceptedData: SanitizedDragData | null = null;
  const offEvent = input.session.onEvent((method, params) => {
    if (method !== "Input.dragIntercepted") return;
    const rec = params && typeof params === "object" ? (params as Record<string, unknown>) : {};
    interceptedData = sanitizeInterceptedDragData(rec["data"]);
  });
  let interceptEnabled = false;
  try {
    try {
      await input.session.send("Input.setInterceptDrags", { enabled: true });
      interceptEnabled = true;
    } catch {
      // Older Chromium / mock CDP sessions without setInterceptDrags fall back cleanly.
    }
    return await input.run({
      wasIntercepted: () => interceptedData !== null,
      dispatchIntercepted: async (type, x, y, requestId, fallbackText) => {
        const captured = interceptedData;
        const items =
          captured && captured.items.length > 0
            ? captured.items
            : [{ mimeType: "text/plain", data: fallbackText ?? "", title: "" }];
        const data = {
          items,
          dragOperationsMask: captured?.dragOperationsMask ?? 1,
        };
        return dispatchDrag({ type, x, y, data }, requestId);
      },
    });
  } finally {
    offEvent();
    if (interceptEnabled) {
      void input.session.send("Input.setInterceptDrags", { enabled: false }).catch(() => undefined);
    }
  }
}

/** Upper bound on enabling focus emulation; the command normally answers within milliseconds. */
export const FOCUS_EMULATION_TIMEOUT_MS = 2_000;

/** The tab's JS dialog state, as far as focus emulation needs it. */
export interface LeaseDialogProbe {
  readonly hasOpen: () => boolean;
  readonly waitForOpen?: () => { readonly promise: Promise<unknown>; readonly cancel: () => void };
}

/**
 * Which lease last asked a tab's debugger to enable focus emulation. The debugger runs commands in the order they
 * were sent, so only that lease may turn emulation off again: a replaced lease whose enable lands late must not undo
 * the one its replacement turned on.
 */
export interface FocusEmulationOwnership {
  readonly claim: () => void;
  readonly owns: () => boolean;
  readonly release: () => void;
}

const focusEmulationOwners = new Map<string, symbol>();

/** One lease's claim on a tab's focus emulation (shared by every automation port on the tab's debugger). */
export const focusEmulationOwnership = (tabId: string): FocusEmulationOwnership => {
  const token = Symbol("focus-emulation");
  return {
    claim: () => {
      focusEmulationOwners.set(tabId, token);
    },
    owns: () => focusEmulationOwners.get(tabId) === token,
    release: () => {
      if (focusEmulationOwners.get(tabId) === token) focusEmulationOwners.delete(tabId);
    },
  };
};

/**
 * BD-207: awaits focus emulation before returning a CDP lease, rolling back cleanly if the lease ended mid-await.
 * A confirm()/prompt() paused in the page blocks the renderer, and Emulation commands do not answer until it is
 * closed, so the lease must not wait on them: emulation is skipped while a dialog is open, given up when one opens
 * mid-flight, and bounded by a timeout. An enable that lands after it was given up is turned off again, unless a
 * later lease has enabled emulation since (ownership).
 */
export async function enableLeaseFocusEmulation(
  session: Pick<AutomationCdpSession, "send">,
  isStillActive: () => boolean,
  dialogs?: LeaseDialogProbe,
  timeoutMs: number = FOCUS_EMULATION_TIMEOUT_MS,
  ownership?: FocusEmulationOwnership,
): Promise<boolean> {
  if (dialogs?.hasOpen() === true) return false;
  const disable = () => {
    if (ownership !== undefined && !ownership.owns()) return;
    ownership?.release();
    void session.send("Emulation.setFocusEmulationEnabled", { enabled: false }).catch(() => undefined);
  };
  ownership?.claim();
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
    if (outcome === "enabled") {
      if (isStillActive()) return true;
      disable();
      return false;
    }
    if (outcome !== "failed") {
      void enabled.then((ok) => {
        if (ok) disable();
      });
    }
    return false;
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    dialogWait?.cancel();
  }
}
