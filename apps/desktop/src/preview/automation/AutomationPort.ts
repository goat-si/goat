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
// 3. fillSecret's value is a call argument: origin and field are re-checked right before filling; afterwards it lives
//    only in the tab's in-memory secret memory (createTabSecretMemory) so a later echo is still masked, until the tab
//    closes; it is never persisted, logged, emitted in an event or returned (receipts carry no value).
// 4. State events carry generation, surfaceGeneration (new document or guest), controller and navStatus, with a reset
//    reason so P3-S can invalidate refs; observation numbering and ref(n) stay P3-S's.
// 5. Every effecting call returns a receipt that tells refused (nothing sent) from dispatched or unknown, and
//    receipt(requestId) answers again after a lost channel. Effecting CDP methods (EFFECTING_CDP_METHODS: input,
//    reload, history, dialogs, scroll) need a requestId on the lease and get a receipt in the same ledger.
//
// Delta after review FAIL on 937f254 (pool lane-cc-01): protected numbers masked in typed values and digit runs;
// data URLs refused anywhere in a string; short known values masked anywhere (pageSecrets change); a sensitive node
// keeps only protocol metadata; the tab's secret memory keeps earlier field values, filled values and rotated cookie
// values for the tab's life; effecting lease calls carry request ids and receipts.
//
// Delta after review FAIL on 9696e78 (round 2): secret memory never evicts (full -> lease output refused); every node
// is classified (contenteditable / CSS-masked included) and a sensitive node keeps only allowlisted attributes by
// their original names; sensitivity spreads to descendants listed separately (flat AX) and unresolved ancestry fails
// closed; URL- and form-encoded secret forms; complete numeric tokens (decimal, exponent); lease calls need
// controller "agent"; the ledger reserves atomically, binds an id to its operation, settles once and never lets an
// evicted id dispatch again (request ids are "<client>:<seq>").
//
// Delta after P3-S review of 053e86579c:
// - Dynamic masking (blocker 1): every outgoing string first goes through maskDynamic, built by the implementation
//   with v1's pageSecrets (./pageSecrets.ts) from the values the page currently holds in sensitive fields and the
//   tab's cookie values (v1 redactEvaluation, ServerBrowserPage.ts:999-1011), then through P3-V's redactText. Those
//   values never leave P3-B.
// - Receipts (blocker 2): receipt(requestId) never answers null; a requestId it does not hold (never seen, or
//   evicted) answers { kind: "unknown", reason: "not_in_ledger" }, which is never proof that nothing was sent. An
//   openAgentTab requestId is kept for the life of its tab and replays the same tab, so a lost open response
//   cannot open a duplicate.
// - Evaluate: not in this contract. Runtime.evaluate / callFunctionOn / getProperties stay off the lease; a separate
//   evaluate port (throwOnSideEffect + returnByValue, deadline, pre/post dynamic masking, caps, no cookie/storage
//   access, fail closed where throwOnSideEffect is unsupported) is a later slice. Until then P3-S answers
//   "unsupported" with a next step.
// - Hand-off: Take over / Return are the person's actions in the Browser tab (UI-owned, not on this port). The port
//   reports them as state events (reset taken_over / returned) and refuses agent calls with user_in_control while the
//   person has control. An agent asks for a person with requestHandoff, which opens the needs-you dock ask
//   (structure/70) and returns a receipt; the outcome arrives as state events.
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
  | "request_id_required"
  | "request_id_reused"
  | "not_in_control"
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
  | {
      readonly kind: "unknown";
      readonly requestId: string;
      /** Absent when the ledger does not hold the request (reason "not_in_ledger"). */
      readonly ref?: AgentTabRef;
      readonly at?: number;
      readonly reason: "lost_channel" | "not_in_ledger";
    };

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
  /**
   * Allowed methods only; the result passed guardCdpPayload. An effecting method (EFFECTING_CDP_METHODS) needs a
   * requestId and answers with its receipt; a read needs none. A repeated requestId answers the ledger's receipt
   * without sending again.
   */
  send(
    method: string,
    params?: Record<string, unknown>,
    requestId?: string,
  ): Promise<{ readonly result: unknown; readonly receipt?: AutomationReceipt } | AutomationRefusal>;
  end(): void;
}

export interface CaptureResult {
  readonly receipt: AutomationReceipt;
  /** Present only when dispatched: the redacted PNG artifact (desktop artifacts dir). */
  readonly artifact?: { readonly path: string; readonly mimeType: "image/png"; readonly sizeBytes: number };
}

export interface AutomationPort {
  readonly version: typeof AUTOMATION_PORT_VERSION;
  /** Idempotent per requestId: a repeat (after a lost response) answers the same tab while it lives. */
  openAgentTab(input: { readonly requestId: string; readonly threadId: string; readonly url: string }): Promise<AgentTabRef | AutomationRefusal>;
  closeAgentTab(requestId: string, ref: AgentTabRef): Promise<AutomationReceipt>;
  navigate(requestId: string, ref: AgentTabRef, url: string): Promise<AutomationReceipt>;
  cdp(ref: AgentTabRef): Promise<CdpLease | AutomationRefusal>;
  capture(requestId: string, ref: AgentTabRef): Promise<CaptureResult>;
  /** The value stays only in the tab's in-memory secret memory (masking) until the tab closes; never persisted, logged, emitted or returned. */
  fillSecret(
    requestId: string,
    ref: AgentTabRef,
    target: { readonly origin: string; readonly backendNodeId: number },
    value: string,
  ): Promise<AutomationReceipt>;
  /** Asks the person to take the tab (sign-in, a decision): a needs-you dock ask; the result arrives as state events. */
  requestHandoff(requestId: string, ref: AgentTabRef, ask: { readonly reason: string }): Promise<AutomationReceipt>;
  /** The receipt the ledger holds, else { kind: "unknown", reason: "not_in_ledger" } (never proof of nothing sent). */
  receipt(requestId: string): AutomationReceipt;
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

/** Lease methods with an effect on the page: they need a requestId and get a receipt (review FAIL on 937f254, P1-6). */
export const EFFECTING_CDP_METHODS: ReadonlySet<string> = new Set([
  "DOM.scrollIntoViewIfNeeded",
  "Input.dispatchDragEvent",
  "Input.dispatchKeyEvent",
  "Input.dispatchMouseEvent",
  "Input.dispatchTouchEvent",
  "Input.insertText",
  "Page.handleJavaScriptDialog",
  "Page.navigateToHistoryEntry",
  "Page.reload",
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
  readonly requestId?: string;
}): AutomationRefusal | null {
  const { ref, current } = input;
  if (current === null) return refusal("tab_closed", `Tab ${ref.tabId} is closed.`);
  if (current.threadId !== ref.threadId) return refusal("not_owner", `Tab ${ref.tabId} belongs to another thread.`);
  if (current.generation !== ref.generation) return refusal("stale_generation", `Tab ${ref.tabId} is at generation ${current.generation}, not ${ref.generation}.`);
  if (current.devtoolsOpen) return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (!input.leaseLive) return refusal("lease_lost", "The CDP lease has ended.");
  if (current.controller === "human") return refusal("user_in_control", "The person has control of this tab.");
  if (current.controller !== "agent") return refusal("not_in_control", `Tab ${ref.tabId} is not under agent control.`);
  if (input.method !== undefined && !CDP_ALLOWED_METHODS.has(input.method))
    return refusal("method_not_allowed", `${input.method} is not available on an automation lease.`);
  if (input.method !== undefined && EFFECTING_CDP_METHODS.has(input.method) && !input.requestId)
    return refusal("request_id_required", `${input.method} changes the page and needs a requestId for its receipt.`);
  return null;
}

// An image or video data URL anywhere in a string (a CSS background, a thumbnail field) is pixel readback.
const PIXEL_DATA_URL = /data:(?:image|video)\//i;
/**
 * The only keys of a sensitive node that leave the port as they are (walked like everything else): protocol identity
 * and structure, never content. Every other key of a sensitive node (value, nodeValue, children, name, description,
 * properties, ...) is replaced: its strings and objects by the marker, its arrays by [] (review FAIL on 937f254, P1-4).
 */
const SENSITIVE_NODE_SAFE_KEYS: ReadonlySet<string> = new Set([
  "backendDOMNodeId",
  "backendNodeId",
  "childNodeCount",
  "frameId",
  "ignored",
  "localName",
  "nodeId",
  "nodeName",
  "nodeType",
  "parentId",
  "role",
]);
/**
 * Attributes of a sensitive node whose values leave the port (walked); every other attribute value is replaced.
 * Names are compared as the page wrote them, before any masking (round 2 P1-2: value, title, data-* kept old values).
 */
const SENSITIVE_NODE_SAFE_ATTRIBUTES: ReadonlySet<string> = new Set(["autocomplete", "id", "inputmode", "name", "role", "type"]);

/** A DOM node (DOM.getDocument / describeNode shape) or an AX node (nodeId + backendDOMNodeId / childIds). */
export type FieldLikeNode = Readonly<Record<string, unknown>>;

/** Every node is classified, not only form fields: contenteditable and CSS-masked elements too (round 2 P1-2). */
const isNodeLike = (value: Readonly<Record<string, unknown>>): boolean =>
  typeof value["backendDOMNodeId"] === "number" ||
  typeof value["backendNodeId"] === "number" ||
  typeof value["nodeName"] === "string" ||
  (typeof value["nodeId"] === "string" && Array.isArray(value["childIds"]));

/**
 * Flat AX lists (getFullAXTree / getPartialAXTree / queryAXTree: `nodes` with nodeId, parentId, childIds): the ids
 * of nodes below a sensitive node, and of nodes whose parent is not in the list and that the implementation cannot
 * place (no backendDOMNodeId): both are treated as sensitive (round 2 P1-3, fail closed).
 */
function sensitiveAxIds(nodes: ReadonlyArray<unknown>, isSensitive: (node: FieldLikeNode) => boolean): ReadonlySet<string> {
  const byId = new Map<string, Record<string, unknown>>();
  for (const node of nodes)
    if (node !== null && typeof node === "object" && typeof (node as Record<string, unknown>)["nodeId"] === "string")
      byId.set((node as Record<string, unknown>)["nodeId"] as string, node as Record<string, unknown>);
  const out = new Set<string>();
  const queue: string[] = [];
  for (const [id, node] of byId) {
    const parentId = node["parentId"];
    const unplaced = typeof parentId === "string" && !byId.has(parentId) && typeof node["backendDOMNodeId"] !== "number";
    if (unplaced || isSensitive(node)) {
      out.add(id);
      queue.push(id);
    }
  }
  const children = new Map<string, string[]>();
  for (const [id, node] of byId) {
    const kids = Array.isArray(node["childIds"]) ? (node["childIds"] as unknown[]).filter((kid): kid is string => typeof kid === "string") : [];
    children.set(id, [...(children.get(id) ?? []), ...kids]);
    const parentId = node["parentId"];
    if (typeof parentId === "string") children.set(parentId, [...(children.get(parentId) ?? []), id]);
  }
  while (queue.length > 0) {
    const id = queue.shift() as string;
    for (const kid of children.get(id) ?? []) if (!out.has(kid)) { out.add(kid); queue.push(kid); }
  }
  return out;
}

/**
 * What a CDP result or event may carry out of the port (fail closed):
 * - every string: the page's known secrets masked wherever they stand (maskDynamic: current and earlier sensitive
 *   field values, filled secrets, cookie values incl. rotated ones, short values included), digit runs equal to a
 *   protected number masked, then P3-V redactText;
 * - a number or bigint inside a typed value object (a remote object or AX value, `{ type, value }`) equal to a
 *   protected number (the Number() of a masked field's digits: an OTP, a card number; leading zeros included) is
 *   masked (P1-1);
 * - a node the implementation marks sensitive keeps only SENSITIVE_NODE_SAFE_KEYS; its "value" attribute pair is
 *   masked and every other key replaced (P1-4: textarea text children, AX descendants, old values);
 * - an image or video data URL anywhere refuses the whole payload as pixel readback (P1-2).
 */
export function guardCdpPayload(
  payload: unknown,
  rules: {
    /** pageSecrets.maskSecrets(dottedPattern(knownFieldValues), cookies), built per call from the tab's secret memory. */
    readonly maskDynamic: (text: string) => string;
    readonly redactText: (text: string) => string;
    /**
     * True for a node that holds or shows a secret: isSensitiveField on its DOM attributes, an element shown masked by
     * CSS (-webkit-text-security) or a contenteditable inside one, or any node whose DOM ancestor is sensitive (the
     * implementation resolves AX nodes through backendDOMNodeId). Called for every node in the payload.
     */
    readonly isSensitiveNode: (node: FieldLikeNode) => boolean;
    /** pageSecrets.protectedNumbers(knownFieldValues). */
    readonly protectedNumbers: ReadonlySet<number>;
    readonly replacement: string;
  },
): { readonly ok: true; readonly payload: unknown } | { readonly ok: false; readonly refusal: AutomationRefusal } {
  let readback = false;
  // Complete numeric tokens, decimals and exponents included (round 2 P1-4: "1e+21" kept a protected number).
  const maskNumbersInText = (text: string) =>
    rules.protectedNumbers.size === 0
      ? text
      : text.replace(/\d+(?:\.\d+)?(?:e[+-]?\d+)?/gi, (token) => (rules.protectedNumbers.has(Number(token)) ? rules.replacement : token));
  const text = (value: string) => {
    if (PIXEL_DATA_URL.test(value)) readback = true;
    return rules.redactText(maskNumbersInText(rules.maskDynamic(value)));
  };
  let axSensitive: ReadonlySet<string> = new Set();
  const walk = (value: unknown, typedParent = false, inherited = false): unknown => {
    if (typeof value === "string") return text(value);
    if ((typeof value === "number" || typeof value === "bigint") && typedParent && rules.protectedNumbers.has(Number(value)))
      return rules.replacement;
    if (Array.isArray(value)) return value.map((each) => walk(each, false, inherited));
    if (value === null || typeof value !== "object") return value;
    const node = value as Record<string, unknown>;
    if (Array.isArray(node["nodes"])) axSensitive = new Set([...axSensitive, ...sensitiveAxIds(node["nodes"] as unknown[], rules.isSensitiveNode)]);
    const typed = typeof node["type"] === "string";
    const nodeLike = isNodeLike(node);
    const sensitive =
      nodeLike &&
      (inherited || rules.isSensitiveNode(node) || (typeof node["nodeId"] === "string" && axSensitive.has(node["nodeId"])));
    return Object.fromEntries(
      Object.entries(node).map(([key, entry]) => {
        if (!sensitive) return [key, walk(entry, typed, inherited)];
        if (key === "attributes" && Array.isArray(entry)) {
          // Names as the page wrote them decide; only allowlisted attribute values leave, walked.
          const attrs: unknown[] = [];
          for (let i = 0; i + 1 < entry.length; i += 2) {
            const name = entry[i];
            const safe = typeof name === "string" && SENSITIVE_NODE_SAFE_ATTRIBUTES.has(name.toLowerCase());
            attrs.push(walk(name), safe ? walk(entry[i + 1]) : rules.replacement);
          }
          return [key, attrs];
        }
        if (SENSITIVE_NODE_SAFE_KEYS.has(key)) return [key, walk(entry, typed, true)];
        return [key, Array.isArray(entry) ? [] : rules.replacement];
      }),
    );
  };
  const guarded = walk(payload);
  return readback
    ? { ok: false, refusal: refusal("pixel_readback", "Pixels leave the browser only through capture().") }
    : { ok: true, payload: guarded };
}

/**
 * The secret values a tab has shown or been given, kept in memory for the life of the tab so an earlier value echoed
 * later is still masked (P1-5): sensitive field values the port observed (current and previous), values filled with
 * fillSecret, cookie values before and after rotation. It never evicts (round 2 P1-1): at capacity add() answers
 * false and `full` turns true, and the port then refuses every lease result and event for that tab with
 * redaction_refused until the tab closes (fail closed). Never persisted, logged, emitted or returned; cleared when
 * the tab closes and on dispose.
 * P3-B-internal (agreed with P3-S on 947c3b2): values() feeds only maskDynamic/protectedNumbers inside the port; it
 * never crosses AutomationPort, logs, events, debug serialization or receipts.
 * Residual: JavaScript strings cannot be zeroized; clear() drops the references, and the engine frees the memory
 * when it collects them. No claim is made that the bytes are wiped.
 */
export function createTabSecretMemory(limit = 512) {
  const values = new Set<string>();
  let full = false;
  return {
    /** false when the memory is full: the value is NOT remembered and the tab's lease output must be refused. */
    add(value: string): boolean {
      if (value === "" || values.has(value)) return true;
      if (values.size >= limit) {
        full = true;
        return false;
      }
      values.add(value);
      return true;
    },
    values(): ReadonlyArray<string> {
      return [...values];
    },
    clear(): void {
      values.clear();
      full = false;
    },
    get size(): number {
      return values.size;
    },
    get full(): boolean {
      return full;
    },
  };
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

/** A request id: "<client>:<seq>", seq a non-negative integer that grows per client (P3-S: hostGeneration + counter). */
export const REQUEST_ID_PATTERN = /^([^:\s]{1,128}):(\d{1,15})$/;

/** What reserve() decided: only "new" may dispatch; everything else sends nothing. */
export type Reservation =
  | { readonly kind: "new" }
  | { readonly kind: "replay"; readonly receipt: AutomationReceipt }
  | { readonly kind: "refused"; readonly receipt: AutomationRefusal };

/**
 * Receipts by requestId (round 2 P1-6). A call first reserve()s its id with a fingerprint of the operation (method and
 * arguments, never a secret value): the reservation is atomic (synchronous: two reserves of one id cannot both win),
 * a reused id with another fingerprint is refused (request_id_reused), an id in flight or already answered replays
 * (unknown or its receipt) without dispatching, and an id at or below the client's eviction high-water mark replays
 * unknown/not_in_ledger, so an evicted request can never dispatch twice. settle() is monotonic: the first receipt of
 * a reservation is final. In-flight reservations are never evicted. openAgentTab ids are kept for the life of their
 * tab and replay the same tab.
 */
export function createReceiptLedger(limit = 1024) {
  const receipts = new Map<string, { readonly fingerprint: string; readonly receipt: AutomationReceipt }>();
  const inFlight = new Map<string, string>();
  const evictedHighWater = new Map<string, number>();
  const opens = new Map<string, AgentTabRef>();
  const parse = (requestId: string) => {
    const match = REQUEST_ID_PATTERN.exec(requestId);
    return match ? { client: match[1] as string, seq: Number(match[2]) } : null;
  };
  const unknown = (requestId: string): AutomationReceipt => ({ kind: "unknown", requestId, reason: "not_in_ledger" });
  return {
    reserve(requestId: string, fingerprint: string): Reservation {
      const id = parse(requestId);
      if (id === null)
        return { kind: "refused", receipt: refusal("request_id_required", "A request id must be <client>:<seq>.") };
      const answered = receipts.get(requestId);
      if (answered !== undefined)
        return answered.fingerprint === fingerprint
          ? { kind: "replay", receipt: answered.receipt }
          : { kind: "refused", receipt: refusal("request_id_reused", `${requestId} was used for another operation.`) };
      const flying = inFlight.get(requestId);
      if (flying !== undefined)
        return flying === fingerprint
          ? { kind: "replay", receipt: { kind: "unknown", requestId, reason: "lost_channel" } }
          : { kind: "refused", receipt: refusal("request_id_reused", `${requestId} was used for another operation.`) };
      if (id.seq <= (evictedHighWater.get(id.client) ?? -1)) return { kind: "replay", receipt: unknown(requestId) };
      inFlight.set(requestId, fingerprint);
      return { kind: "new" };
    },
    /** The first receipt of a reservation; later settles of the same id are ignored. */
    settle(requestId: string, receipt: AutomationReceipt): AutomationReceipt {
      const fingerprint = inFlight.get(requestId);
      const answered = receipts.get(requestId);
      if (answered !== undefined) return answered.receipt;
      if (fingerprint === undefined) return unknown(requestId);
      inFlight.delete(requestId);
      receipts.set(requestId, { fingerprint, receipt });
      while (receipts.size > limit) {
        const oldest = receipts.keys().next().value as string;
        receipts.delete(oldest);
        const id = parse(oldest);
        if (id) evictedHighWater.set(id.client, Math.max(evictedHighWater.get(id.client) ?? -1, id.seq));
      }
      return receipt;
    },
    get(requestId: string): AutomationReceipt {
      const answered = receipts.get(requestId);
      if (answered !== undefined) return answered.receipt;
      if (inFlight.has(requestId)) return { kind: "unknown", requestId, reason: "lost_channel" };
      return unknown(requestId);
    },
    /** The tab an earlier openAgentTab with this requestId opened, while that tab lives. */
    openFor(requestId: string): AgentTabRef | null {
      return opens.get(requestId) ?? null;
    },
    rememberOpen(requestId: string, ref: AgentTabRef): void {
      opens.set(requestId, ref);
    },
    /** The tab closed: its open request no longer replays (a new request opens a new tab). */
    forgetTab(tabId: string): void {
      for (const [requestId, ref] of opens) if (ref.tabId === tabId) opens.delete(requestId);
    },
  };
}
