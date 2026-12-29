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

export interface PanelScope {
  readonly threadId?: string;
  readonly machine?: MachineRef;
}
export interface WatchError {
  readonly code: string;
  readonly message: string;
}
export interface SubscriptionWatch {
  subId: string | null;
}
export interface WatchRegistry<W extends SubscriptionWatch> {
  readonly watches: Set<W>;
  readonly subs: Map<string, W>;
}
export interface WatchLifecyclePort {
  readonly isOpen: () => boolean;
  readonly send: (frame: ClientFrame) => void;
  readonly nextSubId: (prefix: string) => string;
}
export interface PanelGate {
  readonly remotePanels: boolean;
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
  readonly machine?: MachineRef | null;
  readonly surface?: PreviewFrameSurface;
  readonly tabId?: ScreenRelayTabId;
  readonly bundleId?: string;
  readonly target?: string;
  readonly maxWidth?: number;
  readonly frameIntervalMs?: number;
  readonly frameCap?: PreviewFrameCap;
}
export interface PreviewFrameWatch extends PreviewFrameSubscribeInput, SubscriptionWatch {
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

export function remotePanelAllows(scope: PanelScope, gate: PanelGate, onError?: (error: WatchError) => void): boolean {
  if (!scope.machine || gate.remotePanels) return true;
  if (gate.remotePanelsSupported === false) {
    const err = gate.outdatedError(scope.machine);
    onError?.({ code: err.reason, message: err.message });
  }
  return false;
}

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

export function stopComputerUseBody(reason?: string): BodyOf<"stop_computer_use"> {
  return { type: "stop_computer_use", ...(reason !== undefined && reason.trim().length > 0 ? { reason } : {}) };
}
export function listDesktopAppsBody(threadId?: ThreadId): BodyOf<"list_desktop_apps"> {
  return { type: "list_desktop_apps", ...(threadId !== undefined ? { threadId } : {}) };
}
export function keybindingsSaveBody(
  rules: ReadonlyArray<KeybindingEntry>,
  options?: { readonly ifAbsent?: boolean },
): BodyOf<"keybindings_save"> {
  return { type: "keybindings_save", rules: rules.map((rule) => ({ ...rule })), ...(options?.ifAbsent === true ? { ifAbsent: true } : {}) };
}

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
export function liveViewControlOf(result: CommandResult): LiveViewControlState | null {
  return result.ok ? (result.value?.liveViewControl ?? null) : null;
}
export function liveViewRemoteGuardBody(action: LiveViewRemoteGuardAction): BodyOf<"live_view_remote_guard"> {
  return { type: "live_view_remote_guard", action };
}
export function liveViewRemoteOf(result: CommandResult): LiveViewRemoteState | null {
  return result.ok ? (result.value?.liveViewRemote ?? null) : null;
}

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
