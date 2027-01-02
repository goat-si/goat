import type { ClickTargetState } from "./ClickTargetProbe.ts";
import type { ActionProbeOptions } from "./AutomationWitnessActions.ts";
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

export type AgentTabRendererReadyResult =
  | { readonly ok: true }
  | { readonly ok: false; readonly reason: "unavailable" | "expired" | "disconnected"; readonly diagnostic: string };

export interface AgentTabRenderer {
  ensureReady?(input: { readonly requestId: string; readonly deadlineAt?: number }): Promise<AgentTabRendererReadyResult>;
  /** false: expired (nothing sent); "unavailable": no live renderer (nothing sent). */
  open(request: { readonly threadKey: string; readonly tabId: string; readonly url: string; readonly profileId?: string; readonly deadlineAt?: number }): boolean | "unavailable" | void;
  close(request: { readonly threadKey: string; readonly tabId: string; readonly deadlineAt?: number }): boolean | void;
  wake?(request: { readonly threadKey: string; readonly tabId: string; readonly deadlineAt?: number }): boolean | void;
}

export interface AutomationCdpSession {
  send(method: string, params: Record<string, unknown>, frameId?: string): Promise<unknown>;
  onEvent(listener: (method: string, params: unknown) => void): () => void;
  onDetach(listener: () => void): () => void;
  devtoolsOpen(): boolean;
}

export interface ObserveSources {
  readonly snapshot: DomSnapshot;
  readonly ax: ReadonlyArray<AxNode>;
  readonly frameTree: FrameTreeNode;
  readonly title: string;
  readonly cookies: Cookies;
  readonly cookiesComplete?: boolean;
  readonly metadataSourcesComplete?: boolean;
  readonly viewport?: { readonly width: number; readonly height: number };
  readonly stitchOopifs?: (baseDraft: ObservationDraft) => Promise<{
    readonly draft: ObservationDraft;
    readonly sensitiveValues: ReadonlyArray<string>;
    readonly cookies?: Cookies;
  }>;
}

/** One call of the page script that replaces or pastes text, or says what takes the text at a canvas. Without a node it is about what has the keyboard. "set" is a
 * replace that writes a secret field too, and first is the part of the text that goes in with the first input. */
export interface FieldStep { readonly op: "replace" | "paste" | "set" | "canvas"; readonly key: string; readonly phase: "looks" | "marks" | "going" | "paste" | "took" | "ends" | "before" | "after" | "holds"; readonly text: string; readonly first?: string; readonly html?: boolean; readonly frameId?: string }
export interface AutomationTabSource {
  observeSources(runtimeTabId: string): Promise<ObserveSources | "devtools_open" | "unavailable" | null>;
  readCookies?(runtimeTabId: string): Promise<Cookies | null>;
  cdp(runtimeTabId: string): Promise<AutomationCdpSession | "devtools_open" | "unavailable" | null>;
  state(runtimeTabId: string): DesktopPreviewTabState | null;
  subscribe(listener: (runtimeTabId: string, state: DesktopPreviewTabState) => void): () => void;
  listLiveTabs?(): ReadonlyArray<string>;
  wakeGuest?(runtimeTabId: string): Promise<void>;
  giveDialogsBack?(runtimeTabId: string): void;
  restoreForPerson?(runtimeTabId: string): void;
  noteRemoteInput?(runtimeTabId: string, echo: RemoteInputEcho): ((succeeded: boolean) => void) | void;
  withRemotePointerInput?<T>(runtimeTabId: string, run: () => Promise<T>): Promise<T>;
  withAgentInputInjection?<T>(runtimeTabId: string, run: () => Promise<T>, options?: AgentInputInjectionOptions): Promise<T>;
  isIncidentalHumanInput?(runtimeTabId: string): boolean;
  isHumanEpisodeScrollOnly?(runtimeTabId: string): boolean;
  yieldTab?(runtimeTabId: string): void;
  isExplicitHumanTakeover?(runtimeTabId: string): boolean;
  dispatchDirectInput?(runtimeTabId: string, method: string, params: Record<string, unknown>, admit?: () => void): Promise<boolean>;
  answerJavaScriptDialog?(runtimeTabId: string, answer: { readonly accept: boolean; readonly promptText?: string }): boolean;
  hasOpenDialog?(runtimeTabId: string): boolean; waitForDialogOpen?(runtimeTabId: string): { readonly promise: Promise<{ readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string }>; readonly cancel: () => void };
  /** Resolves once no dialog holds the page (window.prompt() closes without emitting Page.javascriptDialogClosed). */
  waitForDialogClosed?(runtimeTabId: string): { readonly promise: Promise<void>; readonly cancel: () => void };
  observedDialog?(runtimeTabId: string): { readonly seq?: number; readonly type: "alert" | "confirm" | "prompt" | "beforeunload"; readonly message: string } | null;
  recentAlerts?(runtimeTabId: string): ReadonlyArray<string>;
  scrollByAt?(runtimeTabId: string, input: { readonly x: number; readonly y: number; readonly deltaX: number; readonly deltaY: number; readonly frameId?: string }): Promise<"ok" | "devtools_open" | "unavailable" | null>;
  scrollOffsetsAt?(runtimeTabId: string, point: { readonly x: number; readonly y: number; readonly frameId?: string }): Promise<{ readonly left: number; readonly top: number } | "devtools_open" | "unavailable" | null>;
  navigate(runtimeTabId: string, url: string, deadlineAt?: number, held?: () => boolean): Promise<void>;
  goBack(runtimeTabId: string, deadlineAt?: number, held?: () => boolean): Promise<void>;
  goForward(runtimeTabId: string, deadlineAt?: number, held?: () => boolean): Promise<void>;
  /** Reloads via guest webContents (never CDP Page.reload, which destroys <webview> guests). */
  reload?(runtimeTabId: string, ignoreCache: boolean, deadlineAt?: number, held?: () => boolean): Promise<void>;
  captureRedactedPng?(runtimeTabId: string, options?: RedactedCaptureOptions): Promise<{ readonly png: Uint8Array; readonly width: number; readonly height: number; readonly cssWidth?: number; readonly cssHeight?: number; readonly dpr?: number; readonly pageScaleFactor?: number; readonly visualViewport?: { readonly offsetX: number; readonly offsetY: number; readonly scale: number; readonly width: number; readonly height: number }; readonly source?: import("../screencastCrop.ts").CaptureSource; readonly mimeType?: "image/png" | "image/jpeg" } | { readonly refused: "redaction_refused"; readonly diagnostic: import("../ManagerErrors.ts").CaptureRefusalDiagnostic } | "devtools_open" | "redaction_refused" | "transient_frame_navigation" | "capture_timeout" | "capture_surface_unavailable" | "unavailable" | null>;
  captureLiveJpeg?(runtimeTabId: string, options: { readonly maxWidth: number; readonly quality: number; readonly maxBytes: number; readonly dpr?: number; readonly deadlineAt?: number }): Promise<{ readonly jpeg: Uint8Array; readonly width: number; readonly height: number; readonly cssWidth?: number; readonly cssHeight?: number } | "image_too_large" | "capture_timeout" | "capture_surface_unavailable" | "unavailable" | null>;
  querySelector?(runtimeTabId: string, selector: string): Promise<{ readonly backendNodeId: number | null } | "devtools_open" | "unavailable" | null>;
  settleAfterScroll?(runtimeTabId: string, frameId?: string): Promise<void>;
  uploadFiles?(runtimeTabId: string, backendNodeId: number, files: ReadonlyArray<string>, frameId?: string, deadlineAt?: number, directory?: boolean): Promise<FileUploadStatus | "devtools_open" | null>;
  classifyEditableInput?(runtimeTabId: string, backendNodeId?: number, frameId?: string): Promise<"specialized" | "rich_editor" | "native_textarea" | "native_input" | "canvas" | "field_mismatch" | "devtools_open" | "unavailable" | null>;
  setSpecializedInputValue?(runtimeTabId: string, backendNodeId: number, value: string, frameId?: string): Promise<"ok" | "not_specialized" | "field_mismatch" | "unknown_after_effect" | "devtools_open" | "unavailable" | null>;
  selectOption?(runtimeTabId: string, backendNodeId: number, opts: { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly index?: number; readonly frameId?: string; readonly admit?: () => boolean }): Promise<"ok" | "field_mismatch" | "ambiguous_option" | "params_not_allowed" | "unknown_after_effect" | "devtools_open" | "unavailable" | null>;
  fieldStep?(runtimeTabId: string, backendNodeId: number | undefined, step: FieldStep): Promise<string | null>;
  selectTextInNode?(runtimeTabId: string, backendNodeId: number, opts: { readonly text: string; readonly occurrence?: number; readonly prefix?: string; readonly suffix?: string; readonly selection?: "text" | "cursor_before" | "cursor_after"; readonly frameId?: string }): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "devtools_open" | "unavailable" | null>;
  evaluateExpression?(runtimeTabId: string, expression: string, timeoutMs: number): Promise<{ readonly value: unknown; readonly readOnly?: true } | { readonly error: "evaluation_failed"; readonly syntaxError: boolean } | "devtools_open" | "unavailable" | "expired" | null>;
  fetchInTab?(runtimeTabId: string, url: string, opts: { readonly format?: "markdown" | "text"; readonly timeoutMs: number }): Promise<DomFetchOk | DomFetchError | "params_not_allowed" | "devtools_open" | "unavailable" | "expired" | null>;
  mainFrameLoaderId?(runtimeTabId: string): Promise<string | null>;
  mainFrameHistoryEntryId?(runtimeTabId: string): Promise<number | null>;
  matchElementValue?(runtimeTabId: string, backendNodeId: number, expectedValue: string, frameId?: string): Promise<{ readonly matches: boolean } | "redaction_refused" | "devtools_open" | "unavailable" | null>;
  probeElementState?(runtimeTabId: string, backendNodeId: number, frameId?: string, focus?: ActionProbeOptions["focus"]): Promise<DomElementProbe | "devtools_open" | "unavailable" | null>;
  runInPage?(runtimeTabId: string, expression: string, timeoutMs: number): Promise<InPageRun>;
  probeDraggableAtPoint?(runtimeTabId: string, x: number, y: number, timeoutMs?: number): Promise<{ readonly draggable: boolean; readonly text: string } | "devtools_open" | "unavailable" | null>;
  probeClickTarget?(runtimeTabId: string, backendNodeId: number, opts?: { readonly frameId?: string; readonly point?: { readonly x: number; readonly y: number } }): Promise<ClickTargetState | "devtools_open" | "unavailable" | null>;
  scrollClearOfSticky?(runtimeTabId: string, backendNodeId: number, frameId?: string): Promise<boolean | "devtools_open" | "unavailable" | null>;
  fillSecretField?(runtimeTabId: string, backendNodeId: number | undefined, value: string, expectedOrigin: string, kind?: "secret" | "one_time_code", frameId?: string): Promise<"ok" | FillRefusal>;
  fillLoginFields?(runtimeTabId: string, backendNodeId: number | undefined, credentials: { readonly username?: string; readonly password?: string }, expectedOrigin: string, frameId?: string): Promise<DomFillOutcome | FillRefusal>;
  fillCardFields?(runtimeTabId: string, backendNodeId: number | undefined, card: { readonly number?: string; readonly expMonth?: string; readonly expYear?: string; readonly cvc?: string; readonly name?: string }, expectedOrigin: string, frameId?: string, mayType?: (gateway?: string) => Promise<boolean>): Promise<DomFillOutcome | FillRefusal>;
  listPopups?(openerTabId?: string): ReadonlyArray<ManagedPopupTabRecord>;
  guestPartition?(runtimeTabId: string): string | null;
  hasPartition?(partition: string): boolean;
  downloadsFor?(runtimeTabId: string): ReadonlyArray<DesktopPreviewDownloadRecord>;
  getPopup?(popupTabId: string): ManagedPopupTabRecord | undefined;
  adoptPopup?(popupTabId: string): boolean;
  zoomControl?(runtimeTabId: string): { getZoomFactor(): number; setZoomFactor(factor: number): void } | null;
  exportTabState?(
    runtimeTabId: string,
    consent: import("../StateHandoff.ts").BrowserStateConsentScope,
  ): Promise<import("../StateHandoff.ts").BrowserStatePayload>;
  importTabState?(
    runtimeTabId: string,
    consent: import("../StateHandoff.ts").BrowserStateConsentScope,
    payload: import("../StateHandoff.ts").BrowserStatePayload,
    beforeStorageNavigate?: () => Promise<string | undefined>,
  ): Promise<import("../StateHandoff.ts").BrowserStateImportReceipt>;
}

export function parseThreadKey(threadKey: string): { readonly environmentId: string; readonly threadId: string } | null {
  const at = threadKey.indexOf(":");
  if (at <= 0 || at >= threadKey.length - 1) return null;
  return { environmentId: threadKey.slice(0, at), threadId: threadKey.slice(at + 1) };
}

export function runtimeTabIdFor(threadKey: string, tabId: string): string | null {
  const parsed = parseThreadKey(threadKey);
  return parsed ? JSON.stringify([parsed.environmentId, parsed.threadId, null, tabId]) : null;
}

export const MAX_AGENT_TABS_PER_THREAD = 6;
export const MAX_AGENT_TABS = 24;
