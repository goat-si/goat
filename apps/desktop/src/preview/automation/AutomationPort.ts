// The desktop browser's automation port (lane P3-B; boundary agreed with P3-S, 2026-11-30). P3-S's host adapter
// (apps/desktop/src/screen/**) drives agent-owned browser tabs ONLY through this port; P3-B owns everything behind it
// (Manager, TabLife, ControlSession, Screencast). This file is the contract: types plus the small pure rules both
// sides test against. The implementation lands in a later slice after P3-S signs off.
//
// Rules (P3-S amendments 1-5):
// 1. Pixels leave only through capture(), which is the existing redacted captureScreenshot (P3-V rules). A CDP lease
//    allows only CDP_ALLOWED_METHODS / CDP_ALLOWED_EVENTS; every result and event passes guardCdpPayload (redactText on
//    every string, image/video data URLs refused as pixel readback) and every call re-checks thread, tab, generation,
//    controller and lease.
// 2. Typed refusals (AutomationRefusal); bounded per-subscriber event queues (overflow -> one "overflow" notice, then
//    the subscription ends); explicit disconnect/teardown: dispose() ends every lease and subscription of that client.
// 3. fillSecret's value is a transient argument: origin and field are re-checked right before filling; the value is
//    never stored, logged, emitted in an event or returned (receipts carry no value).
// 4. State events carry generation, surfaceGeneration (new document or guest), controller and navStatus, with a reset
//    reason so P3-S can invalidate refs; observation numbering and ref(n) stay P3-S's.
// 5. Every effecting call returns a receipt that tells refused (nothing sent) from dispatched or unknown, and
//    receipt(requestId) answers again after a lost channel.
//
// Open for P3-S sign-off: Runtime.evaluate / callFunctionOn / getProperties can read a password field's live value,
// which redactText cannot recognise (a plain "hunter2"). They are therefore NOT on the allowlist (fail closed). If
// P3-S needs evaluate (v1 tab.evaluate), the proposal is a port-side evaluate that refuses its result while any
// sensitive field (isSensitiveField) in that frame holds a non-empty value.
import type { DesktopPreviewNavStatus } from "../previewContracts.ts";

export const AUTOMATION_PORT_VERSION = 1 as const;

export interface AgentTabRef {
  readonly threadId: string;
  readonly tabId: string;
  /** Bumps when the tab is (re)created for an agent or its guest is replaced; stale refs are refused. */
  readonly generation: number;
}

export type AutomationController = "agent" | "human" | "none";

export type AutomationRefusalReason =
  | "stale_generation"
  | "user_in_control"
  | "tab_closed"
  | "devtools_open"
  | "lease_lost"
  | "not_owner"
  | "method_not_allowed"
  | "pixel_readback"
  | "origin_mismatch"
  | "field_mismatch"
  | "redaction_refused"
  | "disconnected";

export interface AutomationRefusal {
  readonly kind: "refused";
  readonly reason: AutomationRefusalReason;
  /** Always true: a refusal is decided before anything reaches the page. */
  readonly nothingSent: true;
  readonly message: string;
}

/** dispatched: the effect was handed to the page; unknown: it may or may not have reached it (lost channel, crash). */
export type AutomationReceipt =
  | AutomationRefusal
  | { readonly kind: "dispatched"; readonly requestId: string; readonly ref: AgentTabRef; readonly at: number }
  | { readonly kind: "unknown"; readonly requestId: string; readonly ref: AgentTabRef; readonly at: number };

export type SurfaceResetReason = "opened" | "navigated" | "guest_replaced" | "taken_over" | "returned" | "closed";

export type AutomationEvent =
  | {
      readonly kind: "state";
      readonly ref: AgentTabRef;
      readonly surfaceGeneration: number;
      readonly controller: AutomationController;
      readonly navStatus: DesktopPreviewNavStatus;
      readonly reset?: SurfaceResetReason;
    }
  | { readonly kind: "cdp"; readonly ref: AgentTabRef; readonly leaseId: string; readonly method: string; readonly params: unknown }
  | { readonly kind: "lease_lost"; readonly ref: AgentTabRef; readonly leaseId: string; readonly reason: AutomationRefusalReason }
  | { readonly kind: "overflow"; readonly dropped: number };

export interface CdpLease {
  readonly leaseId: string;
  readonly ref: AgentTabRef;
  /** Allowed methods only; the result passed guardCdpPayload. */
  send(method: string, params?: Record<string, unknown>): Promise<{ readonly result: unknown } | AutomationRefusal>;
  end(): void;
}

export interface CaptureResult {
  readonly receipt: AutomationReceipt;
  /** Present only when dispatched: the redacted PNG artifact (desktop artifacts dir). */
  readonly artifact?: { readonly path: string; readonly mimeType: "image/png"; readonly sizeBytes: number };
}

export interface AutomationPort {
  readonly version: typeof AUTOMATION_PORT_VERSION;
  openAgentTab(input: { readonly requestId: string; readonly threadId: string; readonly url: string }): Promise<AgentTabRef | AutomationRefusal>;
  closeAgentTab(requestId: string, ref: AgentTabRef): Promise<AutomationReceipt>;
  navigate(requestId: string, ref: AgentTabRef, url: string): Promise<AutomationReceipt>;
  cdp(ref: AgentTabRef): Promise<CdpLease | AutomationRefusal>;
  capture(requestId: string, ref: AgentTabRef): Promise<CaptureResult>;
  /** The value is transient: never stored, logged, emitted or returned. */
  fillSecret(
    requestId: string,
    ref: AgentTabRef,
    target: { readonly origin: string; readonly backendNodeId: number },
    value: string,
  ): Promise<AutomationReceipt>;
  /** The last receipt for requestId, or null when the port never saw it (then nothing was sent). */
  receipt(requestId: string): AutomationReceipt | null;
  subscribe(listener: (event: AutomationEvent) => void, options?: { readonly maxQueued?: number }): () => void;
  /** Ends every lease and subscription of this client; later calls refuse with "disconnected". */
  dispose(): void;
}

/** Observation, input and navigation only (P3-S amendment 1). Pixel capture, screencast, PDF and debugger control are absent. */
export const CDP_ALLOWED_METHODS: ReadonlySet<string> = new Set([
  "Accessibility.getFullAXTree",
  "Accessibility.getPartialAXTree",
  "Accessibility.queryAXTree",
  "DOM.describeNode",
  "DOM.getBoxModel",
  "DOM.getContentQuads",
  "DOM.getDocument",
  "DOM.querySelector",
  "DOM.querySelectorAll",
  "DOM.resolveNode",
  "DOM.scrollIntoViewIfNeeded",
  "Input.dispatchDragEvent",
  "Input.dispatchKeyEvent",
  "Input.dispatchMouseEvent",
  "Input.dispatchTouchEvent",
  "Input.insertText",
  "Page.getFrameTree",
  "Page.getLayoutMetrics",
  "Page.getNavigationHistory",
  "Page.handleJavaScriptDialog",
  "Page.navigateToHistoryEntry",
  "Page.reload",
]);

export const CDP_ALLOWED_EVENTS: ReadonlySet<string> = new Set([
  "DOM.documentUpdated",
  "Page.frameNavigated",
  "Page.javascriptDialogClosed",
  "Page.javascriptDialogOpening",
  "Page.lifecycleEvent",
  "Page.loadEventFired",
  "Runtime.consoleAPICalled",
  "Runtime.exceptionThrown",
]);

export const refusal = (reason: AutomationRefusalReason, message: string): AutomationRefusal => ({
  kind: "refused",
  reason,
  nothingSent: true,
  message,
});

/** The per-call checks every lease call and event repeats (amendment 1). */
export function checkLeaseCall(input: {
  readonly ref: AgentTabRef;
  readonly current: { readonly threadId: string; readonly generation: number; readonly controller: AutomationController; readonly devtoolsOpen: boolean } | null;
  readonly leaseLive: boolean;
  readonly method?: string;
}): AutomationRefusal | null {
  const { ref, current } = input;
  if (current === null) return refusal("tab_closed", `Tab ${ref.tabId} is closed.`);
  if (current.threadId !== ref.threadId) return refusal("not_owner", `Tab ${ref.tabId} belongs to another thread.`);
  if (current.generation !== ref.generation) return refusal("stale_generation", `Tab ${ref.tabId} is at generation ${current.generation}, not ${ref.generation}.`);
  if (current.devtoolsOpen) return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (!input.leaseLive) return refusal("lease_lost", "The CDP lease has ended.");
  if (current.controller === "human") return refusal("user_in_control", "The person has control of this tab.");
  if (input.method !== undefined && !CDP_ALLOWED_METHODS.has(input.method))
    return refusal("method_not_allowed", `${input.method} is not available on an automation lease.`);
  return null;
}

const PIXEL_DATA_URL = /^data:(?:image|video)\//i;
const FIELD_NODE_NAMES: ReadonlySet<string> = new Set(["INPUT", "TEXTAREA", "SELECT"]);

/** A DOM node (DOM.getDocument / describeNode shape) or an AX node (backendDOMNodeId) that may carry a field value. */
export type FieldLikeNode = Readonly<Record<string, unknown>>;

const isFieldLike = (value: Readonly<Record<string, unknown>>): boolean =>
  typeof value["backendDOMNodeId"] === "number" ||
  (typeof value["nodeName"] === "string" && FIELD_NODE_NAMES.has(value["nodeName"].toUpperCase()));

/**
 * What a CDP result or event may carry out of the port: every string through redactText; the value of a field the
 * implementation's isSensitiveNode marks (it decides with @goat2/secret-redaction isSensitiveField from the node's
 * DOM attributes) replaced by the redaction marker: the "value" attribute pair of a DOM node, and value / nodeValue
 * of the node object; an image or video data URL anywhere refuses the whole payload as pixel readback.
 */
export function guardCdpPayload(
  payload: unknown,
  rules: {
    readonly redactText: (text: string) => string;
    readonly isSensitiveNode: (node: FieldLikeNode) => boolean;
    readonly replacement: string;
  },
): { readonly ok: true; readonly payload: unknown } | { readonly ok: false; readonly refusal: AutomationRefusal } {
  let readback = false;
  const walk = (value: unknown): unknown => {
    if (typeof value === "string") {
      if (PIXEL_DATA_URL.test(value.trimStart())) readback = true;
      return rules.redactText(value);
    }
    if (Array.isArray(value)) return value.map(walk);
    if (value !== null && typeof value === "object") {
      const node = value as Record<string, unknown>;
      const sensitive = isFieldLike(node) && rules.isSensitiveNode(node);
      return Object.fromEntries(
        Object.entries(node).map(([key, entry]) => {
          if (sensitive && key === "attributes" && Array.isArray(entry)) {
            const attrs = [...entry];
            for (let i = 0; i + 1 < attrs.length; i += 2) if (attrs[i] === "value") attrs[i + 1] = rules.replacement;
            return [key, walk(attrs)];
          }
          if (sensitive && (key === "value" || key === "nodeValue")) {
            // AX values are { type, value } objects; DOM nodeValue is a string.
            if (entry !== null && typeof entry === "object" && "value" in entry)
              return [key, { ...(entry as Record<string, unknown>), value: rules.replacement }];
            return [key, rules.replacement];
          }
          return [key, walk(entry)];
        }),
      );
    }
    return value;
  };
  const guarded = walk(payload);
  return readback
    ? { ok: false, refusal: refusal("pixel_readback", "Pixels leave the browser only through capture().") }
    : { ok: true, payload: guarded };
}

/** A subscriber's bounded queue: past maxQueued, one overflow notice is delivered and the subscription ends. */
export function createBoundedQueue(maxQueued: number, deliver: (event: AutomationEvent) => void, end: () => void) {
  const queue: AutomationEvent[] = [];
  let dropped = 0;
  let ended = false;
  return {
    push(event: AutomationEvent): void {
      if (ended) return;
      if (queue.length >= maxQueued) {
        dropped += 1;
        ended = true;
        queue.length = 0;
        deliver({ kind: "overflow", dropped });
        end();
        return;
      }
      queue.push(event);
    },
    drain(): void {
      while (!ended && queue.length > 0) deliver(queue.shift() as AutomationEvent);
    },
    get size(): number {
      return queue.length;
    },
    get ended(): boolean {
      return ended;
    },
  };
}

/** Receipts by requestId, kept for the host to ask again after a lost channel (amendment 5). Values never enter. */
export function createReceiptLedger(limit = 1024) {
  const receipts = new Map<string, AutomationReceipt>();
  return {
    record(requestId: string, receipt: AutomationReceipt): AutomationReceipt {
      receipts.delete(requestId);
      receipts.set(requestId, receipt);
      while (receipts.size > limit) receipts.delete(receipts.keys().next().value as string);
      return receipt;
    },
    get(requestId: string): AutomationReceipt | null {
      return receipts.get(requestId) ?? null;
    },
  };
}

