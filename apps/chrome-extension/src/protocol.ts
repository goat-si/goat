// Wire protocol constants and strict frame contracts matching crates/goat2-host-screen/src/chrome_bridge/.

export const NATIVE_HOST_NAME = "com.goat.browser_bridge";
export const PROTOCOL_VERSION = 1;

export const MAX_HOST_FRAME_BYTES = 900_000;
export const CHUNK_THRESHOLD_BYTES = 786_432; // 768 KiB
export const MAX_CLIENT_FRAME_BYTES = 8 * 1024 * 1024; // 8 MiB
export const MAX_PRE_AUTH_FRAME_BYTES = 16 * 1024; // 16 KiB
export const MAX_CHUNK_COUNT = 12;
export const MAX_CONCURRENT_CHUNK_STREAMS = 8;
export const CHUNK_STREAM_TTL_MS = 30_000;

export const CHALLENGE_TTL_MS = 10_000;
export const MAX_CLOCK_SKEW_MS = 30_000;

export const HEARTBEAT_INTERVAL_MS = 20_000;
export const HEARTBEAT_TIMEOUT_MS = 90_000;
export const SLEEP_WAKE_JUMP_THRESHOLD_MS = 60_000;
export const SLEEP_WAKE_GRACE_MS = 15_000;

export const DEADLINE_SAFETY_MARGIN_MS = 1_000;
export const REQ_ID_LRU_CAPACITY = 4_096;

export const RECONNECT_BASE_MS = 1_000;
export const RECONNECT_MAX_MS = 30_000;

export const EXTENSION_CAPABILITIES: readonly string[] = [
  "cdp_flat_session_125",
  "tab_groups",
  "human_yield_overlay",
  "dynamic_downloads",
  "dns_rebinding_guard",
];

/** The extension runs its own copy of a page script the host names. Merged into the hello by background.ts. */
export const SCRIPT_CATALOG_CAPABILITY = "script_catalog";

export type BridgeConnectionStatus = "off" | "connecting" | "on" | "paused" | "error";

export type DetachReason = "canceled_by_user" | "replaced_with_devtools" | "target_closed";

export type HumanYieldReason =
  | "trusted_click"
  | "take_over_button"
  | "canceled_by_user"
  | "tab_dragged_out";

export type DownloadEventState =
  | "in_progress"
  | "complete"
  | "interrupted"
  | "blocked_executable";

export interface BridgeErrorPayload {
  readonly code: string;
  readonly message: string;
  readonly nothingSent: boolean;
  readonly cdpCode?: number;
  readonly nextStep?: string;
}

export interface ChunkFrame {
  readonly v: number;
  readonly t: "chunk";
  readonly id: string;
  readonly seq: number;
  readonly total: number;
  readonly data: string;
}

export interface HelloFrame {
  readonly v: number;
  readonly t: "hello";
  readonly extensionId: string;
  readonly extensionVersion: string;
  readonly protocolVersion: number;
  readonly browserFamily: string;
  readonly chromeVersion: string;
  readonly instanceId: string;
  readonly profileLabel: string;
  readonly clientNonce: string;
  readonly capabilities: readonly string[];
  /** Whether the person allows file URLs. Absent where the browser has no such switch. */
  readonly fileSchemeAccess?: boolean;
}

export interface AuthChallengeFrame {
  readonly v: number;
  readonly t: "auth.challenge";
  readonly hostVersion: string;
  readonly epoch: string;
  readonly serverNonce: string;
  readonly issuedAtMs: number;
  readonly expiresInMs: number;
  readonly negotiatedCapabilities: readonly string[];
  readonly bootstrapPairKey?: string;
}

export interface AuthResponseFrame {
  readonly v: number;
  readonly t: "auth.response";
  readonly epoch: string;
  readonly instanceId: string;
  readonly sessionId: string;
  readonly respondedAtMs: number;
  readonly clientProof: string;
}

export interface AuthOkFrame {
  readonly v: number;
  readonly t: "auth.ok";
  readonly epoch: string;
  readonly sessionId: string;
  readonly profileKey: string;
  readonly serverProof: string;
  readonly maxHostFrameBytes: number;
  readonly chunkThresholdBytes: number;
}

export interface AuthErrorFrame {
  readonly v: number;
  readonly t: "auth.error" | "error";
  readonly code: string;
  readonly message: string;
}

export interface HostStatusFrame {
  readonly v: number;
  readonly t: "host_status";
  readonly running: boolean;
  readonly retryAfterMs?: number;
}

export interface PingFrame {
  readonly v: number;
  readonly t: "ping";
  readonly ts: number;
  readonly epoch: string;
  readonly attachedTabs?: readonly number[];
}

export interface PongFrame {
  readonly v: number;
  readonly t: "pong";
  readonly ts: number;
  readonly epoch: string;
  readonly attachedTabs?: readonly number[];
}

export type LifecycleOp =
  | "open_tab"
  | "list_tabs"
  | "claim_user_tab"
  | "attach_tab"
  | "detach_tab"
  | "close_tab"
  | "arm_download_guard"
  | "notify_turn_ended"
  | "sync_blocked_hosts"
  | "sync_allowlisted_hosts"
  | "authorize_vault_session"
  | "revoke_vault_session"
  | "open_panel_fallback"
  | "upload_parts"
  | "preview.start"
  | "preview.stop"
  | "preview.follow_active";

export const MAX_UPLOAD_PARTS = 132;
/** 255 KiB in base64, with room to spare. */
export const MAX_UPLOAD_CHUNK_CHARS = 360_000;

export interface LifecycleReqFrame {
  readonly v: number;
  readonly t: "lifecycle.req";
  readonly reqId: string;
  readonly deadlineMs: number;
  readonly budgetMs: number;
  readonly op: LifecycleOp;
  readonly payload?: Record<string, unknown>;
}

export interface LifecycleResFrame {
  readonly v: number;
  readonly t: "lifecycle.res";
  readonly reqId: string;
  readonly ok: boolean;
  readonly value?: unknown;
  readonly error?: BridgeErrorPayload;
}

/** What a script call does, as the host declares it (crates/goat2-host-screen/src/direct_cdp/script_effect.rs). */
export type CommandEffect = "act" | "read" | "observe" | "hit_test";

/** What the host says about a command besides its method and params. */
export interface CallTerms {
  readonly effect?: CommandEffect;
  /** Who chose the input. Only the agent's own is kept off the clipboard. Absent from a host that does not say. */
  readonly actor?: "agent" | "person";
  /** The main document the input was meant for. */
  readonly loaderId?: string;
}

/** Only the host's own scripts are ever declared; anything unknown is an act. */
const PASSIVE_READ_METHODS: ReadonlySet<string> = new Set([
  "Runtime.callFunctionOn",
  "Page.captureScreenshot",
  "Page.startScreencast",
  "Page.stopScreencast",
  "Page.screencastFrameAck",
  "Page.getLayoutMetrics",
  "Page.getFrameTree",
]);

export function parseScriptCall(
  method: string,
  { effect, scriptId, scriptSha256, actor, loaderId }: Record<string, unknown>,
): CallTerms & Pick<CdpCallFrame, "effect" | "scriptId" | "scriptSha256"> {
  const isRead = effect === "read" && PASSIVE_READ_METHODS.has(method);
  const declared = isRead || (method === "Runtime.callFunctionOn" && (effect === "observe" || effect === "hit_test"));
  return {
    effect: declared ? effect : "act",
    ...(typeof scriptId === "string" ? { scriptId } : {}),
    ...(typeof scriptSha256 === "string" ? { scriptSha256 } : {}),
    ...(actor === "agent" || actor === "person" ? { actor } : {}),
    ...(typeof loaderId === "string" ? { loaderId } : {}),
  };
}

export interface CdpCallFrame extends CallTerms {
  readonly v: number;
  readonly t: "cdp.call" | "cdp.send";
  readonly reqId: string;
  readonly deadlineMs: number;
  readonly budgetMs: number;
  readonly tabId: number;
  readonly sessionId?: string;
  readonly method: string;
  readonly params?: Record<string, unknown>;
  /** Stands for params.functionDeclaration when both sides hold the same copy of a page script. */
  readonly scriptId?: string;
  readonly scriptSha256?: string;
  readonly effect: CommandEffect;
}

export interface CdpResFrame {
  readonly v: number;
  readonly t: "cdp.res";
  readonly reqId: string;
  readonly ok: boolean;
  readonly result?: unknown;
  readonly error?: BridgeErrorPayload;
}

export interface CdpEventFrame {
  readonly v: number;
  readonly t: "cdp.event";
  readonly tabId: number;
  readonly sessionId?: string;
  readonly method: string;
  readonly params: Record<string, unknown>;
}

export interface CdpDetachFrame {
  readonly v: number;
  readonly t: "cdp.detach";
  readonly tabId: number;
  readonly reason: DetachReason;
}

export interface HumanYieldFrame {
  readonly v: number;
  readonly t: "human.yield";
  readonly tabId: number;
  readonly reason: HumanYieldReason;
  readonly atMs: number;
}

export interface HumanResumeFrame {
  readonly v: number;
  readonly t: "human.resume";
  readonly tabId: number;
}

export interface DownloadEventFrame {
  readonly v: number;
  readonly t: "download.event";
  readonly tabId?: number;
  readonly downloadId: string;
  readonly filename: string;
  readonly state: DownloadEventState;
  readonly mime?: string;
  readonly totalBytes?: number;
}

export interface TabUpdatedFrame {
  readonly v: number;
  readonly t: "tab.updated";
  readonly tabId: number;
  readonly url?: string;
  readonly title?: string;
  readonly status?: string;
  readonly discarded: boolean;
  readonly sensitive?: boolean;
  /** Absent when the browser does not say. */
  readonly minimized?: boolean;
}

export interface TabRemovedFrame {
  readonly v: number;
  readonly t: "tab.removed";
  readonly tabId: number;
}

export interface ActiveTabChangedFrame {
  readonly v: number;
  readonly t: "active_tab.changed";
  readonly tabId: number;
  readonly windowId: number;
  readonly url?: string;
  readonly status?: string;
  readonly sensitive?: boolean;
  readonly incognito?: boolean;
}

export interface ExternalTabSummary {
  readonly externalTabId: number;
  readonly windowId: number;
  readonly url: string;
  readonly origin: string;
  readonly title: string;
  readonly active: boolean;
  readonly pinned: boolean;
  readonly incognito: boolean;
  readonly discarded: boolean;
  /** Absent when the browser does not say. */
  readonly windowMinimized?: boolean;
  readonly groupId: number | null;
  readonly agentOwned: boolean;
}

export type OutboundBridgeFrame =
  | HelloFrame
  | AuthResponseFrame
  | ChunkFrame
  | PingFrame
  | PongFrame
  | LifecycleResFrame
  | CdpResFrame
  | CdpEventFrame
  | CdpDetachFrame
  | HumanYieldFrame
  | HumanResumeFrame
  | DownloadEventFrame
  | TabUpdatedFrame
  | TabRemovedFrame
  | ActiveTabChangedFrame;

export interface ControlledTabUiInfo {
  readonly tabId: number;
  readonly title: string;
  readonly origin: string;
  readonly agentOwned: boolean;
  readonly attached: boolean;
  readonly paused: boolean;
  readonly pauseReason?: HumanYieldReason;
  readonly mustLookAgain: boolean;
}

export interface BridgeUiSnapshot {
  readonly status: BridgeConnectionStatus;
  /** The person keeps GOAT from taking any tab until they resume. */
  readonly agentPaused: boolean;
  /** False while a pause could not be saved, so it would end with this service worker. */
  readonly agentPauseSaved: boolean;
  readonly profileLabel: string;
  readonly instanceIdShort: string;
  readonly profileKey: string | null;
  readonly epoch: string | null;
  readonly hostVersion: string | null;
  readonly extensionVersion: string;
  readonly nativeHostName: string;
  readonly protocolVersion: number;
  readonly lastErrorCode: string | null;
  readonly lastErrorMessage: string | null;
  readonly controlledTabs: readonly ControlledTabUiInfo[];
  readonly downloadsPermissionGranted: boolean;
  readonly downloadsApiAvailable?: boolean;
  readonly notificationsPermissionGranted: boolean;
  readonly fileSchemeAccessAllowed: boolean;
  /** This profile reaches GOAT over the encrypted WebSocket. */
  readonly wsPaired: boolean;
  /** Why the last pairing or connection over it failed. */
  readonly wsFailure: string | null;
}

export type UiMessage =
  | { readonly type: "goat.ui.get_status" }
  | { readonly type: "goat.ui.set_profile_label"; readonly profileLabel: string }
  | { readonly type: "goat.ui.take_over_tab"; readonly tabId: number }
  | { readonly type: "goat.ui.hand_back_tab"; readonly tabId: number }
  | { readonly type: "goat.ui.set_agent_paused"; readonly paused: boolean }
  | { readonly type: "goat.ui.detach_all" }
  | { readonly type: "goat.ui.reconnect" }
  | { readonly type: "goat.ui.open_panel"; readonly windowId: number }
  | { readonly type: "goat.ui.ws_pair"; readonly code: string }
  | { readonly type: "goat.ui.ws_forget" };

export class BridgeOperationError extends Error {
  readonly code: string;
  readonly nothingSent: boolean;
  readonly cdpCode: number | undefined;
  readonly nextStep: string | undefined;

  constructor(payload: BridgeErrorPayload) {
    super(payload.message);
    this.name = "BridgeOperationError";
    this.code = payload.code;
    this.nothingSent = payload.nothingSent;
    this.cdpCode = payload.cdpCode;
    this.nextStep = payload.nextStep;
  }

  toPayload(): BridgeErrorPayload {
    return {
      code: this.code,
      message: this.message,
      nothingSent: this.nothingSent,
      ...(this.cdpCode !== undefined ? { cdpCode: this.cdpCode } : {}),
      ...(this.nextStep !== undefined ? { nextStep: this.nextStep } : {}),
    };
  }
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function toErrorMessage(err: unknown): string {
  if (err instanceof Error) {
    return err.message;
  }
  return String(err);
}
