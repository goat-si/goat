// What the automation ports need from the renderer, the tab's debugger session and the Manager, plus the thread key
// to runtime tab id mapping and the agent tab caps (split out of ./AutomationPorts.ts, which re-exports every name).
import type { ClickTargetState } from "./ClickTargetProbe.ts";
import type { DesktopPreviewDownloadRecord, DesktopPreviewTabState } from "../previewContracts.ts";
import type { ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import type { AgentInputInjectionOptions, RemoteInputEcho } from "../Input.ts";
import type { RedactedCaptureOptions } from "../Screencast.ts";
import type { DomElementProbe, DomFetchError, DomFetchOk, DomFillOutcome } from "./AutomationDomHelpers.ts";
import type { FillRefusal } from "./AutomationCredentialFill.ts";
import type { FileUploadStatus } from "./FileChooserAndInputs.ts";
import type { InPageRun } from "./AutomationPageWitness.ts";
import type { Cookies } from "./pageSecrets.ts";
import type { ObservationDraft } from "./Observation.ts";
import type { AxNode, DomSnapshot, FrameTreeNode } from "./ObservationDraftBuilder.ts";

/** Result of ensuring a live renderer window can receive agent-tab open requests (#7090). */
export type AgentTabRendererReadyResult =
  | { readonly ok: true }
  | { readonly ok: false; readonly reason: "unavailable" | "expired" | "disconnected"; readonly diagnostic: string };

/** Main -> renderer: open or close a thread's agent Browser tab (preview:agent-tab). */
export interface AgentTabRenderer {
  /**
   * Ensures a live renderer window with an active agent-tab listener exists (bootstrapping a hidden,
   * non-focus-stealing window when zero windows are open). Returns a definite refusal reason (nothing sent)
   * when no renderer can be prepared.
   */
  ensureReady?(input: { readonly requestId: string; readonly deadlineAt?: number }): Promise<AgentTabRendererReadyResult>;
  /**
   * deadlineAt (deadlineClock, P3-S): the renderer must not act past it (Manager.ts stamps it for the renderer).
   * false: the deadline had already passed, so nothing was sent to the renderer (the port answers refused expired).
   * "unavailable": no live renderer could receive the request, so nothing was sent (the port answers refused unavailable).
   */
  open(request: { readonly threadKey: string; readonly tabId: string; readonly url: string; readonly profileId?: string; readonly deadlineAt?: number }): boolean | "unavailable" | void;
  close(request: { readonly threadKey: string; readonly tabId: string; readonly deadlineAt?: number }): boolean | void;
  /** Hosts a hibernated agent tab's guest again (AutomationAgentTabSleep.ts); false as for open. */
  wake?(request: { readonly threadKey: string; readonly tabId: string; readonly deadlineAt?: number }): boolean | void;
}

/** A tab's debugger session (the shared ControlSession), as the lease sees it. */
export interface AutomationCdpSession {
  send(method: string, params: Record<string, unknown>, frameId?: string): Promise<unknown>;
  onEvent(listener: (method: string, params: unknown) => void): () => void;
  onDetach(listener: () => void): () => void;
  /** DevTools holds (or is opening on) the guest. */
  devtoolsOpen(): boolean;
}

/** What observe() reads from a tab (internal debugger calls; see ObservationDraftBuilder.ts). */
export interface ObserveSources {
  readonly snapshot: DomSnapshot;
  readonly ax: ReadonlyArray<AxNode>;
  readonly frameTree: FrameTreeNode;
  readonly title: string;
  readonly cookies: Cookies;
  /** Explicit completeness evidence required for automatic owner metadata. */
  readonly cookiesComplete?: boolean;
  readonly metadataSourcesComplete?: boolean;
  /** CSS layout viewport dimensions for offscreen state detection. */
  readonly viewport?: { readonly width: number; readonly height: number };
  /** Optional OOPIF stitcher wired to collectSafeOopifObservations (BD-201). */
  readonly stitchOopifs?: (baseDraft: ObservationDraft) => Promise<{
    readonly draft: ObservationDraft;
    readonly sensitiveValues: ReadonlyArray<string>;
    readonly cookies?: Cookies;
  }>;
}

/** The Manager surface the port needs (runtime tab ids). */
export interface AutomationTabSource {
  observeSources(runtimeTabId: string): Promise<ObserveSources | "devtools_open" | "unavailable" | null>;
  readCookies?(runtimeTabId: string): Promise<Cookies | null>;
  cdp(runtimeTabId: string): Promise<AutomationCdpSession | "devtools_open" | "unavailable" | null>;
  state(runtimeTabId: string): DesktopPreviewTabState | null;
  subscribe(listener: (runtimeTabId: string, state: DesktopPreviewTabState) => void): () => void;
  /** Runtime ids of every Browser tab this desktop holds now, whoever opened it. */
  listLiveTabs?(): ReadonlyArray<string>;
  /** Unfreezes and unthrottles the page of a tab the agent just claimed. */
  wakeGuest?(runtimeTabId: string): Promise<void>;
  /** The agent let go of the tab: shows the person the dialogs its page still waits on. */
  giveDialogsBack?(runtimeTabId: string): void;
  /** The agent let go of the tab and its page is clear: the person's zoom and the hidden state apply again. */
  restoreForPerson?(runtimeTabId: string): void;
  noteRemoteInput?(runtimeTabId: string, echo: RemoteInputEcho): ((succeeded: boolean) => void) | void;
  /** Marks pointer input of a person on another machine while it goes out (preview/backgroundPointerGuard.ts). */
  withRemotePointerInput?<T>(runtimeTabId: string, run: () => Promise<T>): Promise<T>;
  withAgentInputInjection?<T>(runtimeTabId: string, run: () => Promise<T>, options?: AgentInputInjectionOptions): Promise<T>;
  isIncidentalHumanInput?(runtimeTabId: string): boolean;
  isExplicitHumanTakeover?(runtimeTabId: string): boolean;
  /** `admit` throws when the input may no longer go out; it runs right before the guest receives it. */
  dispatchDirectInput?(runtimeTabId: string, method: string, params: Record<string, unknown>, admit?: () => void): Promise<boolean>;
  answerJavaScriptDialog?(runtimeTabId: string, answer: { readonly accept: boolean; readonly promptText?: string }): boolean;
  hasOpenDialog?(runtimeTabId: string): boolean; waitForDialogOpen?(runtimeTabId: string): { readonly promise: Promise<{ readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string }>; readonly cancel: () => void };
  /** Resolves once no dialog holds the page; window.prompt() closes without a Page.javascriptDialogClosed event. */
  waitForDialogClosed?(runtimeTabId: string): { readonly promise: Promise<void>; readonly cancel: () => void };
  observedDialog?(runtimeTabId: string): { readonly seq?: number; readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string } | null;
  recentAlerts?(runtimeTabId: string): ReadonlyArray<string>;
  scrollByAt?(runtimeTabId: string, input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number; readonly frameId?: string }): Promise<"ok" | "devtools_open" | "unavailable" | null>;
  /** Offsets of the scrollable container under a point (see scrollOffsetsAtPointViaCdp). */
  scrollOffsetsAt?(runtimeTabId: string, point: { readonly x: number; readonly y: number; readonly frameId?: string }): Promise<{ readonly left: number; readonly top: number } | "devtools_open" | "unavailable" | null>;
  /**
   * deadlineAt: throw DispatchExpiredError instead of acting once it has passed (checked right before acting), and the
   * same when held() says that the agent no longer holds the tab.
   */
  navigate(runtimeTabId: string, url: string, deadlineAt?: number, held?: () => boolean): Promise<void>;
  goBack(runtimeTabId: string, deadlineAt?: number, held?: () => boolean): Promise<void>;
  goForward(runtimeTabId: string, deadlineAt?: number, held?: () => boolean): Promise<void>;
  /**
   * The guest reloads itself (webContents.reload / reloadIgnoringCache) and the promise waits for the commit. Never a CDP
   * Page.reload: on a <webview> guest that reloads the embedding window and destroys the guest.
   */
  reload?(runtimeTabId: string, ignoreCache: boolean, deadlineAt?: number, held?: () => boolean): Promise<void>;
  /** Redacted PNG/JPEG capture through CaptureRedaction (in-memory, no disk write). */
  captureRedactedPng?(runtimeTabId: string, options?: RedactedCaptureOptions): Promise<{ readonly png: Uint8Array; readonly width: number; readonly height: number; readonly cssWidth?: number; readonly cssHeight?: number; readonly dpr?: number; readonly pageScaleFactor?: number; readonly visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number }; readonly source?: import("../screencastCrop.ts").CaptureSource; readonly mimeType?: "image/png" | "image/jpeg" } | { readonly refused: "redaction_refused"; readonly diagnostic: import("../ManagerErrors.ts").CaptureRefusalDiagnostic } | "devtools_open" | "redaction_refused" | "transient_frame_navigation" | "capture_timeout" | "capture_surface_unavailable" | "unavailable" | null>;
  /** The paired person's own live frame (LiveFrameCapture.ts): the guest's pixels as a bounded JPEG, no CaptureRedaction. */
  captureLiveJpeg?(runtimeTabId: string, options: { readonly maxWidth: number; readonly quality: number; readonly maxBytes: number; readonly dpr?: number; readonly deadlineAt?: number }): Promise<{ readonly jpeg: Uint8Array; readonly width: number; readonly height: number; readonly cssWidth?: number; readonly cssHeight?: number } | "image_too_large" | "capture_timeout" | "capture_surface_unavailable" | "unavailable" | null>;
  /** Safe internal DOM/action helpers gated by Manager.sessionFor. */
  querySelector?(runtimeTabId: string, selector: string): Promise<{ readonly backendNodeId: number | null } | "devtools_open" | "unavailable" | null>;
  settleAfterScroll?(runtimeTabId: string, frameId?: string): Promise<void>;
  uploadFiles?(runtimeTabId: string, backendNodeId: number, files: ReadonlyArray<string>, frameId?: string, deadlineAt?: number, directory?: boolean): Promise<FileUploadStatus | "devtools_open" | null>;
  classifyEditableInput?(runtimeTabId: string, backendNodeId?: number, frameId?: string): Promise<"specialized" | "rich_editor" | "native_textarea" | "native_input" | "field_mismatch" | "devtools_open" | "unavailable" | null>;
  setSpecializedInputValue?(runtimeTabId: string, backendNodeId: number, value: string, frameId?: string): Promise<"ok" | "not_specialized" | "field_mismatch" | "unknown_after_effect" | "devtools_open" | "unavailable" | null>;
  selectOption?(runtimeTabId: string, backendNodeId: number, opts: { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly frameId?: string }): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "unknown_after_effect" | "devtools_open" | "unavailable" | null>;
  selectTextInNode?(runtimeTabId: string, backendNodeId: number, opts: { readonly text: string; readonly occurrence?: number; readonly prefix?: string; readonly suffix?: string; readonly selection?: "text" | "cursor_before" | "cursor_after"; readonly frameId?: string }): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null>;
  /** readOnly: V8's side-effect check proved the expression changed nothing (ReadOnlyEvaluate.ts). */
  evaluateExpression?(runtimeTabId: string, expression: string, timeoutMs: number): Promise<{ readonly value: unknown; readonly readOnly?: true } | { readonly error: "evaluation_failed"; readonly syntaxError: boolean } | "devtools_open" | "unavailable" | "expired" | null>;
  fetchInTab?(runtimeTabId: string, url: string, opts: { readonly format?: "markdown" | "text"; readonly timeoutMs: number }): Promise<DomFetchOk | DomFetchError | "params_not_allowed" | "devtools_open" | "unavailable" | "expired" | null>;
  mainFrameLoaderId?(runtimeTabId: string): Promise<string | null>;
  mainFrameHistoryEntryId?(runtimeTabId: string): Promise<number | null>;
  matchElementValue?(runtimeTabId: string, backendNodeId: number, expectedValue: string, frameId?: string): Promise<{ readonly matches: boolean } | "redaction_refused" | "devtools_open" | "unavailable" | null>;
  probeElementState?(runtimeTabId: string, backendNodeId: number, frameId?: string): Promise<DomElementProbe | "devtools_open" | "unavailable" | null>;
  /** Awaits an expression in the main frame's isolated world (AutomationPageWitness.ts): the in-page wait and action witness. */
  runInPage?(runtimeTabId: string, expression: string, timeoutMs: number): Promise<InPageRun>;
  probeDraggableAtPoint?(runtimeTabId: string, x: number, y: number, timeoutMs?: number): Promise<{ readonly draggable: boolean; readonly text: string } | "devtools_open" | "unavailable" | null>;
  /** Read-only pre-click hit test (ClickTargetProbe.ts); point is in the target frame's viewport, else the node's center. */
  probeClickTarget?(runtimeTabId: string, backendNodeId: number, opts?: { readonly frameId?: string; readonly point?: { readonly x: number; readonly y: number } }): Promise<ClickTargetState | "devtools_open" | "unavailable" | null>;
  scrollClearOfSticky?(runtimeTabId: string, backendNodeId: number, frameId?: string): Promise<boolean | "devtools_open" | "unavailable" | null>;
  fillSecretField?(runtimeTabId: string, backendNodeId: number | undefined, value: string, expectedOrigin: string, kind?: "secret" | "one_time_code", frameId?: string): Promise<"ok" | FillRefusal>;
  fillLoginFields?(runtimeTabId: string, backendNodeId: number | undefined, credentials: { readonly username?: string; readonly password?: string }, expectedOrigin: string, frameId?: string): Promise<DomFillOutcome | FillRefusal>;
  fillCardFields?(runtimeTabId: string, backendNodeId: number | undefined, card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string }, expectedOrigin: string, frameId?: string): Promise<DomFillOutcome | FillRefusal>;
  listPopups?(openerTabId?: string): ReadonlyArray<ManagedPopupTabRecord>;
  /** Browser 4.1: the registered partition the tab's guest runs in (profile readback), and whether one is registered. */
  guestPartition?(runtimeTabId: string): string | null;
  hasPartition?(partition: string): boolean;
  /** Browser 4.1: the download records of the tab's guest (agent tabs save headless). */
  downloadsFor?(runtimeTabId: string): ReadonlyArray<DesktopPreviewDownloadRecord>;
  getPopup?(popupTabId: string): ManagedPopupTabRecord | undefined;
  adoptPopup?(popupTabId: string): boolean;
  /** Electron WebContents zoom accessor for normalizing zoom=1 before viewport resize. */
  zoomControl?(runtimeTabId: string): { getZoomFactor(): number; setZoomFactor(factor: number): void } | null;
}

/** The scoped thread key's parts, or null (the same split as the web's parseScopedThreadKey). */
export function parseThreadKey(threadKey: string): { readonly environmentId: string; readonly threadId: string } | null {
  const at = threadKey.indexOf(":");
  if (at <= 0 || at >= threadKey.length - 1) return null;
  return { environmentId: threadKey.slice(0, at), threadId: threadKey.slice(at + 1) };
}

/** The desktop tab id the web gives a thread's Browser tab (v1 previewRuntimeTabId with no server epoch). */
export function runtimeTabIdFor(threadKey: string, tabId: string): string | null {
  const parsed = parseThreadKey(threadKey);
  return parsed ? JSON.stringify([parsed.environmentId, parsed.threadId, null, tabId]) : null;
}

/** Agent tabs per thread and per desktop process (review P2 on ba281b4: each one starts a page process at once). */
export const MAX_AGENT_TABS_PER_THREAD = 6;
export const MAX_AGENT_TABS = 24;
