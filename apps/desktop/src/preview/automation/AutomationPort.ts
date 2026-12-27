// The desktop browser's automation port (lane P3-B; boundary agreed with P3-S, 2026-11-30). P3-S's host adapter
// (apps/desktop/src/screen/**) drives agent-owned browser tabs ONLY through this port; P3-B owns everything behind it
// (Manager, TabLife, ControlSession, Screencast). This file is the contract: types plus the small pure rules both
// sides test against. The implementation lands in a later slice.
//
// Core contract (this slice; owner decision 2026-11-30, P3-S agreed): the CDP lease is a closed allowlist of input,
// navigation and geometry methods whose results and events are projected onto fixed schemas of numbers, booleans,
// enums and protocol ids (CDP_RESULT_SCHEMAS / CDP_EVENT_SCHEMAS). No page text, DOM, AX tree, console, exception,
// dialog message, URL or title reaches the agent through a lease, so there is nothing on it to mask. Page content
// arrives in the next contract slice through observe() (versioned, size-capped snapshot with explicit
// sensitive / omitted / cross-origin markers, masked as one ordered stream) and logs(); refs, numbering and diffs on
// that snapshot are P3-S's. Pixels leave only through capture() (the redacted capture path). Runtime.evaluate /
// callFunctionOn / getProperties are never on the lease; a guarded evaluate port is a later slice and P3-S answers
// "unsupported" with a next step until then.
//
// Rules (P3-S amendments 1-5):
// 1. Every lease call re-checks thread, tab, generation, devtools, lease and controller (checkLeaseCall); a lease
//    call needs controller "agent".
// 2. Typed refusals (AutomationRefusal); bounded per-subscriber event queues (overflow -> one "overflow" notice, then
//    the subscription ends; P3-S treats its observations as invalid until a fresh state handshake); dispose() ends
//    every lease and subscription of that client.
// 3. fillSecret's value is a call argument only: origin and field are re-checked right before filling; it is never
//    persisted, logged, emitted in an event or returned (receipts carry no value).
// 4. State events carry generation, surfaceGeneration (new document or guest), controller and a content-free nav
//    state (phase, net error code, back/forward; no URL or title), with a reset reason so P3-S can invalidate refs.
//
// Delta after review FAIL on bf6678a (pool lane-cc-01): state events carry AutomationNavState instead of the
// renderer's DesktopPreviewNavStatus (url/title); every lease method has a closed parameter schema (no
// scriptToEvaluateOnLoad, no drag files, node targets by backendNodeId only); a port is bound to one thread by the
// authenticated channel and every call and event is checked against it; request ids carry the desktop process
// epoch, so after a desktop restart an old id answers unknown/epoch_changed and never dispatches.
// 5. Every effecting call returns a receipt that tells refused (nothing sent) from dispatched or unknown, and
//    receipt(requestId) answers again after a lost channel; a requestId the ledger does not hold answers
//    unknown/not_in_ledger, never proof that nothing was sent. Effecting lease methods (EFFECTING_CDP_METHODS) need
//    a requestId ("<client>:<seq>") and share the ledger. An openAgentTab requestId is bound to its thread and URL
//    and replays its tab while the tab lives.
//
// Hand-off: Take over / Return are the person's actions in the Browser tab (UI-owned, not on this port). The port
// reports them as state events (reset taken_over / returned) and refuses agent calls with user_in_control while the
// person has control. An agent asks for a person with requestHandoff (a needs-you dock ask, docs/structure/70).
import type { ClickTargetState } from "./ClickTargetProbe.ts";
import type { AutomationInspectPort } from "./AutomationInspectActions.ts";
import type { ActionProbeOptions, ActionProbeResult, AutomationWitnessPort } from "./AutomationWitnessActions.ts";
import type { DesktopPreviewNavStatus } from "../previewContracts.ts";
import { isRendererGone } from "../RendererCrashRecovery.ts";
import type { Delivery } from "./DeliverySession.ts";
import type { Logs, Observation, ObservationLimits } from "./Observation.ts";
import type { EvaluateTruncation } from "./AutomationEvaluateResult.ts";

export const AUTOMATION_PORT_VERSION = 1 as const;

/** Content-free navigation state (review P1-1 on bf6678a): the URL and title come only through observe(). */
export interface AutomationNavState {
  readonly phase: "idle" | "loading" | "loaded" | "failed";
  /** Chromium net error code when failed; the page's error description is not carried. */
  readonly errorCode?: number;
  readonly canGoBack: boolean;
  readonly canGoForward: boolean;
}

/** The renderer's nav status reduced to AutomationNavState. */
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

/** net::ERR_BLOCKED_BY_CLIENT, what Chromium calls a request its embedder cancelled. */
const BLOCKED_BY_CLIENT = -20;

/**
 * Why a new tab's page did not load, or null. A page that was cut off after it arrived is there to read, and a renderer
 * that is gone has its own recovery.
 */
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
  | "origin_mismatch"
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
  /** The person opened the tab: the agent has not claimed it, may not close it, may never use it, or expected another page. */
  | "unclaimed_tab" | "user_owned_tab" | "restricted_url" | "stale_tab_mention"
  | "occluded" | "scrolled_occluded" | "scrolled_not_in_viewport"
  /** tab.dialog without an open JavaScript dialog; the browser itself is fine. */
  | "no_open_dialog"
  /** Compare-and-write: a person changed the target field since the agent last knew its value. */
  | "user_edited_field"
  | "disconnected"
  | "evaluation_failed"
  /** An identity-provider sign-in or payment origin that this action never touches (nothing sent). */
  | "blocked_host"
  /** The caller's deadline (a screen cell's budget, P3-S) passed before the page was touched. */
  | "expired";

export interface AutomationRefusal {
  readonly kind: "refused";
  readonly reason: AutomationRefusalReason;
  /** Always true: a refusal is decided before anything reaches the page. */
  readonly nothingSent: true;
  readonly message: string;
  /** Screenshots refused as redaction_refused: why, in fixed words only. */
  readonly diagnostic?: import("../ManagerErrors.ts").CaptureRefusalDiagnostic;
}

/** The page of a new tab did not load (navigation_blocked: GOAT's own rules stopped it), so the tab was closed. */
export type FailedOpenReason = "navigation_failed" | "navigation_blocked";

/** dispatched: the effect was handed to the page; unknown: it may or may not have reached it (lost channel, crash). */
export type AutomationReceipt =
  | AutomationRefusal
  | { readonly kind: "dispatched"; readonly requestId: string; readonly ref: AgentTabRef; readonly at: number }
  | {
      readonly kind: "unknown";
      readonly requestId: string;
      /**
       * Absent when the ledger does not hold the request; present with "not_in_ledger" for an open whose tab has
       * since closed (it was opened; the ref says which tab).
       */
      readonly ref?: AgentTabRef;
      readonly at?: number;
      /** epoch_changed: the id belongs to an earlier desktop process; it may have been sent there, never here. */
      readonly reason: FailedOpenReason | "lost_channel" | "not_in_ledger" | "epoch_changed" | "evaluation_failed" | "redaction_refused" | "redaction_history_lost";
    };

export type SurfaceResetReason = "opened" | "navigated" | "guest_replaced" | "taken_over" | "returned" | "closed";

/** A projected CDP value: only numbers, booleans, enum members, protocol ids, and arrays / objects of those. */
export type CdpProjected = number | boolean | string | ReadonlyArray<CdpProjected> | { readonly [key: string]: CdpProjected };

export type AutomationEvent =
  | {
      readonly kind: "state";
      readonly ref: AgentTabRef;
      readonly surfaceGeneration: number;
      readonly controller: AutomationController;
      /** False when this state change is not a fresh owner report for the host. */
      readonly ownerReport?: boolean;
      readonly nav: AutomationNavState;
      readonly reset?: SurfaceResetReason;
    }
  | {
      readonly kind: "cdp";
      readonly ref: AgentTabRef;
      readonly leaseId: string;
      readonly method: string;
      /** projectCdpEvent's output: no page text. */
      readonly params: { readonly [key: string]: CdpProjected };
    }
  | { readonly kind: "lease_lost"; readonly ref: AgentTabRef; readonly leaseId: string; readonly reason: AutomationRefusalReason }
  | { readonly kind: "overflow"; readonly dropped: number };

export interface CdpLease {
  readonly leaseId: string;
  readonly ref: AgentTabRef;
  /**
   * CDP_ALLOWED_METHODS only; the result is projectCdpResult's output. An effecting method (EFFECTING_CDP_METHODS)
   * needs a requestId and answers with its receipt; a geometry read needs none. A repeated requestId answers the
   * ledger's receipt without sending again.
   */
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
  /** Present only when dispatched: the redacted PNG artifact (desktop artifacts dir). */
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
  /** For a region: where it lies in the whole capture, in this picture's pixels. */
  readonly source?: import("../screencastCrop.ts").CaptureSource;
  readonly mimeType: "image/png" | "image/jpeg";
}

export interface TabFetchResult {
  readonly url: string; readonly status: number; readonly ok: boolean; readonly contentType: string;
  readonly format: "markdown" | "text"; readonly text: string; readonly truncated: boolean;
  readonly byteLength?: number;
  /** A PDF response: its extraction status and page count, and a note when no (or only part of the) text came out. */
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
  /** The person opened this tab and the agent claimed it. */
  readonly openedBy?: "person";
}

/** A tab the person opened in this thread that its agent has not claimed: what the agent may know of it, and no more. */
export interface UnclaimedTabSummary {
  readonly tabId: string;
  readonly owner: "unclaimed";
  /** The page's site. */
  readonly origin: string;
  readonly title: string;
}

export interface AutomationPort extends AutomationInspectPort, AutomationWitnessPort {
  readonly version: typeof AUTOMATION_PORT_VERSION;
  /**
   * The thread this port serves, bound by the authenticated host channel when the port is opened (review P1-3 on
   * bf6678a). Every call refuses not_owner unless ref.threadId equals it, and subscribe delivers only its tabs' events.
   */
  readonly threadId: string;
  /** This desktop process's epoch (128-bit random hex). Request ids are "<epoch>.<client>:<seq>". */
  readonly epoch: string;
  /**
   * Opens an agent tab for this port's thread. Idempotent per requestId and bound to its URL: a repeat answers the
   * same tab while it lives, a repeat while the first is still opening answers unknown (no second tab), and the same
   * id with another URL is refused request_id_reused.
   */
  openAgentTab(input: {
    readonly requestId: string;
    readonly url: string;
    readonly profile?: import("./AutomationLeapfrogActions.ts").AgentTabProfile;
    /** On deadlineClock (P3-S): past it nothing is opened (refused expired); carried to the renderer. */
    readonly deadlineAt?: number;
  }): Promise<AgentTabRef | AutomationRefusal | Extract<AutomationReceipt, { kind: "unknown" }>>;
  /** A tab the person opened closes only for the person (byPerson): the agent's close is refused user_owned_tab. */
  closeAgentTab(requestId: string, ref: AgentTabRef, options?: { readonly deadlineAt?: number; readonly byPerson?: boolean }): Promise<AutomationReceipt>;
  /** Claims a tab the person opened in this thread (AutomationPersonTabs.ts); an agent tab answers its own reference. */
  claimPersonTab?(requestId: string, claim: import("./AutomationPersonTabs.ts").PersonTabClaim): ReturnType<AutomationPort["selectTab"]>;
  /** A run ended: gives back every tab claimed by a request up to and including through. False for an unreadable id. */
  releaseClaimedTabs?(through: string): boolean;
  /** Gives the person back a tab or popup they opened, which stays open; false when this one is the agent's own. */
  releasePersonTab?(ref: AgentTabRef): boolean;
  /** Wakes the tab when it hibernated for idleness and waits (bounded by deadlineAt) for its page; a no-op otherwise. */
  wakeAgentTab?(ref: AgentTabRef, deadlineAt?: number): Promise<void>;
  /**
   * deadlineAt (ms on deadlineClock, P3-S's relay): checked again right before the browser acts; once
   * past, the answer is refused "expired" and nothing reaches the page.
   */
  navigate(requestId: string, ref: AgentTabRef, url: string, options?: { readonly deadlineAt?: number }): Promise<AutomationReceipt>;
  /** Back / forward in the tab's own history; refused no_history_entry when there is none (nothing sent). */
  history(requestId: string, ref: AgentTabRef, direction: "back" | "forward", options?: { readonly deadlineAt?: number }): Promise<AutomationReceipt>;
  /** Reloads through the tab's own guest, never a CDP Page.reload (AutomationReloadAction.ts); waits for the commit. */
  reload?(requestId: string, ref: AgentTabRef, options?: { readonly ignoreCache?: boolean; readonly deadlineAt?: number }): Promise<AutomationReceipt>;
  cdp(ref: AgentTabRef): Promise<CdpLease | AutomationRefusal>;
  /**
   * The page content the agent may read (Observation.ts rules): versioned, capped, sensitive / cross-origin /
   * closed-shadow content omitted with reasons, all text masked as one stream. A read: no requestId. Limits may
   * only lower the defaults.
   */
  observe(
    ref: AgentTabRef,
    options?: { readonly limits?: Partial<ObservationLimits>; readonly interactiveOnly?: boolean; readonly fullPage?: boolean; readonly scope?: string; readonly query?: { readonly text?: string; readonly role?: string; readonly name?: string } },
  ): Promise<(Observation & { readonly delivery: Delivery }) | AutomationRefusal>;
  /**
   * Console, exception and failed-request entries after since (Observation.ts logs rules). A read. Both reads pass
   * the recipient's delivery session (DeliverySession.ts) before return; redaction_refused / redaction_history_lost
   * mean nothing was delivered.
   */
  logs(ref: AgentTabRef, since: number | { readonly since?: number; readonly sinceTimestampMs?: number }): Promise<(Logs & { readonly delivery: Delivery }) | AutomationRefusal>;
  /**
   * Redacted pixels: masks, verifies coverage (unverified frames, secure focus, canvas / image / CSS / split text
   * count as unverifiable), captures to memory, verifies again and only then writes the artifact; a refusal
   * (redaction_refused) writes nothing (P3-S prerequisite 1).
   */
  capture(requestId: string, ref: AgentTabRef): Promise<CaptureResult>;
  /** In-memory redacted PNG/JPEG capture through CaptureRedaction (used by screen relay `screenshot`). */
  capturePng(
    ref: AgentTabRef,
    options?: { readonly deadlineAt?: number; readonly fullPage?: boolean; readonly nativePixels?: boolean; readonly region?: { readonly x: number; readonly y: number; readonly width: number; readonly height: number }; readonly format?: "png" | "jpeg"; readonly quality?: number },
  ): Promise<CapturePngResult | AutomationRefusal>;
  /**
   * The paired person's own live-view JPEG frame (`live_frame` op, host-only): the page as the person sees it,
   * without the screenshot's CaptureRedaction or secret fence (LiveFrameCapture.ts). Refuses `user_in_control`
   * while a person holds the tab unless `allowHumanOwner` is true and the hold is the remote person's takeover.
   */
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
  /** Host-only paired-person live-view takeover (`human_take_control` op). */
  humanTakeControl?(
    ref: AgentTabRef,
  ): Promise<{ readonly viewportWidth?: number; readonly viewportHeight?: number } | AutomationRefusal>;
  /** Host-only paired-person live-view release (`human_release_control` op). */
  humanReleaseControl?(
    ref: AgentTabRef,
  ): Promise<{ readonly viewportWidth?: number; readonly viewportHeight?: number } | AutomationRefusal>;
  /** Host-only paired-person interactive input (`human_input` op). */
  humanInput?(
    ref: AgentTabRef,
    event: import("./AutomationLiveControl.ts").LiveViewInputEventPayload,
  ): Promise<{ readonly editable?: boolean } | AutomationRefusal>;
  /** Host-only paired-person live-view navigation (`human_navigate` op). */
  humanNavigate?(
    ref: AgentTabRef,
    url: string,
    options?: { readonly deadlineAt?: number },
  ): Promise<{ readonly viewportWidth?: number; readonly viewportHeight?: number } | AutomationRefusal>;
  /** Lists this thread's open agent tabs with masked URLs and titles, and the person's tabs nobody claimed by site and title. */
  listTabs(): Promise<{ readonly tabs: ReadonlyArray<AgentTabSummary>; readonly unclaimed?: ReadonlyArray<UnclaimedTabSummary> } | AutomationRefusal>;
  /** Finds an open agent tab for this thread by tabId, url, mentionId, or identity (masked URL/title). */
  selectTab(query: { readonly tabId?: string; readonly url?: string; readonly mentionId?: string; readonly identity?: string }): Promise<{ readonly tabRef: AgentTabRef; readonly owner: string; readonly url: string; readonly title: string } | AutomationRefusal>;
  /** Claims agent control of a tab (refuses user_in_control while human holds control). */
  claimTab(
    requestId: string,
    ref: AgentTabRef,
    options?: { readonly deadlineAt?: number },
  ): Promise<{ readonly receipt: AutomationReceipt; readonly claimed?: true; readonly controller?: "agent" }>;
  /** Marks a tab as kept open with an optional reason. */
  keepTab(
    requestId: string,
    ref: AgentTabRef,
    reason?: string,
    options?: { readonly deadlineAt?: number },
  ): Promise<{ readonly receipt: AutomationReceipt; readonly kept?: true; readonly reason?: string }>;
  /** The document a tab shows now (new after a navigation), or null when the ref is not live. */
  surfaceOf?(ref: AgentTabRef): number | null;
  /** Reads live tab status with masked URL and title. */
  tabStatus(ref: AgentTabRef): Promise<AgentTabSummary | AutomationRefusal>;
  readTabFavicon?(ref: AgentTabRef): { readonly origin: string; readonly dataUrl: string } | null;
  querySelector(ref: AgentTabRef, selector: string): Promise<{ readonly backendNodeId: number | null } | AutomationRefusal>;
  /** Selects <option>(s) inside a <select> element by value, label, or values array. */
  selectOption(
    requestId: string,
    ref: AgentTabRef,
    backendNodeId: number,
    options: { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly frameId?: string; readonly deadlineAt?: number },
  ): Promise<AutomationReceipt>;
  /** Selects text or places the caret inside a target element. */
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
  /** Attaches local files to a verified <input type="file"> element. */
  uploadFiles(
    requestId: string,
    ref: AgentTabRef,
    backendNodeId: number,
    files: ReadonlyArray<string>,
    options?: { readonly frameId?: string; readonly deadlineAt?: number },
  ): Promise<AutomationReceipt>;
  /** Evaluates a bounded JS expression (<= 16 KiB, <= 5000 ms) with every string leaf masked & admitted; readOnly: V8's side-effect check proved it changed nothing. */
  evaluate(requestId: string, ref: AgentTabRef, expression: string, options?: { readonly timeoutMs?: number; readonly deadlineAt?: number }): Promise<{ readonly receipt: AutomationReceipt; readonly result?: unknown; readonly readOnly?: true; readonly truncation?: EvaluateTruncation }>;
  /** Safe same-origin in-page GET fetch with HTML rendering and DeliverySession masking. */
  fetchInTab?(ref: AgentTabRef, url: string, options?: { readonly format?: "markdown" | "text"; readonly maxChars?: number; readonly deadlineAt?: number }): Promise<TabFetchResult | AutomationRefusal>;
  /** Checks whether a non-sensitive element's current value matches expectedValue without returning the value. */
  matchElementValue?(ref: AgentTabRef, backendNodeId: number, expectedValue: string, frameId?: string): Promise<{ readonly matches: boolean } | AutomationRefusal>;
  /** Compare-and-write before a field write: a refusal when a person changed the field (AutomationCollabGuards). */
  verifyHumanEdits?(ref: AgentTabRef, backendNodeId: number | null, frameId: string | undefined, requestId: string): Promise<AutomationRefusal | null>;
  noteAgentFieldWrite?(ref: AgentTabRef, backendNodeId: number, value: string | null): void;
  /** Lightweight, non-admitting state probe for post-action verification (hashes/booleans only, never enters DeliverySession). */
  actionProbe?(ref: AgentTabRef, options?: ActionProbeOptions): Promise<ActionProbeResult | AutomationRefusal>;
  /** Returns the currently open JS dialog (type + DeliverySession-masked message), or null if none is open. */
  pendingDialog?(ref: AgentTabRef): Promise<{ readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string } | null | AutomationRefusal>;
  /** Read-only, side-effect-free probe checking whether CSS point (x, y) hits an HTML5 draggable="true" source. */
  probeDraggable?(ref: AgentTabRef, point: { readonly x: number; readonly y: number }, options?: { readonly timeoutMs?: number; readonly deadlineAt?: number }): Promise<{ readonly draggable: boolean; readonly text: string } | AutomationRefusal>;
  /** Read-only pre-click hit test: whether a click at point (target frame viewport) or the node's center lands on it. */
  probeClickTarget?(ref: AgentTabRef, target: { readonly backendNodeId: number; readonly frameId?: string }, options?: { readonly point?: { readonly x: number; readonly y: number }; readonly timeoutMs?: number; readonly deadlineAt?: number }): Promise<{ readonly state: ClickTargetState } | AutomationRefusal>;
  /** The value is a call argument only: never persisted, logged, emitted or returned. */
  fillSecret(requestId: string, ref: AgentTabRef, target: { readonly origin: string; readonly backendNodeId?: number; readonly frameId?: string; readonly kind?: "secret" | "one_time_code"; readonly deadlineAt?: number }, value: string): Promise<AutomationReceipt>;
  /** Host-only login form fill; returns only value-free delivery metadata. */
  fillLogin?(requestId: string, ref: AgentTabRef, target: { readonly origin: string; readonly backendNodeId?: number; readonly frameId?: string; readonly deadlineAt?: number }, credentials: { readonly username?: string; readonly password?: string }): Promise<FillDeliveryResult>;
  /** Host-only payment card form fill; returns only value-free delivery metadata. */
  fillCard?(requestId: string, ref: AgentTabRef, target: { readonly origin: string; readonly backendNodeId?: number; readonly frameId?: string; readonly deadlineAt?: number }, card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string }): Promise<FillDeliveryResult>;
  /** Read-only editable target classification (specialized vs rich_editor vs native_textarea vs native_input). */
  classifyEditableInput?(ref: AgentTabRef, backendNodeId?: number, options?: { readonly frameId?: string }): Promise<{ readonly kind: "specialized" | "rich_editor" | "native_textarea" | "native_input" } | AutomationRefusal>;
  /** Sets specialized non-text <input> values (date/time/color/range); returns not_specialized + inputKind for text/rich editors. */
  setSpecializedInputValue?(requestId: string, ref: AgentTabRef, backendNodeId: number, value: string, options?: { readonly frameId?: string; readonly deadlineAt?: number }): Promise<{ readonly status: "ok" | "not_specialized"; readonly inputKind?: "rich_editor" | "native_textarea" | "native_input"; readonly receipt?: AutomationReceipt } | AutomationReceipt>;
  /** Asks the person to take the tab (sign-in, a decision): a needs-you dock ask; the result arrives as state events. */
  requestHandoff(requestId: string, ref: AgentTabRef, ask: { readonly reason: string }): Promise<AutomationReceipt>;
  importLocalStorage?(ref: AgentTabRef, input: { readonly expectedOrigin: string; readonly entries: ReadonlyArray<{ readonly key: string; readonly value: string }>; readonly clearExisting?: boolean }): Promise<{ readonly imported: number; readonly origin: string } | AutomationRefusal>;
  pasteVirtualClipboard?(ref: AgentTabRef, input: { readonly text: string; readonly html?: string; readonly frameId?: string }): Promise<{ readonly dispatched: boolean; readonly handledByPage: boolean; readonly insertedFallback: boolean; readonly targetTag: string | null; readonly inShadowDom: boolean } | AutomationRefusal>;
  /** The receipt the ledger holds, else { kind: "unknown", reason: "not_in_ledger" } (never proof of nothing sent). */
  receipt(requestId: string): AutomationReceipt;
  subscribe(listener: (event: AutomationEvent) => void, options?: { readonly maxQueued?: number }): () => void;
  /** Ends every lease and subscription of this client; later calls refuse with "disconnected". */
  dispose(): void;
}

/** Lease methods with an effect on the page: they need a requestId and get a receipt. Their results are empty. */
export const EFFECTING_CDP_METHODS: ReadonlySet<string> = new Set([
  "DOM.scrollIntoViewIfNeeded", "Input.dispatchDragEvent", "Input.dispatchKeyEvent",
  "Input.dispatchMouseEvent", "Input.dispatchTouchEvent", "Input.imeSetComposition",
  "Input.insertText", "Page.handleJavaScriptDialog",
]);

/**
 * A fixed result / event shape. "number" | "boolean": that primitive. "id": a protocol id (frame / loader ids are
 * hex). A ReadonlySet: one of its members. [schema]: an array of that. An object: only those keys.
 * Anything that does not match is dropped, so page-controlled strings cannot pass.
 */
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

/** Geometry reads, then the effecting methods (empty results). The closed lease allowlist is exactly these keys. */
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

/** Content-free events: page lifecycle and dialog open/close (type only; the message, URL and prompt are dropped). */
export const CDP_EVENT_SCHEMAS: Readonly<Record<string, { readonly [key: string]: CdpSchema }>> = {
  "DOM.documentUpdated": {},
  "Page.loadEventFired": { timestamp: "number" },
  "Page.lifecycleEvent": { frameId: "id", loaderId: "id", name: LIFECYCLE_NAMES, timestamp: "number" },
  "Page.javascriptDialogOpening": { type: new Set(["alert", "confirm", "prompt", "beforeunload"]), hasBrowserHandler: "boolean" },
  "Page.javascriptDialogClosed": { result: "boolean" },
};

/** Parameter shapes (inbound, from the agent). Strings are allowed here: they go to the page, not to the agent. */
export type CdpParamSchema =
  | "number"
  | "boolean"
  | "string"
  | ReadonlySet<string>
  | readonly [CdpParamSchema, number]
  | { readonly [key: string]: CdpParamSchema };

/** Longest string parameter (typed text, dialog prompt, drag data). Arrays carry their own cap in the schema. */
export const MAX_PARAM_STRING = 65_536;

/**
 * Editing and caret commands a key event may carry (review P1 on c29c7e5): no paste, copy or cut variant, so the
 * agent can neither read the person's clipboard into the page nor overwrite it.
 */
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
// No middle button: on Linux a middle click in an editable field pastes the person's primary selection (review on
// c3b4b5f).
const MOUSE_BUTTON = new Set(["none", "left", "right", "back", "forward"]);
const NODE_TARGET = { backendNodeId: "number", frameId: "string" } as const;

/**
 * Closed parameter schemas per lease method (review P1-2 on bf6678a): unknown keys are refused. Input.dispatchDragEvent
 * takes no data.files, node methods take backendNodeId only (no objectId, which needs Runtime). No Page.reload: on a
 * <webview> guest it reloads the embedding window and destroys the guest (AutomationReloadAction.ts).
 */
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
    // Text only: a text/uri-list drop could navigate the tab around navigate() (review P2 on c29c7e5).
    data: { items: [{ mimeType: new Set(["text/plain", "text/html"]), data: "string", title: "string" }, 16], dragOperationsMask: "number" },
    modifiers: MODIFIERS,
  },
};

const NO_MATCH = Symbol("no match");

/**
 * value rebuilt from schema, or NO_MATCH. Only own, enumerable data properties of plain objects are read (a getter or
 * a hidden key is refused), so what the caller sends is exactly what was checked (review P3 on c29c7e5).
 */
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

/** A key event that is a clipboard shortcut (Ctrl/Meta + V, C, X or Insert; Shift + Insert / Delete). */
function isClipboardShortcut(params: Record<string, unknown>): boolean {
  const modifiers = typeof params["modifiers"] === "number" ? params["modifiers"] : 0;
  const names = [params["key"], params["code"]].filter((name): name is string => typeof name === "string").map((name) => name.toLowerCase());
  const code = params["windowsVirtualKeyCode"] ?? params["nativeVirtualKeyCode"];
  const clipboardKey = names.some((name) => CLIPBOARD_KEYS.has(name)) || (typeof code === "number" && CLIPBOARD_KEY_CODES.has(code));
  if ((modifiers & 6) !== 0 && clipboardKey) return true;
  const insertOrDelete = names.some((name) => name === "insert" || name === "delete") || code === 45 || code === 46;
  return (modifiers & 8) !== 0 && insertOrDelete;
}

/**
 * The params rebuilt from the method's closed schema (send exactly this), or a refusal (nothing sent):
 * method_not_allowed off the allowlist, params_not_allowed for anything outside the schema or a clipboard shortcut.
 */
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

/** value reduced to schema, or undefined when it does not match. Strings pass only as enum members or protocol ids. */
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

/** A lease method's result on its fixed schema; null for a method off the allowlist (refuse method_not_allowed). */
export function projectCdpResult(method: string, result: unknown): { readonly [key: string]: CdpProjected } | null {
  if (!own(CDP_RESULT_SCHEMAS, method)) return null;
  return projectObject(result, CDP_RESULT_SCHEMAS[method] as { readonly [key: string]: CdpSchema }) ?? {};
}

/** An event's params on its fixed schema; null for an event off the allowlist (not delivered). */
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

/**
 * The per-call checks every lease call and event repeats (amendment 1). A lease send goes through admitLeaseCall,
 * which also returns the params to send; checkLeaseCall alone never authorises sending the caller's params.
 */
export function checkLeaseCall(input: {
  /** The thread the port is bound to (authenticated channel). */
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

/**
 * A lease call's admission (review P3 on c3b4b5f): every checkLeaseCall check, then the params rebuilt from the
 * method's schema. The implementation sends exactly the returned params, never the caller's object.
 */
export function admitLeaseCall(
  input: Parameters<typeof checkLeaseCall>[0] & { readonly method: string },
): { readonly params: Record<string, unknown> } | AutomationRefusal {
  const refused = checkLeaseCall(input);
  if (refused !== null) return refused;
  return checkCdpParams(input.method, input.params);
}

/**
 * A request id: "<epoch>.<client>:<seq>". epoch is the desktop process's AutomationPort.epoch (32 hex), client is the
 * caller's namespace (P3-S: host-<hostGeneration>), seq a non-negative integer that grows per client.
 */
export const REQUEST_ID_PATTERN = /^([0-9a-f]{32})\.([^:\s]{1,95}):(\d{1,15})$/;

/** A fresh epoch for a desktop process. */
export const newAutomationEpoch = (): string => {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
};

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
 * tab and replay the same tab. The ledger lives in desktop memory with its process epoch: after a restart every old id
 * answers unknown/epoch_changed. A first-seen id at or below its client's eviction high-water mark answers unknown
 * although it was never sent: the ledger cannot tell it from an evicted one, and unknown is the safe answer.
 */
function createThreadLedger(epoch: string, limit: number, spent: ReadonlyMap<string, number> = new Map()) {
  const receipts = new Map<string, { readonly fingerprint: string; readonly receipt: AutomationReceipt }>();
  const inFlight = new Map<string, string>();
  // Seeded with a dropped thread's spent ids (tombstone): none of them dispatches again.
  const evictedHighWater = new Map<string, number>(spent);
  const highestReserved = new Map<string, number>(spent);
  const opens = new Map<string, { readonly fingerprint: string; readonly ref?: AgentTabRef }>();
  const parse = (requestId: string) => {
    const match = REQUEST_ID_PATTERN.exec(requestId);
    return match ? { epoch: match[1] as string, client: `${match[1]}.${match[2]}`, seq: Number(match[3]) } : null;
  };
  const unknown = (requestId: string): AutomationReceipt => ({ kind: "unknown", requestId, reason: "not_in_ledger" });
  /** Set by dropThread: a stale handle reserves nothing (review P3 on 1fd146a). */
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
      // An id from an earlier desktop process (review P1-4 on bf6678a): it may have been sent there; never send it here.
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
    /**
     * openAgentTab's reservation (round 3 P1-6): the open is bound to its fingerprint (thread and URL) for the life of
     * its tab, never evicted. new: open it; tab: the same request already opened this tab; unknown: it is still
     * opening (or was evicted before this ledger knew the tab), so open nothing; refused: another open used this id.
     */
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
        // unknown keeps its reason (epoch_changed, lost_channel, not_in_ledger); a dispatched open whose tab has
        // closed answers unknown with that tab's ref, and opens nothing.
        return receipt.kind === "unknown"
          ? { kind: "unknown", receipt }
          : { kind: "unknown", receipt: { kind: "unknown", requestId, ref: receipt.ref, at: receipt.at, reason: "not_in_ledger" } };
      }
      opens.set(requestId, { fingerprint });
      return { kind: "new" };
    },
    /**
     * The open finished: a tab (kept, bound, until forgetTab) or a refusal (final). alive is false when the tab was
     * closed before the open settled (review P2 on 31aea68): the open is still recorded as dispatched, but no dead ref
     * is kept for replay; a repeat answers unknown and opens nothing.
     */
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
    /** The tab an earlier openAgentTab with this requestId opened, while that tab lives. */
    openFor(requestId: string): AgentTabRef | null {
      return opens.get(requestId)?.ref ?? null;
    },
    /** Per client, the highest seq this ledger ever reserved (the tombstone dropThread keeps). */
    spent(): ReadonlyMap<string, number> {
      return highestReserved;
    },
    /** The tab closed: its open request no longer replays; the id stays spent (high-water / receipts). */
    forgetTab(tabId: string): void {
      for (const [requestId, open] of opens) if (open.ref?.tabId === tabId) opens.delete(requestId);
    },
  };
}

/**
 * The desktop's receipt ledger: one per desktop process (it outlives a port, so receipt() answers after a lost
 * channel), kept per thread (review P2 on c29c7e5): a thread sees only its own receipts and ids, and fills only its
 * own limit, so one thread can neither read nor evict another's.
 */
export function createReceiptLedger(epoch: string, limitPerThread = 1024) {
  const threads = new Map<string, ReturnType<typeof createThreadLedger>>();
  // Per dropped thread, each client's highest spent seq (review P2 on c3b4b5f): a later forThread starts from it, so
  // an id spent before the drop answers unknown and never dispatches again.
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
    /** The thread is gone: its receipts go; its spent ids stay spent (tombstone). */
    dropThread(threadId: string): void {
      const ledger = threads.get(threadId);
      if (ledger === undefined) return;
      ledger.close();
      tombstones.set(threadId, new Map(ledger.spent()));
      threads.delete(threadId);
    },
  };
}

/**
 * Thrown by a tab source when the caller's deadline passed after waiting (leaveBusyPage) but before the browser
 * was told anything: the port answers refused "expired" (nothing sent).
 */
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
