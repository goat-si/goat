// Lease & dialog helpers for AutomationPorts.ts:
// - BD-209-R1: race effecting CDP input calls against JS dialog open events so confirm()/prompt()
//   never deadlock click/key dispatch, and mask pendingDialog messages through DeliverySession.
// - BT-E03a: Playwright-style Input.setInterceptDrags + Input.dragIntercepted capture kept strictly
//   inside the desktop process (sanitized, never exposing raw DragData to untrusted lease callers).
import { REDACTION_REPLACEMENT } from "@goat2/secret-redaction";
import type { AutomationCdpSession, AutomationTabSource } from "./AutomationPorts.ts";
import type { AutomationReceipt, AutomationRefusal, CdpLease } from "./AutomationPort.ts";
import type { createDeliverySessions } from "./DeliverySession.ts";
import { DEFAULT_OBSERVATION_LIMITS, type ObservationMasking } from "./Observation.ts";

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
