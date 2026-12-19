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
import { resolveDialogFrameLocation } from "../dialogLocation.ts";
import { scrubPopupObservationDraft } from "./AutomationPopupBridge.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, observationSlots, type Observation, type ObservationDraft, type ObservationLimits, type ObservationMasking, type Slot } from "./Observation.ts";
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

type DialogPayload = {
  readonly seq?: number;
  readonly type: "alert" | "confirm" | "prompt" | "beforeunload";
  readonly message: string;
  readonly origin?: string;
  readonly url?: string;
};

function sanitizeDialogOriginAndUrl(
  rawUrl: string | undefined,
  rawOrigin: string | undefined,
): { readonly origin?: string; readonly url?: string } {
  return resolveDialogFrameLocation({
    ...(rawUrl !== undefined ? { url: rawUrl } : {}),
    ...(rawOrigin !== undefined ? { origin: rawOrigin } : {}),
  });
}

export function maskPendingDialogForThread(
  sessions: ReturnType<typeof createDeliverySessions>,
  threadKey: string,
  raw: DialogPayload,
): DialogPayload {
  const seqField = typeof raw.seq === "number" ? { seq: raw.seq } : {};
  const masking = sessions.masking(threadKey);
  if ("kind" in masking) return { ...seqField, type: raw.type, message: REDACTION_REPLACEMENT };
  const obsMasking = masking as ObservationMasking;
  const maskStr = (text: string, max: number): string => obsMasking.redactText(obsMasking.maskDynamic(text)).slice(0, max);
  let value = maskStr(raw.message, DEFAULT_OBSERVATION_LIMITS.maxRunChars);
  const location = sanitizeDialogOriginAndUrl(raw.url, raw.origin);
  let maskedOrigin = location.origin !== undefined ? maskStr(location.origin, DEFAULT_OBSERVATION_LIMITS.maxUrlChars) : undefined;
  let maskedUrl = location.url !== undefined ? maskStr(location.url, DEFAULT_OBSERVATION_LIMITS.maxUrlChars) : undefined;
  const slots: Slot[] = [
    { get: () => value, set: (next: string) => { value = next; }, max: DEFAULT_OBSERVATION_LIMITS.maxRunChars },
  ];
  if (maskedOrigin !== undefined) {
    slots.push({ get: () => maskedOrigin ?? "", set: (next: string) => { maskedOrigin = next; }, max: DEFAULT_OBSERVATION_LIMITS.maxUrlChars });
  }
  if (maskedUrl !== undefined) {
    slots.push({ get: () => maskedUrl ?? "", set: (next: string) => { maskedUrl = next; }, max: DEFAULT_OBSERVATION_LIMITS.maxUrlChars });
  }
  const admitted = sessions.admit(threadKey, slots);
  if ("kind" in admitted) return { ...seqField, type: raw.type, message: REDACTION_REPLACEMENT };
  return {
    ...seqField,
    type: raw.type,
    message: value,
    ...(maskedOrigin ? { origin: maskedOrigin } : {}),
    ...(maskedUrl ? { url: maskedUrl } : {}),
  };
}

/** B1b: Fast-path observe() while a JS dialog is open so renderer-blocking CDP snapshots never hang. */
export async function observeOpenDialogFastPath(input: {
  readonly ref: CdpLease["ref"];
  readonly threadKey: string;
  readonly surfaceGeneration: number;
  readonly isPopup: boolean;
  readonly fallbackUrl: string | null;
  readonly state: DesktopPreviewTabState;
  readonly dialog: DialogPayload | null;
  readonly recentAlerts?: ReadonlyArray<string>;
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
  const dialogLocation = input.dialog !== null ? sanitizeDialogOriginAndUrl(input.dialog.url, input.dialog.origin) : {};
  let draft: ObservationDraft = {
    ref: input.ref,
    surfaceGeneration: input.surfaceGeneration,
    url,
    title,
    frames: [{ frameId: "main", parentFrameId: null, url }],
    elements: [],
    ...(input.dialog !== null ? { dialog: input.dialog } : {}),
    ...(input.recentAlerts && input.recentAlerts.length > 0 ? { recentAlerts: input.recentAlerts } : {}),
  };
  if (input.isPopup) {
    draft = scrubPopupObservationDraft(draft);
  }
  const baseObservation = finalizeObservation(draft, masking, limits);
  let observation: Observation = baseObservation;
  const extraSlots: Slot[] = [];
  const locCap = Math.min(limits.maxUrlChars, limits.maxTextChars);
  if (baseObservation.dialog && locCap > 0 && (dialogLocation.origin !== undefined || dialogLocation.url !== undefined)) {
    const obsMasking = masking as ObservationMasking;
    const maskLoc = (text: string): string => obsMasking.redactText(obsMasking.maskDynamic(text)).slice(0, locCap);
    const maskedOrigin = dialogLocation.origin !== undefined ? maskLoc(dialogLocation.origin) : "";
    const maskedUrl = dialogLocation.url !== undefined ? maskLoc(dialogLocation.url) : "";
    if (maskedOrigin.length > 0 || maskedUrl.length > 0) {
      const enrichedDialog: { seq?: number; type: DialogPayload["type"]; message: string; origin?: string; url?: string } = {
        ...baseObservation.dialog,
        ...(maskedOrigin.length > 0 ? { origin: maskedOrigin } : {}),
        ...(maskedUrl.length > 0 ? { url: maskedUrl } : {}),
      };
      if (enrichedDialog.origin !== undefined) {
        extraSlots.push({ get: () => enrichedDialog.origin ?? "", set: (next: string) => { enrichedDialog.origin = next; }, max: locCap });
      }
      if (enrichedDialog.url !== undefined) {
        extraSlots.push({ get: () => enrichedDialog.url ?? "", set: (next: string) => { enrichedDialog.url = next; }, max: locCap });
      }
      observation = { ...baseObservation, dialog: enrichedDialog };
    }
  }
  const delivery = input.sessions.admit(input.threadKey, [...observationSlots(observation), ...extraSlots]);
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
  readonly dispatchSyntheticHtml5Drag?: (
    from: { readonly x: number; readonly y: number },
    to: { readonly x: number; readonly y: number },
    fallbackText: string,
    requestId: string,
  ) => Promise<{ readonly result: { readonly dropped?: boolean }; readonly receipt?: AutomationReceipt } | AutomationRefusal>;
};

const MAX_SYNTHETIC_DRAG_TEXT_CHARS = 256;

/**
 * Builds a single self-contained page script that synthesizes HTML5 dragstart -> dragenter ->
 * dragover -> drop -> dragend with a bounded text-only DataTransfer (no files, no text/uri-list,
 * no .value/.innerHTML reads, and self-node + descendant sensitive-field blanking).
 */
export function buildSyntheticHtml5DragExpression(
  from: { readonly x: number; readonly y: number },
  to: { readonly x: number; readonly y: number },
  fallbackText: string,
): string {
  const payload = JSON.stringify({
    fx: Math.round(from.x),
    fy: Math.round(from.y),
    tx: Math.round(to.x),
    ty: Math.round(to.y),
    text: fallbackText.slice(0, MAX_SYNTHETIC_DRAG_TEXT_CHARS),
  });
  return `(function(cfg){
    var deep = function(x, y){
      var el = document.elementFromPoint(x, y);
      for (var d = 0; el && el.shadowRoot && d < 32; d++) {
        var inner = el.shadowRoot.elementFromPoint(x, y);
        if (!inner || inner === el) break;
        el = inner;
      }
      return el;
    };
    var draggableFrom = function(n){
      for (var s = 0; n && s < 512; s++) {
        if (n.nodeType === 1 && typeof n.getAttribute === "function" && String(n.getAttribute("draggable") || "").toLowerCase() === "true") return n;
        n = n.nodeType === 11 ? n.host : n.parentNode;
      }
      return null;
    };
    var elFrom = deep(cfg.fx, cfg.fy);
    var src = draggableFrom(elFrom) || elFrom;
    var dst = deep(cfg.tx, cfg.ty);
    if (!src || !dst) return { ok: false };
    var sel = 'input[type="password"],input[autocomplete*="password"],input[autocomplete*="cc-"]';
    var isSensitive = function(n){ return !!(n && ((n.matches && n.matches(sel)) || (n.querySelector && n.querySelector(sel)))); };
    var safeText = isSensitive(src) ? "" : String(cfg.text || "").slice(0, 256);
    var store = Object.create(null);
    var types = [];
    var put = function(k, v){
      var key = String(k || "").trim().toLowerCase();
      if (!key || key === "files" || key === "text/uri-list") return;
      if (key === "text") key = "text/plain";
      if (!Object.prototype.hasOwnProperty.call(store, key)) {
        if (types.length >= 16) return;
        types.push(key);
      }
      store[key] = String(v == null ? "" : v).slice(0, 4096);
    };
    if (safeText) put("text/plain", safeText);
    var emptyFiles = Object.freeze([]);
    var dt = {
      dropEffect: "move",
      effectAllowed: "all",
      files: emptyFiles,
      items: emptyFiles,
      get types(){ return types.slice(); },
      setData: function(format, data){ put(format, data); },
      getData: function(format){
        var key = String(format || "").trim().toLowerCase();
        if (key === "text") key = "text/plain";
        if (key === "files" || key === "text/uri-list") return "";
        return Object.prototype.hasOwnProperty.call(store, key) ? store[key] : "";
      },
      clearData: function(format){
        if (format === undefined) { store = Object.create(null); types = []; return; }
        var key = String(format || "").trim().toLowerCase();
        if (key === "text") key = "text/plain";
        if (Object.prototype.hasOwnProperty.call(store, key)) {
          delete store[key];
          types = types.filter(function(t){ return t !== key; });
        }
      },
      setDragImage: function(){}
    };
    var mk = function(type, x, y, cancelable){
      var ev;
      try {
        ev = new DragEvent(type, { bubbles: true, cancelable: cancelable, composed: true, clientX: x, clientY: y });
      } catch (_) {
        ev = new Event(type, { bubbles: true, cancelable: cancelable, composed: true });
      }
      try { Object.defineProperty(ev, "dataTransfer", { value: dt, configurable: true }); } catch (_) {}
      return ev;
    };
    var startEv = mk("dragstart", cfg.fx, cfg.fy, true);
    var proceed = src.dispatchEvent(startEv);
    if (!proceed) return { ok: true, canceled: true };
    dst.dispatchEvent(mk("dragenter", cfg.tx, cfg.ty, true));
    dst.dispatchEvent(mk("dragover", cfg.tx, cfg.ty, true));
    dst.dispatchEvent(mk("drop", cfg.tx, cfg.ty, true));
    src.dispatchEvent(mk("dragend", cfg.tx, cfg.ty, false));
    return { ok: true };
  })(${payload})`;
}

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
      dispatchSyntheticHtml5Drag: async (from, to, fallbackText, requestId) => {
        const admitParams = { type: "drop", x: to.x, y: to.y, data: { items: [], dragOperationsMask: 1 } };
        const refused = input.admit(admitParams, requestId);
        if (refused) return refused;
        const reservation = input.reserve(
          requestId,
          `cdp|${input.ref.tabId}|html5SyntheticDrag|${Math.round(from.x)},${Math.round(from.y)}->${Math.round(to.x)},${Math.round(to.y)}`,
        );
        if (reservation.kind !== "new") {
          return reservation.kind === "refused" ? reservation.receipt : { result: {}, receipt: reservation.receipt };
        }
        const blocked = input.checkMutationAllowed();
        if (blocked) return input.settle(requestId, blocked) as AutomationRefusal;
        const expression = buildSyntheticHtml5DragExpression(from, to, fallbackText);
        try {
          const send = () =>
            input.session.send("Runtime.evaluate", {
              expression,
              awaitPromise: false,
              returnByValue: true,
              silent: true,
              userGesture: true,
            });
          const evaluated = (await (input.withPointerInjection ? input.withPointerInjection(send) : send())) as { readonly result?: { readonly value?: unknown } } | undefined;
          const value = evaluated?.result?.value;
          // { ok: false }: the page found no draggable source or no drop target at those points, so no drag event ran.
          const dropped = !(typeof value === "object" && value !== null && (value as { readonly ok?: unknown }).ok === false);
          return {
            result: { dropped },
            receipt: input.settle(requestId, { kind: "dispatched", requestId, ref: input.ref, at: input.now() }),
          };
        } catch {
          input.latchUnknown(requestId);
          return {
            result: {},
            receipt: input.settle(requestId, {
              kind: "unknown",
              requestId,
              ref: input.ref,
              at: input.now(),
              reason: "lost_channel",
            }),
          };
        }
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
 * The leases that want focus emulation on a tab, across every automation port on the tab's debugger. A lease joins
 * right before it sends the enable and leaves when it gives up or ends; the one that leaves the set empty sends the
 * disable. The debugger runs commands in the order they were sent, so the last command it applies is an enable while
 * any lease wants emulation and a disable once none does, whichever enables land late or fail.
 */
export interface FocusEmulationClaim {
  readonly acquire: () => void;
  /** Leaves the set; true when this claim was held and no other lease still wants emulation on the tab. */
  readonly release: () => boolean;
}

const focusEmulationWanted = new Map<string, Set<symbol>>();

export const focusEmulationClaim = (tabId: string): FocusEmulationClaim => {
  const token = Symbol("focus-emulation");
  let held = false;
  return {
    acquire: () => {
      held = true;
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

/** Test seam: how many leases want focus emulation on the tab. */
export const focusEmulationClaimCount = (tabId: string): number => focusEmulationWanted.get(tabId)?.size ?? 0;

/** A lease stops wanting focus emulation; the last one out turns it off. Without a claim, it always turns it off. */
export function releaseLeaseFocusEmulation(session: Pick<AutomationCdpSession, "send">, claim?: FocusEmulationClaim): void {
  if (claim !== undefined && !claim.release()) return;
  void session.send("Emulation.setFocusEmulationEnabled", { enabled: false }).catch(() => undefined);
}

/**
 * BD-207: awaits focus emulation before returning a CDP lease, rolling back cleanly if the lease ended mid-await.
 * A confirm()/prompt() paused in the page blocks the renderer, and Emulation commands do not answer until it is
 * closed, so the lease must not wait on them: emulation is skipped while a dialog is open, given up when one opens
 * mid-flight, and bounded by a timeout. A lease that does not end up holding emulation leaves its claim at once
 * (releaseLeaseFocusEmulation), so an enable that lands later is followed by the disable already queued after it.
 */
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
