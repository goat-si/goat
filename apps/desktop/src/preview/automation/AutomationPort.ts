// Automation port contract: types, closed CDP allowlists/schemas, and receipt ledger.
// CDP leases expose only geometry reads and input/dialog effects with schema-projected results;
// page content flows through observe()/logs() and pixels through redacted capture().
import type { ClickTargetState } from "./ClickTargetProbe.ts";
import type { AutomationInspectPort } from "./AutomationInspectActions.ts";
import type { ActionProbeOptions, ActionProbeResult, AutomationWitnessPort } from "./AutomationWitnessActions.ts";
import type { DesktopPreviewNavStatus } from "../previewContracts.ts";
import { isRendererGone } from "../RendererCrashRecovery.ts";
import type { Delivery } from "./DeliverySession.ts";
import type { Logs, Observation, ObservationLimits } from "./Observation.ts";
import type { EvaluateTruncation } from "./AutomationEvaluateResult.ts";

export const AUTOMATION_PORT_VERSION = 1 as const;

/** Content-free navigation state: URL and title come only through observe(). */
export interface AutomationNavState {
  readonly phase: "idle" | "loading" | "loaded" | "failed";
  /** Chromium net error code when failed; omits page error description. */
  readonly errorCode?: number;
  readonly canGoBack: boolean;
  readonly canGoForward: boolean;
}

export function toAutomationNavState(
  status: DesktopPreviewNavStatus,
  history: { readonly canGoBack: boolean; readonly canGoForward: boolean },
): AutomationNavState {
  const phase = status.kind === "Idle" ? "idle" : status.kind === "Loading" ? "loading" : status.kind === "Success" ? "loaded" : "failed";
  return {
    phase,
    ...(status.kind === "LoadFailed" && Number.isInteger(status.code) ? { errorCode: status.code } : {}),
    canGoBack: history.canGoBack === true,
    canGoForward: history.canGoForward === true,
  };
}

/** net::ERR_BLOCKED_BY_CLIENT */
const BLOCKED_BY_CLIENT = -20;

export function failedOpenReason(status: DesktopPreviewNavStatus | undefined): FailedOpenReason | null {
  if (status?.kind !== "LoadFailed" || status.committed === true || isRendererGone(status)) return null;
  return status.code === BLOCKED_BY_CLIENT ? "navigation_blocked" : "navigation_failed";
}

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
  | "origin_mismatch" | "top_origin_mismatch" | "card_form_unclear"
  | "field_mismatch"
  | "redaction_refused"
  | "redaction_history_lost"
  | "request_id_required"
  | "request_id_reused"
  | "not_in_control"
  | "no_history_entry"
  | "params_not_allowed"
  | "tab_limit"
  | "capture_timeout" | "capture_surface_unavailable" | "transient_frame_navigation"
  | "image_too_large"
  | "unavailable"
  | "unclaimed_tab" | "user_owned_tab" | "restricted_url" | "stale_tab_mention"
  | "occluded" | "scrolled_occluded" | "scrolled_not_in_viewport"
  | "no_open_dialog" | "ambiguous_option" | "target_ambiguous"
  | "user_edited_field"
  | "disconnected"
  | "evaluation_failed"
  | "blocked_host"
  | "expired";

export interface AutomationRefusal {
  readonly kind: "refused";
  readonly reason: AutomationRefusalReason;
  /** Always true: decided before anything reaches the page. */
  readonly nothingSent: true;
  readonly message: string;
  readonly diagnostic?: import("../ManagerErrors.ts").CaptureRefusalDiagnostic;
}

export type FailedOpenReason = "navigation_failed" | "navigation_blocked";

export type AutomationReceipt =
  | AutomationRefusal
  | { readonly kind: "dispatched"; readonly requestId: string; readonly ref: AgentTabRef; readonly at: number }
  | {
      readonly kind: "unknown";
      readonly requestId: string;
      readonly ref?: AgentTabRef;
      readonly at?: number;
      /** epoch_changed: id belongs to an earlier desktop process and is never dispatched here. */
      readonly reason: FailedOpenReason | "lost_channel" | "not_in_ledger" | "epoch_changed" | "evaluation_failed" | "redaction_refused" | "redaction_history_lost";
    };

export type SurfaceResetReason = "opened" | "navigated" | "guest_replaced" | "taken_over" | "returned" | "closed";

export type CdpProjected = number | boolean | string | ReadonlyArray<CdpProjected> | { readonly [key: string]: CdpProjected };

export type AutomationEvent =
  | {
      readonly kind: "state";
      readonly ref: AgentTabRef;
      readonly surfaceGeneration: number;
      readonly controller: AutomationController;
      readonly ownerReport?: boolean;
      readonly nav: AutomationNavState;
      readonly reset?: SurfaceResetReason;
    }
  | {
      readonly kind: "cdp";
      readonly ref: AgentTabRef;
      readonly leaseId: string;
      readonly method: string;
      readonly params: { readonly [key: string]: CdpProjected };
    }
  | { readonly kind: "lease_lost"; readonly ref: AgentTabRef; readonly leaseId: string; readonly reason: AutomationRefusalReason }
  | { readonly kind: "overflow"; readonly dropped: number };

export interface CdpLease {
  readonly leaseId: string;
  readonly ref: AgentTabRef;
  send(
    method: string,
    params?: Record<string, unknown>,
    requestId?: string,
  ): Promise<{ readonly result: { readonly [key: string]: CdpProjected }; readonly receipt?: AutomationReceipt } | AutomationRefusal>;
  withDragIntercept?<T>(
    run: (state: {
      readonly wasIntercepted: () => boolean;
      readonly dispatchIntercepted: (type: "dragEnter" | "dragOver" | "drop" | "dragCancel", x: number, y: number, requestId: string, fallbackText?: string) => Promise<{ readonly result: { readonly [key: string]: CdpProjected }; readonly receipt?: AutomationReceipt } | AutomationRefusal>;
      readonly dispatchSyntheticHtml5Drag?: (from: { readonly x: number; readonly y: number }, to: { readonly x: number; readonly y: number }, fallbackText: string, requestId: string) => Promise<{ readonly result: { readonly [key: string]: CdpProjected }; readonly receipt?: AutomationReceipt } | AutomationRefusal>;
    }) => Promise<T>,
  ): Promise<T>;
  end(): void;
}

export interface CaptureResult {
  readonly receipt: AutomationReceipt;
  readonly artifact?: { readonly path: string; readonly mimeType: "image/png"; readonly sizeBytes: number };
}

export interface CapturePngResult {
  readonly fullPage?: boolean;
  readonly nativePixels?: boolean;
  readonly emulatedViewport?: boolean;
  readonly png: Uint8Array;
  readonly width: number;
  readonly height: number;
  readonly cssWidth?: number;
  readonly cssHeight?: number;
  readonly dpr?: number;
  readonly pageScaleFactor?: number;
  readonly visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number };
  readonly source?: import("../screencastCrop.ts").CaptureSource;
  readonly mimeType: "image/png" | "image/jpeg";
}

export interface TabFetchResult {
  readonly url: string; readonly status: number; readonly ok: boolean; readonly contentType: string;
  readonly format: "markdown" | "text"; readonly text: string; readonly truncated: boolean;
  readonly byteLength?: number;
  readonly pdf?: { readonly status: "text" | "encrypted" | "no_text" | "unreadable"; readonly pages: number; readonly note?: string };
  readonly detail?: "cors" | "csp" | "dns" | "network";
}
export interface FillDeliveryResult {
  readonly receipt: AutomationReceipt;
  readonly delivery?: "complete" | "partial" | "none";
  readonly filledFields?: ReadonlyArray<string>;
}
export type { ActionProbeOptions, ActionProbeResult } from "./AutomationWitnessActions.ts";

export interface AgentTabSummary {
  readonly tabId: string;
  readonly url: string;
  readonly title: string;
  readonly loading: boolean;
  readonly canGoBack: boolean;
  readonly canGoForward: boolean;
  readonly controller: AutomationController;
  readonly navPhase: AutomationNavState["phase"];
  readonly surfaceGeneration: number;
  readonly kept: boolean;
  readonly keptReason?: string;
  readonly isPopup?: boolean;
  readonly openerTabId?: string;
  readonly adopted?: boolean;
  readonly hidden?: boolean;
  readonly openedBy?: "person";
}

export interface UnclaimedTabSummary {
  readonly tabId: string;
  readonly owner: "unclaimed";
  readonly origin: string;
  readonly title: string;
}

export interface AutomationPort extends AutomationInspectPort, AutomationWitnessPort {
  readonly version: typeof AUTOMATION_PORT_VERSION;
  readonly threadId: string;
  /** Process epoch (128-bit hex); request ids are "<epoch>.<client>:<seq>". */
  readonly epoch: string;
  openAgentTab(input: {
    readonly requestId: string;
    readonly url: string;
    readonly profile?: import("./AutomationLeapfrogActions.ts").AgentTabProfile;
    readonly deadlineAt?: number;
  }): Promise<AgentTabRef | AutomationRefusal | Extract<AutomationReceipt, { kind: "unknown" }>>;
  closeAgentTab(requestId: string, ref: AgentTabRef, options?: { readonly deadlineAt?: number; readonly byPerson?: boolean }): Promise<AutomationReceipt>;
  claimPersonTab?(requestId: string, claim: import("./AutomationPersonTabs.ts").PersonTabClaim): ReturnType<AutomationPort["selectTab"]>;
  releaseClaimedTabs?(through: string): boolean;
  /** Told of every request before it is served. What it returns is called when the request is done. */
  stepStarts?(request: Readonly<Record<string, unknown>>): (() => void) | undefined;
  releasePersonTab?(ref: AgentTabRef): boolean;
  wakeAgentTab?(ref: AgentTabRef, deadlineAt?: number): Promise<void>;
  navigate(requestId: string, ref: AgentTabRef, url: string, options?: { readonly deadlineAt?: number }): Promise<AutomationReceipt>;
  history(requestId: string, ref: AgentTabRef, direction: "back" | "forward", options?: { readonly deadlineAt?: number }): Promise<AutomationReceipt>;
  reload?(requestId: string, ref: AgentTabRef, options?: { readonly ignoreCache?: boolean; readonly deadlineAt?: number }): Promise<AutomationReceipt>;
  cdp(ref: AgentTabRef): Promise<CdpLease | AutomationRefusal>;
  observe(
    ref: AgentTabRef,
    options?: { readonly internal?: boolean; readonly limits?: Partial<ObservationLimits>; readonly interactiveOnly?: boolean; readonly fullPage?: boolean; readonly read?: boolean; /** GOAT looks for itself: the agent sees nothing of it, so it still has to look again after a person. */ readonly unseen?: boolean; readonly scope?: string; readonly query?: { readonly text?: string; readonly role?: string; readonly name?: string } },
  ): Promise<(Observation & { readonly delivery: Delivery }) | AutomationRefusal>;
  logs(ref: AgentTabRef, since: number | { readonly since?: number; readonly sinceTimestampMs?: number }): Promise<(Logs & { readonly delivery: Delivery }) | AutomationRefusal>;
  capture(requestId: string, ref: AgentTabRef): Promise<CaptureResult>;
  capturePng(
    ref: AgentTabRef,
    options?: { readonly deadlineAt?: number; readonly fullPage?: boolean; readonly nativePixels?: boolean; readonly region?: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }; readonly format?: "png" | "jpeg"; readonly quality?: number },
  ): Promise<CapturePngResult | AutomationRefusal>;
  /** Host-only live-view frame for the paired person (unredacted; bypasses CaptureRedaction and secret fence). */
  captureLiveFrame?(
    ref: AgentTabRef,
    options?: {
      readonly deadlineAt?: number;
      readonly maxWidth?: number;
      readonly quality?: number;
      readonly maxBytes?: number;
      readonly allowHumanOwner?: boolean; readonly frameCap?: import("./AutomationLiveFrameAction.ts").LiveFrameCap;
    },
  ): Promise<CapturePngResult | AutomationRefusal>;
  humanTakeControl?(
    ref: AgentTabRef,
  ): Promise<{ readonly viewportWidth?: number; readonly viewportHeight?: number } | AutomationRefusal>;
  humanReleaseControl?(
    ref: AgentTabRef,
  ): Promise<{ readonly viewportWidth?: number; readonly viewportHeight?: number } | AutomationRefusal>;
  humanInput?(
    ref: AgentTabRef,
    event: import("./AutomationLiveControl.ts").LiveViewInputEventPayload,
  ): Promise<{ readonly editable?: boolean } | AutomationRefusal>;
  humanNavigate?(
    ref: AgentTabRef,
    url: string,
    options?: { readonly deadlineAt?: number },
  ): Promise<{ readonly viewportWidth?: number; readonly viewportHeight?: number } | AutomationRefusal>;
  listTabs(): Promise<{ readonly tabs: ReadonlyArray<AgentTabSummary>; readonly unclaimed?: ReadonlyArray<UnclaimedTabSummary> } | AutomationRefusal>;
  selectTab(query: { readonly tabId?: string; readonly url?: string; readonly mentionId?: string; readonly identity?: string }): Promise<{ readonly tabRef: AgentTabRef; readonly owner: string; readonly url: string; readonly title: string } | AutomationRefusal>;
  claimTab(
    requestId: string,
    ref: AgentTabRef,
    options?: { readonly deadlineAt?: number },
  ): Promise<{ readonly receipt: AutomationReceipt; readonly claimed?: true; readonly controller?: "agent" }>;
  keepTab(
    requestId: string,
    ref: AgentTabRef,
    reason?: string,
    options?: { readonly deadlineAt?: number },
  ): Promise<{ readonly receipt: AutomationReceipt; readonly kept?: true; readonly reason?: string }>;
  surfaceOf?(ref: AgentTabRef): number | null;
  tabStatus(ref: AgentTabRef): Promise<AgentTabSummary | AutomationRefusal>;
  readTabFavicon?(ref: AgentTabRef): { readonly origin: string; readonly dataUrl: string } | null;
  querySelector(ref: AgentTabRef, selector: string): Promise<{ readonly backendNodeId: number | null } | AutomationRefusal>;
  selectOption(
    requestId: string, ref: AgentTabRef, backendNodeId: number,
    options: { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly index?: number; readonly frameId?: string; readonly deadlineAt?: number },
  ): Promise<AutomationReceipt>;
  /** One step of a replacement or paste in the page: what it said, or null when the page gave no answer or opened a dialog. */
  fieldStep?(ref: AgentTabRef, backendNodeId: number | undefined, step: import("./AutomationPortsContract.ts").FieldStep): Promise<{ readonly said: string | null } | AutomationRefusal>;
  selectText(
    requestId: string,
    ref: AgentTabRef,
    backendNodeId: number,
    options: {
      readonly text: string;
      readonly occurrence?: number;
      readonly prefix?: string;
      readonly suffix?: string;
      readonly selection?: "text" | "cursor_before" | "cursor_after";
      readonly frameId?: string;
      readonly deadlineAt?: number;
    },
  ): Promise<AutomationReceipt>;
  uploadFiles(
    requestId: string,
    ref: AgentTabRef,
    backendNodeId: number,
    files: ReadonlyArray<string>,
    options?: { readonly frameId?: string; readonly deadlineAt?: number },
  ): Promise<AutomationReceipt>;
  evaluate(requestId: string, ref: AgentTabRef, expression: string, options?: { readonly timeoutMs?: number; readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly result?: unknown; readonly readOnly?: true; readonly truncation?: EvaluateTruncation }>;
  fetchInTab?(ref: AgentTabRef, url: string, options?: { readonly format?: "markdown" | "text"; readonly maxChars?: number; readonly deadlineAt?: number }): Promise<TabFetchResult | AutomationRefusal>;
  matchElementValue?(ref: AgentTabRef, backendNodeId: number, expectedValue: string, frameId?: string): Promise<{ readonly matches: boolean } | AutomationRefusal>;
  verifyHumanEdits?(ref: AgentTabRef, backendNodeId: number | null, frameId: string | undefined, requestId: string): Promise<AutomationRefusal | null>;
  noteAgentFieldWrite?(ref: AgentTabRef, backendNodeId: number, value: string | null): void;
  actionProbe?(ref: AgentTabRef, options?: ActionProbeOptions): Promise<ActionProbeResult | AutomationRefusal>;
  pendingDialog?(ref: AgentTabRef): Promise<{ readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string } | null | AutomationRefusal>;
  probeDraggable?(ref: AgentTabRef, point: { readonly x: number; readonly y: number }, options?: { readonly timeoutMs?: number; readonly deadlineAt?: number }): Promise<{ readonly draggable: boolean; readonly text: string } | AutomationRefusal>;
  probeClickTarget?(ref: AgentTabRef, target: { readonly backendNodeId: number; readonly frameId?: string }, options?: { readonly point?: { readonly x: number; readonly y: number }; readonly timeoutMs?: number; readonly deadlineAt?: number }): Promise<{ readonly state: ClickTargetState } | AutomationRefusal>;
  /** Secret value is a call argument only: never persisted, logged, emitted, or returned. */
  fillSecret(requestId: string, ref: AgentTabRef, target: { readonly origin: string; readonly backendNodeId?: number; readonly frameId?: string; readonly kind?: "secret" | "one_time_code"; readonly deadlineAt?: number }, value: string): Promise<AutomationReceipt>;
  /** Host-only login form fill; returns only value-free delivery metadata. */
  fillLogin?(requestId: string, ref: AgentTabRef, target: { readonly origin: string; readonly backendNodeId?: number; readonly frameId?: string; readonly deadlineAt?: number }, credentials: { readonly username?: string; readonly password?: string }): Promise<FillDeliveryResult>;
  /** Host-only payment card form fill; returns only value-free delivery metadata. */
  fillCard?(requestId: string, ref: AgentTabRef, target: { readonly origin: string; readonly backendNodeId?: number; readonly frameId?: string; readonly deadlineAt?: number }, card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string }): Promise<FillDeliveryResult>;
  classifyEditableInput?(ref: AgentTabRef, backendNodeId?: number, options?: { readonly frameId?: string }): Promise<{ readonly kind: "specialized" | "rich_editor" | "native_textarea" | "native_input" | "canvas" } | AutomationRefusal>;
  setSpecializedInputValue?(requestId: string, ref: AgentTabRef, backendNodeId: number, value: string, options?: { readonly frameId?: string; readonly deadlineAt?: number }): Promise<{ readonly status: "ok" | "not_specialized"; readonly inputKind?: "rich_editor" | "native_textarea" | "native_input"; readonly receipt?: AutomationReceipt } | AutomationReceipt>;
  requestHandoff(requestId: string, ref: AgentTabRef, ask: { readonly reason: string }): Promise<AutomationReceipt>;
  importLocalStorage?(ref: AgentTabRef, input: { readonly expectedOrigin: string; readonly entries: ReadonlyArray<{ readonly key: string; readonly value: string }>; readonly clearExisting?: boolean }): Promise<{ readonly imported: number; readonly origin: string } | AutomationRefusal>;
  receipt(requestId: string): AutomationReceipt;
  subscribe(listener: (event: AutomationEvent) => void, options?: { readonly maxQueued?: number }): () => void;
  dispose(): void;
}

export const EFFECTING_CDP_METHODS: ReadonlySet<string> = new Set([
  "DOM.scrollIntoViewIfNeeded", "Input.dispatchDragEvent", "Input.dispatchKeyEvent",
  "Input.dispatchMouseEvent", "Input.dispatchTouchEvent", "Input.imeSetComposition",
  "Input.insertText", "Page.handleJavaScriptDialog",
]);

/** Non-matching keys/values are dropped so page-controlled strings cannot pass. */
export type CdpSchema = "number" | "boolean" | "id" | ReadonlySet<string> | readonly [CdpSchema] | { readonly [key: string]: CdpSchema };

const QUAD: CdpSchema = ["number"];
const BOX = { content: QUAD, padding: QUAD, border: QUAD, margin: QUAD, width: "number", height: "number" } as const;
const RECT = { x: "number", y: "number", width: "number", height: "number" } as const;
const LAYOUT_VIEWPORT = { pageX: "number", pageY: "number", clientWidth: "number", clientHeight: "number" } as const;
const VISUAL_VIEWPORT = {
  offsetX: "number",
  offsetY: "number",
  pageX: "number",
  pageY: "number",
  clientWidth: "number",
  clientHeight: "number",
  scale: "number",
  zoom: "number",
} as const;

export const CDP_RESULT_SCHEMAS: Readonly<Record<string, { readonly [key: string]: CdpSchema }>> = {
  "DOM.getBoxModel": { model: BOX },
  "DOM.getContentQuads": { quads: [QUAD] },
  "Page.getLayoutMetrics": {
    layoutViewport: LAYOUT_VIEWPORT,
    visualViewport: VISUAL_VIEWPORT,
    contentSize: RECT,
    cssLayoutViewport: LAYOUT_VIEWPORT,
    cssVisualViewport: VISUAL_VIEWPORT,
    cssContentSize: RECT,
  },
  ...Object.fromEntries([...EFFECTING_CDP_METHODS].map((method) => [method, {}])),
};

const LIFECYCLE_NAMES: ReadonlySet<string> = new Set([
  "init", "commit", "DOMContentLoaded", "load", "firstPaint", "firstContentfulPaint",
  "firstImagePaint", "firstMeaningfulPaintCandidate", "firstMeaningfulPaint",
  "networkAlmostIdle", "networkIdle", "InteractiveTime",
]);

/** Content-free events: message, URL, and prompt are dropped. */
export const CDP_EVENT_SCHEMAS: Readonly<Record<string, { readonly [key: string]: CdpSchema }>> = {
  "DOM.documentUpdated": {},
  "Page.loadEventFired": { timestamp: "number" },
  "Page.lifecycleEvent": { frameId: "id", loaderId: "id", name: LIFECYCLE_NAMES, timestamp: "number" },
  "Page.javascriptDialogOpening": { type: new Set(["alert", "confirm", "prompt", "beforeunload"]), hasBrowserHandler: "boolean" },
  "Page.javascriptDialogClosed": { result: "boolean" },
};

export type CdpParamSchema =
  | "number"
  | "boolean"
  | "string"
  | ReadonlySet<string>
  | readonly [CdpParamSchema, number]
  | { readonly [key: string]: CdpParamSchema };

export const MAX_PARAM_STRING = 65_536;

/** Excludes copy/cut/paste commands so the agent cannot read or overwrite the user's clipboard. */
export const KEY_COMMANDS: ReadonlySet<string> = new Set([
  "selectAll", "deleteBackward", "deleteForward", "deleteWordBackward", "deleteWordForward", "deleteToBeginningOfLine",
  "deleteToEndOfLine", "insertNewline", "insertTab", "insertBacktab", "insertLineBreak", "moveLeft", "moveRight",
  "moveUp", "moveDown", "moveWordLeft", "moveWordRight", "moveToBeginningOfLine", "moveToEndOfLine",
  "moveToBeginningOfDocument", "moveToEndOfDocument", "moveLeftAndModifySelection", "moveRightAndModifySelection",
  "moveUpAndModifySelection", "moveDownAndModifySelection", "moveWordLeftAndModifySelection",
  "moveWordRightAndModifySelection", "moveToBeginningOfLineAndModifySelection", "moveToEndOfLineAndModifySelection",
  "scrollPageUp", "scrollPageDown", "undo", "redo",
]);

const MODIFIERS = "number";
// No middle button: on Linux middle-click pastes the user's primary selection.
const MOUSE_BUTTON = new Set(["none", "left", "right", "back", "forward"]);
const NODE_TARGET = { backendNodeId: "number", frameId: "string" } as const;

/** Closed parameter schemas: no drag data.files, no Runtime objectId, and no Page.reload (destroys <webview> guest). */
export const CDP_PARAM_SCHEMAS: Readonly<Record<string, { readonly [key: string]: CdpParamSchema }>> = {
  "DOM.getBoxModel": NODE_TARGET,
  "DOM.getContentQuads": NODE_TARGET,
  "DOM.scrollIntoViewIfNeeded": { ...NODE_TARGET, rect: { x: "number", y: "number", width: "number", height: "number" } },
  "Page.getLayoutMetrics": {},
  "Page.handleJavaScriptDialog": { accept: "boolean", promptText: "string" },
  "Input.insertText": { text: "string" },
  "Input.imeSetComposition": { text: "string", selectionStart: "number", selectionEnd: "number", replacementStart: "number", replacementEnd: "number" },
  "Input.dispatchKeyEvent": {
    type: new Set(["keyDown", "keyUp", "rawKeyDown", "char"]),
    modifiers: MODIFIERS,
    timestamp: "number",
    text: "string",
    unmodifiedText: "string",
    keyIdentifier: "string",
    code: "string",
    key: "string",
    windowsVirtualKeyCode: "number",
    nativeVirtualKeyCode: "number",
    autoRepeat: "boolean",
    isKeypad: "boolean",
    isSystemKey: "boolean",
    location: "number",
    commands: [KEY_COMMANDS, 16],
  },
  "Input.dispatchMouseEvent": {
    type: new Set(["mousePressed", "mouseReleased", "mouseMoved", "mouseWheel"]),
    x: "number",
    y: "number",
    modifiers: MODIFIERS,
    timestamp: "number",
    button: MOUSE_BUTTON,
    buttons: "number",
    clickCount: "number",
    force: "number",
    tangentialPressure: "number",
    tiltX: "number",
    tiltY: "number",
    twist: "number",
    deltaX: "number",
    deltaY: "number",
    pointerType: new Set(["mouse", "pen"]),
  },
  "Input.dispatchTouchEvent": {
    type: new Set(["touchStart", "touchEnd", "touchMove", "touchCancel"]),
    touchPoints: [{ x: "number", y: "number", radiusX: "number", radiusY: "number", rotationAngle: "number", force: "number", id: "number" }, 16],
    modifiers: MODIFIERS,
    timestamp: "number",
  },
  "Input.dispatchDragEvent": {
    type: new Set(["dragEnter", "dragOver", "drop", "dragCancel"]),
    x: "number",
    y: "number",
    // Text only: a text/uri-list drop could navigate the tab around navigate().
    data: { items: [{ mimeType: new Set(["text/plain", "text/html"]), data: "string", title: "string" }, 16], dragOperationsMask: "number" },
    modifiers: MODIFIERS,
  },
};

const NO_MATCH = Symbol("no match");

// Rebuilds plain data properties only (refuses getters/hidden keys) so what is sent is exactly what was checked.
function rebuild(value: unknown, schema: CdpParamSchema): unknown {
  if (schema === "number") return typeof value === "number" && Number.isFinite(value) ? value : NO_MATCH;
  if (schema === "boolean") return typeof value === "boolean" ? value : NO_MATCH;
  if (schema === "string") return typeof value === "string" && value.length <= MAX_PARAM_STRING ? value : NO_MATCH;
  if (schema instanceof Set) return typeof value === "string" && schema.has(value) ? value : NO_MATCH;
  if (Array.isArray(schema)) {
    const [item, max] = schema as readonly [CdpParamSchema, number];
    if (!Array.isArray(value) || value.length > max) return NO_MATCH;
    const out: unknown[] = [];
    for (let index = 0; index < value.length; index++) {
      const descriptor = Object.getOwnPropertyDescriptor(value, index);
      if (descriptor === undefined || !("value" in descriptor)) return NO_MATCH;
      const each = rebuild(descriptor.value, item);
      if (each === NO_MATCH) return NO_MATCH;
      out.push(each);
    }
    return out;
  }
  if (value === null || typeof value !== "object" || Array.isArray(value) || Object.getPrototypeOf(value) !== Object.prototype) return NO_MATCH;
  const shape = schema as { readonly [key: string]: CdpParamSchema };
  const out: Record<string, unknown> = {};
  for (const key of Reflect.ownKeys(value)) {
    if (typeof key !== "string" || !own(shape, key)) return NO_MATCH;
    const descriptor = Object.getOwnPropertyDescriptor(value, key) as PropertyDescriptor;
    if (!descriptor.enumerable || !("value" in descriptor)) return NO_MATCH;
    const each = rebuild(descriptor.value, shape[key] as CdpParamSchema);
    if (each === NO_MATCH) return NO_MATCH;
    out[key] = each;
  }
  return out;
}

// CDP modifier bits: Alt 1, Ctrl 2, Meta 4, Shift 8.
const CLIPBOARD_KEYS: ReadonlySet<string> = new Set(["v", "c", "x", "insert", "keyv", "keyc", "keyx"]);
const CLIPBOARD_KEY_CODES: ReadonlySet<number> = new Set([86, 67, 88, 45]);

export function isClipboardShortcut(params: Record<string, unknown>): boolean {
  const modifiers = typeof params["modifiers"] === "number" ? params["modifiers"] : 0;
  const names = [params["key"], params["code"]].filter((name): name is string => typeof name === "string").map((name) => name.toLowerCase());
  const code = params["windowsVirtualKeyCode"] ?? params["nativeVirtualKeyCode"];
  const clipboardKey = names.some((name) => CLIPBOARD_KEYS.has(name)) || (typeof code === "number" && CLIPBOARD_KEY_CODES.has(code));
  if ((modifiers & 6) !== 0 && clipboardKey) return true;
  const insertOrDelete = names.some((name) => name === "insert" || name === "delete") || code === 45 || code === 46;
  return (modifiers & 8) !== 0 && insertOrDelete;
}

export function checkCdpParams(
  method: string,
  params: Record<string, unknown> | undefined,
): { readonly params: Record<string, unknown> } | AutomationRefusal {
  if (!own(CDP_PARAM_SCHEMAS, method)) return refusal("method_not_allowed", `${method} is not available on an automation lease.`);
  const rebuilt = rebuild(params ?? {}, CDP_PARAM_SCHEMAS[method] as { readonly [key: string]: CdpParamSchema });
  if (rebuilt === NO_MATCH) return refusal("params_not_allowed", `${method} was called with parameters outside its automation schema.`);
  if (method === "Input.dispatchKeyEvent" && isClipboardShortcut(rebuilt as Record<string, unknown>))
    return refusal("params_not_allowed", "Clipboard shortcuts are not available to the agent.");
  return { params: rebuilt as Record<string, unknown> };
}

export const CDP_ALLOWED_METHODS: ReadonlySet<string> = new Set(Object.keys(CDP_RESULT_SCHEMAS));
export const CDP_ALLOWED_EVENTS: ReadonlySet<string> = new Set(Object.keys(CDP_EVENT_SCHEMAS));

const PROTOCOL_ID = /^[0-9A-F]{8,64}$/i;
const own = (record: object, key: string): boolean => Object.prototype.hasOwnProperty.call(record, key);

function project(value: unknown, schema: CdpSchema): CdpProjected | undefined {
  if (schema === "number") return typeof value === "number" && Number.isFinite(value) ? value : undefined;
  if (schema === "boolean") return typeof value === "boolean" ? value : undefined;
  if (schema === "id") return typeof value === "string" && PROTOCOL_ID.test(value) ? value : undefined;
  if (schema instanceof Set) return typeof value === "string" && schema.has(value) ? value : undefined;
  if (Array.isArray(schema)) {
    if (!Array.isArray(value)) return undefined;
    const out: CdpProjected[] = [];
    for (const item of value) {
      const projected = project(item, schema[0] as CdpSchema);
      if (projected === undefined) return undefined;
      out.push(projected);
    }
    return out;
  }
  return projectObject(value, schema as { readonly [key: string]: CdpSchema });
}

function projectObject(value: unknown, schema: { readonly [key: string]: CdpSchema }): { readonly [key: string]: CdpProjected } | undefined {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return undefined;
  const out: Record<string, CdpProjected> = {};
  for (const key of Object.keys(schema)) {
    if (!own(value, key)) continue;
    const projected = project((value as Record<string, unknown>)[key], schema[key] as CdpSchema);
    if (projected !== undefined) out[key] = projected;
  }
  return out;
}

export function projectCdpResult(method: string, result: unknown): { readonly [key: string]: CdpProjected } | null {
  if (!own(CDP_RESULT_SCHEMAS, method)) return null;
  return projectObject(result, CDP_RESULT_SCHEMAS[method] as { readonly [key: string]: CdpSchema }) ?? {};
}

export function projectCdpEvent(method: string, params: unknown): { readonly [key: string]: CdpProjected } | null {
  if (!own(CDP_EVENT_SCHEMAS, method)) return null;
  return projectObject(params, CDP_EVENT_SCHEMAS[method] as { readonly [key: string]: CdpSchema }) ?? {};
}

export const refusal = (reason: AutomationRefusalReason, message: string, diagnostic?: AutomationRefusal["diagnostic"]): AutomationRefusal => ({
  kind: "refused",
  reason,
  nothingSent: true,
  message,
  ...(diagnostic ? { diagnostic } : {}),
});

export function checkLeaseCall(input: {
  readonly boundThreadId: string;
  readonly ref: AgentTabRef;
  readonly current: { readonly threadId: string; readonly generation: number; readonly controller: AutomationController; readonly devtoolsOpen: boolean } | null;
  readonly leaseLive: boolean;
  readonly method?: string;
  readonly params?: Record<string, unknown>;
  readonly requestId?: string;
}): AutomationRefusal | null {
  const { ref, current } = input;
  if (ref.threadId !== input.boundThreadId) return refusal("not_owner", `Tab ${ref.tabId} is not this thread's.`);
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
  if (input.method !== undefined) {
    const checked = checkCdpParams(input.method, input.params);
    if ("kind" in checked) return checked;
  }
  return null;
}

/** Callers must send the rebuilt params returned here, never the caller's original object. */
export function admitLeaseCall(
  input: Parameters<typeof checkLeaseCall>[0] & { readonly method: string },
): { readonly params: Record<string, unknown> } | AutomationRefusal {
  const refused = checkLeaseCall(input);
  if (refused !== null) return refused;
  return checkCdpParams(input.method, input.params);
}

export const REQUEST_ID_PATTERN = /^([0-9a-f]{32})\.([^:\s]{1,95}):(\d{1,15})$/;

export const newAutomationEpoch = (): string => {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
};

export type Reservation =
  | { readonly kind: "new" }
  | { readonly kind: "replay"; readonly receipt: AutomationReceipt }
  | { readonly kind: "refused"; readonly receipt: AutomationRefusal };

/** Per-thread monotonic receipt ledger: prevents double dispatch across replays, evictions, and process restarts. */
function createThreadLedger(epoch: string, limit: number, spent: ReadonlyMap<string, number> = new Map()) {
  const receipts = new Map<string, { readonly fingerprint: string; readonly receipt: AutomationReceipt }>();
  const inFlight = new Map<string, string>();
  const evictedHighWater = new Map<string, number>(spent);
  const highestReserved = new Map<string, number>(spent);
  const opens = new Map<string, { readonly fingerprint: string; readonly ref?: AgentTabRef }>();
  const parse = (requestId: string) => {
    const match = REQUEST_ID_PATTERN.exec(requestId);
    return match ? { epoch: match[1] as string, client: `${match[1]}.${match[2]}`, seq: Number(match[3]) } : null;
  };
  const unknown = (requestId: string): AutomationReceipt => ({ kind: "unknown", requestId, reason: "not_in_ledger" });
  let closed = false;
  return {
    close(): void {
      closed = true;
    },
    reserve(requestId: string, fingerprint: string): Reservation {
      if (closed) return { kind: "replay", receipt: unknown(requestId) };
      const id = parse(requestId);
      if (id === null)
        return { kind: "refused", receipt: refusal("request_id_required", "A request id must be <epoch>.<client>:<seq>.") };
      // ID from an earlier desktop process: never dispatch here.
      if (id.epoch !== epoch) return { kind: "replay", receipt: { kind: "unknown", requestId, reason: "epoch_changed" } };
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
      highestReserved.set(id.client, Math.max(highestReserved.get(id.client) ?? -1, id.seq));
      return { kind: "new" };
    },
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
    reserveOpen(requestId: string, fingerprint: string):
      | { readonly kind: "new" }
      | { readonly kind: "tab"; readonly ref: AgentTabRef }
      | { readonly kind: "unknown"; readonly receipt: Extract<AutomationReceipt, { kind: "unknown" }> }
      | { readonly kind: "refused"; readonly receipt: AutomationRefusal } {
      const open = opens.get(requestId);
      if (open !== undefined) {
        if (open.fingerprint !== fingerprint)
          return { kind: "refused", receipt: refusal("request_id_reused", `${requestId} was used for another open.`) };
        return open.ref
          ? { kind: "tab", ref: open.ref }
          : { kind: "unknown", receipt: { kind: "unknown", requestId, reason: "lost_channel" } };
      }
      const reservation = this.reserve(requestId, `open:${fingerprint}`);
      if (reservation.kind === "refused") return reservation;
      if (reservation.kind === "replay") {
        const receipt = reservation.receipt;
        if (receipt.kind === "refused") return { kind: "refused", receipt };
        return receipt.kind === "unknown"
          ? { kind: "unknown", receipt }
          : { kind: "unknown", receipt: { kind: "unknown", requestId, ref: receipt.ref, at: receipt.at, reason: "not_in_ledger" } };
      }
      opens.set(requestId, { fingerprint });
      return { kind: "new" };
    },
    settleOpen(requestId: string, outcome: AgentTabRef | AutomationRefusal | Extract<AutomationReceipt, { kind: "unknown" }>, alive = true): void {
      const open = opens.get(requestId);
      if (open === undefined || open.ref !== undefined) return;
      if ("kind" in outcome || !alive) {
        opens.delete(requestId);
        this.settle(requestId, "kind" in outcome ? outcome : { kind: "dispatched", requestId, ref: outcome, at: Date.now() });
        return;
      }
      opens.set(requestId, { fingerprint: open.fingerprint, ref: outcome });
      this.settle(requestId, { kind: "dispatched", requestId, ref: outcome, at: Date.now() });
    },
    openFor(requestId: string): AgentTabRef | null {
      return opens.get(requestId)?.ref ?? null;
    },
    spent(): ReadonlyMap<string, number> {
      return highestReserved;
    },
    forgetTab(tabId: string): void {
      for (const [requestId, open] of opens) if (open.ref?.tabId === tabId) opens.delete(requestId);
    },
  };
}

export function createReceiptLedger(epoch: string, limitPerThread = 1024) {
  const threads = new Map<string, ReturnType<typeof createThreadLedger>>();
  // Tombstones per dropped thread so spent seqs never dispatch again if the thread re-opens.
  const tombstones = new Map<string, ReadonlyMap<string, number>>();
  return {
    forThread(threadId: string): ReturnType<typeof createThreadLedger> {
      let ledger = threads.get(threadId);
      if (ledger === undefined) {
        ledger = createThreadLedger(epoch, limitPerThread, tombstones.get(threadId));
        threads.set(threadId, ledger);
      }
      return ledger;
    },
    dropThread(threadId: string): void {
      const ledger = threads.get(threadId);
      if (ledger === undefined) return;
      ledger.close();
      tombstones.set(threadId, new Map(ledger.spent()));
      threads.delete(threadId);
    },
  };
}

/** Thrown when a deadline passes after waiting but before anything was sent to the browser. */
export class DispatchExpiredError extends Error {
  constructor() {
    super("The deadline passed before the browser acted.");
    this.name = "DispatchExpiredError";
  }
}

export { createBoundedQueue } from "./AutomationEventQueue.ts";
export {
  cancelRelayRequest,
  deadlineClock,
  onRelayRequestCancelled,
  relayDeadlinePassed,
  relayRequestSeq,
  settleRelayRequest,
} from "./relayDeadline.ts";
