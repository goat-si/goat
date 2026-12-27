// Pure command builders and subscription lifecycles behind HostClient's watches layer: computer use, keybindings,
// pull request / VCS status / VCS branch / preview frame subscriptions and live view control. Web
// (apps/web/src/host/client/watches.ts) plugs its socket and registries in through the ports below; the phone runtime
// can use the same builders. No DOM, React, Electron or React Native.
import type {
  ClientFrame,
  GitStatusResult,
  KeybindingEntry,
  LiveViewControlState,
  LiveViewInputEvent,
  LiveViewRemoteGuardAction,
  LiveViewRemoteState,
  MachineRef,
  PreviewFrameEvent,
  PreviewFrameCap,
  PreviewFrameSurface,
  PullRequestDetail,
  PullRequestRef,
  ScreenRelayTabId,
  ThreadId,
  VcsStatusUpdateKind,
} from "@goat2/contracts-rs";
import type { ThreadTarget } from "./threadCommands.ts";
import type { CommandResult, FrameOf } from "./wire.ts";

type BodyOf<T extends ClientFrame["type"]> = Omit<FrameOf<ClientFrame, T>, "reqId" | "clientRequestId">;

/** A thread or machine scope after the platform resolved a thread key (raw id + optional machine). */
export interface PanelScope {
  readonly threadId?: string;
  readonly machine?: MachineRef;
}
export interface WatchError {
  readonly code: string;
  readonly message: string;
}
/** A watch the platform keeps across reconnects; subId is the live wire subscription, null while none. */
export interface SubscriptionWatch {
  subId: string | null;
}
/** Every watch of one kind, and the live ones by subId (the frame handler routes pushes through subs). */
export interface WatchRegistry<W extends SubscriptionWatch> {
  readonly watches: Set<W>;
  readonly subs: Map<string, W>;
}
/** The socket side of a watch: whether it is open, fire-and-forget frames and fresh subscription ids. */
export interface WatchLifecyclePort {
  readonly isOpen: () => boolean;
  readonly send: (frame: ClientFrame) => void;
  readonly nextSubId: (prefix: string) => string;
}
/** host_status.remotePanels: whether another machine's Files/terminal/Git panels route through this host. */
export interface PanelGate {
  readonly remotePanels: boolean;
  /** null/undefined until host_status answers; false on a host that does not route them. */
  readonly remotePanelsSupported: boolean | null | undefined;
  readonly outdatedError: (machine: MachineRef) => { readonly reason: string; readonly message: string };
}

export interface PullRequestWatch extends SubscriptionWatch, PanelScope {
  readonly cwd: string;
  readonly pullRequest: PullRequestRef;
  readonly cb: (detail: PullRequestDetail) => void;
  readonly onError?: (error: WatchError) => void;
}
export interface VcsStatusUpdateEvent {
  readonly cwd: string;
  readonly revision: number;
  readonly updateKind?: VcsStatusUpdateKind;
  readonly status: GitStatusResult;
  readonly machine?: MachineRef;
}
export interface VcsBranchUpdateEvent {
  readonly cwd: string;
  readonly refName: string | null;
  readonly isRepo: boolean;
  readonly machine?: MachineRef;
}
export interface VcsStatusWatch extends SubscriptionWatch, PanelScope {
  readonly cwd: string;
  readonly includePr?: boolean;
  readonly includeBranchChanges?: boolean;
  readonly cb: (event: VcsStatusUpdateEvent) => void;
  readonly onError?: (error: WatchError) => void;
}
export interface VcsBranchWatch extends SubscriptionWatch, PanelScope {
  readonly cwd: string;
  readonly cb: (event: VcsBranchUpdateEvent) => void;
  readonly onError?: (error: WatchError) => void;
}
export interface PreviewFrameSubscribeInput {
  readonly threadId: ThreadId;
  /** The thread's machine when the caller knows it (a remote card); otherwise resolved from the thread. */
  readonly machine?: MachineRef | null;
  /** Live surface to watch ("desktop" default when absent, or "browser"). */
  readonly surface?: PreviewFrameSurface;
  /** Optional browser tab id when surface === "browser"; absent watches the thread's active tab. */
  readonly tabId?: ScreenRelayTabId;
  readonly bundleId?: string;
  readonly target?: string;
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
  /** Browser frames wider than 960 px; an older host ignores it and keeps that limit. */
  readonly frameCap?: PreviewFrameCap;
}
export interface PreviewFrameWatch extends PreviewFrameSubscribeInput, SubscriptionWatch {
  /** Set for a thread on another machine: subscribed there only while this host relays (remotePreview). */
  readonly remoteMachine: MachineRef | null;
  readonly cb: (event: PreviewFrameEvent) => void;
  readonly onDisconnect?: () => void;
}
export interface LiveViewTargetInput {
  readonly threadId: ThreadId;
  readonly machine?: MachineRef | null;
  readonly surface: PreviewFrameSurface;
  readonly tabId?: ScreenRelayTabId;
}
export interface LiveViewNavigateInput {
  readonly threadId: ThreadId;
  readonly machine?: MachineRef | null;
  readonly tabId?: ScreenRelayTabId;
  readonly url: string;
  readonly openNewTab?: boolean;
}

/** live_view_close_tab: the person closed a host-served Browser tab (the live view of the thread's machine). */
export interface LiveViewCloseTabInput {
  readonly threadId: ThreadId;
  readonly machine?: MachineRef | null;
  readonly tabId: ScreenRelayTabId;
}

const scopeFields = (scope: PanelScope): PanelScope => ({
  ...(scope.threadId !== undefined ? { threadId: scope.threadId } : {}),
  ...(scope.machine !== undefined ? { machine: scope.machine } : {}),
});
const errorField = <E>(onError: E | undefined) => (onError !== undefined ? { onError } : {});

/**
 * Keeps a watch registered for its lifetime: subscribes now while the socket is open (the platform resubscribes every
 * registered watch on reconnect), and the returned release forgets it, unsubscribing a live subscription while open.
 */
export function attachWatch<W extends SubscriptionWatch>(
  registry: WatchRegistry<W>,
  watch: W,
  port: WatchLifecyclePort,
  subscribe: (watch: W) => void,
): () => void {
  registry.watches.add(watch);
  if (port.isOpen()) subscribe(watch);
  return () => {
    registry.watches.delete(watch);
    if (watch.subId === null) return;
    registry.subs.delete(watch.subId);
    if (port.isOpen()) port.send({ type: "unsubscribe", subId: watch.subId });
    watch.subId = null;
  };
}

/** True when a scope may subscribe now. A remote scope on a host without remotePanels waits (nothing sent) and, once
 * the host said it never will, reports the outdated host through onError. */
export function remotePanelAllows(scope: PanelScope, gate: PanelGate, onError?: (error: WatchError) => void): boolean {
  if (!scope.machine || gate.remotePanels) return true;
  if (gate.remotePanelsSupported === false) {
    const err = gate.outdatedError(scope.machine);
    onError?.({ code: err.reason, message: err.message });
  }
  return false;
}

/** Opens one wire subscription for a watch: a fresh subId recorded in registry.subs, then the frame. */
export function openWatchSubscription<W extends SubscriptionWatch>(
  registry: WatchRegistry<W>,
  watch: W,
  port: WatchLifecyclePort,
  prefix: string,
  frame: (subId: string) => ClientFrame,
): void {
  const subId = port.nextSubId(prefix);
  watch.subId = subId;
  registry.subs.set(subId, watch);
  port.send(frame(subId));
}

/** openWatchSubscription behind the remote panel gate (pull request, VCS status and VCS branch watches). */
export function subscribePanelWatch<W extends SubscriptionWatch & { readonly onError?: (error: WatchError) => void }>(
  registry: WatchRegistry<W>,
  watch: W,
  port: WatchLifecyclePort,
  gate: PanelGate,
  prefix: string,
  scope: PanelScope,
  frame: (subId: string) => ClientFrame,
): void {
  if (!remotePanelAllows(scope, gate, watch.onError)) return;
  openWatchSubscription(registry, watch, port, prefix, frame);
}

export function createPullRequestWatch(
  input: { readonly cwd: string; readonly pullRequest: PullRequestRef },
  scope: PanelScope,
  cb: (detail: PullRequestDetail) => void,
  onError?: (error: WatchError) => void,
): PullRequestWatch {
  return { cwd: input.cwd, pullRequest: input.pullRequest, ...scopeFields(scope), subId: null, cb, ...errorField(onError) };
}
export function pullRequestSubscribeFrame(subId: string, watch: PullRequestWatch, scope: PanelScope): ClientFrame {
  return { type: "subscribe_pull_request", subId, cwd: watch.cwd, pullRequest: watch.pullRequest, ...scopeFields(scope) };
}

export function createVcsStatusWatch(
  input: { readonly cwd: string; readonly includePr?: boolean; readonly includeBranchChanges?: boolean },
  scope: PanelScope,
  cb: (event: VcsStatusUpdateEvent) => void,
  onError?: (error: WatchError) => void,
): VcsStatusWatch {
  return { cwd: input.cwd, ...vcsStatusFlags(input), ...scopeFields(scope), subId: null, cb, ...errorField(onError) };
}
const vcsStatusFlags = (input: { readonly includePr?: boolean; readonly includeBranchChanges?: boolean }) => ({
  ...(input.includePr !== undefined ? { includePr: input.includePr } : {}),
  ...(input.includeBranchChanges !== undefined ? { includeBranchChanges: input.includeBranchChanges } : {}),
});
export function vcsStatusSubscribeFrame(subId: string, watch: VcsStatusWatch, scope: PanelScope): ClientFrame {
  return { type: "subscribe_vcs_status", subId, cwd: watch.cwd, ...vcsStatusFlags(watch), ...scopeFields(scope) };
}

export function createVcsBranchWatch(
  input: { readonly cwd: string },
  scope: PanelScope,
  cb: (event: VcsBranchUpdateEvent) => void,
  onError?: (error: WatchError) => void,
): VcsBranchWatch {
  return { cwd: input.cwd, ...scopeFields(scope), subId: null, cb, ...errorField(onError) };
}
export function vcsBranchSubscribeFrame(subId: string, watch: VcsBranchWatch, scope: PanelScope): ClientFrame {
  return { type: "subscribe_vcs_branch", subId, cwd: watch.cwd, ...scopeFields(scope) };
}

const previewOptions = (input: PreviewFrameSubscribeInput) => ({
  ...(input.surface !== undefined ? { surface: input.surface } : {}),
  ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
  ...(input.bundleId !== undefined ? { bundleId: input.bundleId } : {}),
  ...(input.target !== undefined ? { target: input.target } : {}),
  ...(input.maxWidth !== undefined ? { maxWidth: input.maxWidth } : {}),
  ...(input.frameIntervalMs !== undefined ? { frameIntervalMs: input.frameIntervalMs } : {}),
  ...(input.frameCap !== undefined ? { frameCap: input.frameCap } : {}),
});
/** A preview frame watch on the resolved thread: a thread on another machine is captured there and relayed. */
export function createPreviewFrameWatch(
  input: PreviewFrameSubscribeInput,
  target: ThreadTarget,
  cb: (event: PreviewFrameEvent) => void,
  onDisconnect?: () => void,
): PreviewFrameWatch {
  return {
    threadId: target.threadId,
    remoteMachine: target.machine ?? null,
    ...previewOptions(input),
    subId: null,
    cb,
    ...(onDisconnect ? { onDisconnect } : {}),
  };
}
export function previewFramesSubscribeFrame(subId: string, watch: PreviewFrameWatch): ClientFrame {
  return {
    type: "subscribe_preview_frames",
    subId,
    threadId: watch.threadId,
    ...(watch.remoteMachine ? { machine: watch.remoteMachine } : {}),
    ...previewOptions(watch),
  };
}

/** stop_computer_use; a blank reason is left out. */
export function stopComputerUseBody(reason?: string): BodyOf<"stop_computer_use"> {
  return { type: "stop_computer_use", ...(reason !== undefined && reason.trim().length > 0 ? { reason } : {}) };
}
/** list_desktop_apps (zero-prompt running + installed apps), optionally scoped to a thread. */
export function listDesktopAppsBody(threadId?: ThreadId): BodyOf<"list_desktop_apps"> {
  return { type: "list_desktop_apps", ...(threadId !== undefined ? { threadId } : {}) };
}
/** keybindings_save with copied rules; ifAbsent only when true (write only while the host has no file yet). */
export function keybindingsSaveBody(
  rules: ReadonlyArray<KeybindingEntry>,
  options?: { readonly ifAbsent?: boolean },
): BodyOf<"keybindings_save"> {
  return { type: "keybindings_save", rules: rules.map((rule) => ({ ...rule })), ...(options?.ifAbsent === true ? { ifAbsent: true } : {}) };
}

/** live_view_take_control / live_view_release_control on the resolved thread. */
export function liveViewControlBody<T extends "live_view_take_control" | "live_view_release_control">(
  type: T,
  target: ThreadTarget,
  input: LiveViewTargetInput,
): BodyOf<T> {
  return {
    type,
    threadId: target.threadId,
    ...(target.machine ? { machine: target.machine } : {}),
    surface: input.surface,
    ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
  } as BodyOf<T>;
}
/** live_view_navigate: open or navigate a remote/hosted browser tab from a live view. */
export function liveViewNavigateBody(
  target: ThreadTarget,
  input: LiveViewNavigateInput,
): BodyOf<"live_view_navigate"> {
  return {
    type: "live_view_navigate",
    threadId: target.threadId,
    ...(target.machine ? { machine: target.machine } : {}),
    ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
    url: input.url,
    ...(input.openNewTab !== undefined ? { openNewTab: input.openNewTab } : {}),
  };
}
/** live_view_close_tab on the resolved thread: the host closes the real tab and tells every client it closed. */
export function liveViewCloseTabBody(
  target: ThreadTarget,
  input: LiveViewCloseTabInput,
): BodyOf<"live_view_close_tab"> {
  return {
    type: "live_view_close_tab",
    threadId: target.threadId,
    ...(target.machine ? { machine: target.machine } : {}),
    tabId: input.tabId,
  };
}
/** live_view_input: one mouse/wheel/key/text/history/reload event (acknowledged by reqId, no clientRequestId). */
export function liveViewInputFrame(
  reqId: string,
  target: ThreadTarget,
  input: LiveViewTargetInput & { readonly event: LiveViewInputEvent },
): ClientFrame {
  return {
    type: "live_view_input",
    reqId,
    threadId: target.threadId,
    ...(target.machine ? { machine: target.machine } : {}),
    surface: input.surface,
    ...(input.tabId !== undefined ? { tabId: input.tabId } : {}),
    event: input.event,
  };
}
/** The authoritative control state a successful take/release answer carries, if any. */
export function liveViewControlOf(result: CommandResult): LiveViewControlState | null {
  return result.ok ? (result.value?.liveViewControl ?? null) : null;
}
/** live_view_remote_guard: read, pause, resume or cut remote viewers' control of this machine's live views. */
export function liveViewRemoteGuardBody(action: LiveViewRemoteGuardAction): BodyOf<"live_view_remote_guard"> {
  return { type: "live_view_remote_guard", action };
}
/** Remote viewers' sessions and the pause flag a successful live_view_remote_guard answer carries, if any. */
export function liveViewRemoteOf(result: CommandResult): LiveViewRemoteState | null {
  return result.ok ? (result.value?.liveViewRemote ?? null) : null;
}

/** Errors a live_view_input acknowledgement can end with before the host answers. */
export const LIVE_VIEW_DISCONNECTED_ERROR = {
  code: "unavailable",
  reason: "disconnected",
  message: "Lost the connection to the host before it answered.",
  retryable: true,
} as const;
export const LIVE_VIEW_INPUT_TIMEOUT_ERROR = {
  code: "timeout",
  reason: "client_timeout",
  message: "Timed out waiting for live view input acknowledgement.",
  retryable: true,
} as const;

/** Calls every listener with value; one that throws is reported and the rest still run. */
export function notifyListeners<T>(
  listeners: Iterable<(value: T) => void>,
  value: T,
  report: (error: unknown) => void,
): void {
  for (const listener of listeners) {
    try { listener(value); }
    catch (error) { report(error); }
  }
}
