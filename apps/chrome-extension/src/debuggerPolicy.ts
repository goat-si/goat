// Shared constants, types, CDP firewall predicates, and error mapping for DebuggerManager.

import {
  BridgeOperationError,
  toErrorMessage,
  type CdpDetachFrame,
  type CdpEventFrame,
  type HumanYieldFrame,
  type TabRemovedFrame,
} from "./protocol.ts";
import type { SensitivePageKind } from "./sensitiveSurface.ts";

export const CDP_PROTOCOL_VERSION = "1.3";
export const IDLE_DETACH_MS = 30_000;
export const REATTACH_DEADLINE_MS = 2_000;
export const REATTACH_BACKOFF_MS: readonly number[] = [50, 150, 400, 600];
export const CAPTURE_SCREENSHOT_TIMEOUT_MS = 3_000;
export const MAX_IFRAMES_PER_TAB = 100;
export const MAX_OOPIF_DEPTH = 5;
export const ORPHAN_RECONCILE_GRACE_MS = 10_000;
export const SW_RECOVERY_PROBE_TIMEOUT_MS = 1_500;

export type TabDebuggerState =
  | "detached_idle"
  | "attached"
  | "reattaching"
  | "withheld"
  | "user_in_control"
  | "devtools_open"
  | "closed";

export const FILE_ACCESS_NEXT_STEP =
  "Open chrome://extensions -> GOAT Browser Bridge -> Details and enable 'Allow access to file URLs', then retry.";

export type TabUpdateFn = (
  tabId: number,
  updateProperties: { readonly active?: boolean },
) => Promise<chrome.tabs.Tab | null | undefined>;

export interface DebuggerChromeApi {
  readonly attach: (target: ChromeDebuggee, version: string) => Promise<void>;
  readonly detach: (target: ChromeDebuggee) => Promise<void>;
  readonly sendCommand: (
    target: ChromeDebuggee,
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<Record<string, unknown> | undefined>;
  readonly getTargets: () => Promise<ChromeDebuggerTargetInfo[]>;
  readonly getTab: (tabId: number) => Promise<chrome.tabs.Tab | null>;
  readonly updateTab?: TabUpdateFn;
  readonly getWindow: (windowId: number) => Promise<chrome.windows.Window | null>;
  readonly isAllowedFileSchemeAccess: () => Promise<boolean>;
  readonly getExtensionId: () => string;
  readonly isDrivenTab?: (tabId: number) => boolean;
  readonly mitigateForeignExtensionIframes?: (tabId: number) => Promise<number>;
  readonly restoreForeignExtensionIframes?: (tabId: number) => Promise<void>;
}

export interface DebuggerManagerCallbacks {
  readonly emitCdpEvent: (frame: CdpEventFrame) => void;
  readonly emitCdpDetach: (frame: CdpDetachFrame) => void;
  readonly emitHumanYield: (frame: HumanYieldFrame) => void;
  readonly emitTabRemoved: (frame: TabRemovedFrame) => void;
  readonly onAttachedTabsChanged?: (attachedTabIds: readonly number[]) => void;
  readonly onUserCanceledChanged?: (userCanceledTabIds: readonly number[]) => void;
  readonly onWithheldTabsChanged?: (withheldTabIds: readonly number[]) => void;
  readonly onDownloadWillBegin?: (info: {
    readonly tabId: number;
    readonly guid?: string;
    readonly url?: string;
    readonly suggestedFilename?: string;
  }) => void;
  readonly onCdpNetworkInspect?: (
    tabId: number,
    method: string,
    params: Readonly<Record<string, unknown>>,
  ) => boolean | void;
}

export interface ChildSessionMeta {
  readonly targetId: string;
  readonly depth: number;
}

/** A debugger attachment found after a worker restart, with the tab's epoch when it was found. */
export interface OrphanCandidate {
  readonly tabId: number;
  readonly epoch: number;
}

export interface PendingDialogMeta {
  readonly dialogSeq: number;
  /** The frame session that asks, absent for the page itself. */
  readonly sessionId?: string;
  /** The kind of a payment or sign-in page that asks, by its whole address. */
  readonly pageKind: SensitivePageKind | null;
  readonly type: string;
  readonly message: string;
  readonly origin?: string;
  readonly url?: string;
}

export interface AttachedTabRuntime {
  readonly tabId: number;
  readonly childSessions: Map<string, ChildSessionMeta>;
  readonly isolatedWorlds: Map<string, number>;
  readonly pendingDialogs: PendingDialogMeta[];
  idleTimer: ReturnType<typeof setTimeout> | null;
  mainFrameId: string | null;
  hostEnabledNetwork: boolean;
  /** When the agent last went through this tab's history (monotonic), so the page it asked for is told from the person's. */
  wentThroughHistoryAt: number | null;
}

export function newAttachedTabRuntime(tabId: number): AttachedTabRuntime {
  return {
    tabId,
    childSessions: new Map(),
    isolatedWorlds: new Map(),
    pendingDialogs: [],
    idleTimer: null,
    mainFrameId: null,
    hostEnabledNetwork: false,
    wentThroughHistoryAt: null,
  };
}

// Debugger.* can pause the page and rewrite its scripts; the host never uses it.
const FORBIDDEN_CDP_DOMAINS = ["WebAuthn.", "CacheStorage.", "Database.", "Debugger."];

/** CDP methods that steal OS window focus if forwarded to chrome.debugger.sendCommand. */
export function isNonFocusStealingActivationMethod(method: string): boolean {
  return method === "Page.bringToFront" || method === "Target.activateTarget";
}

function resolveRuntimeTabsUpdate(): TabUpdateFn | null {
  const g = globalThis as unknown as {
    readonly browser?: { readonly tabs?: { readonly update?: TabUpdateFn } };
    readonly chrome?: { readonly tabs?: { readonly update?: TabUpdateFn } };
  };
  const browserTabs = g.browser?.tabs;
  const browserUpdate = browserTabs?.update;
  if (typeof browserUpdate === "function") {
    return (tabId, props) => browserUpdate.call(browserTabs, tabId, props);
  }
  const chromeTabs = g.chrome?.tabs;
  const chromeUpdate = chromeTabs?.update;
  if (typeof chromeUpdate === "function") {
    return (tabId, props) => chromeUpdate.call(chromeTabs, tabId, props);
  }
  return null;
}

/**
 * Activate `tabId` inside its existing window via `chrome.tabs.update(tabId, { active: true })`.
 * NEVER calls `chrome.windows.update({ focused: true })`.
 */
export async function activateTabWithoutFocusSteal(
  tabId: number,
  updateTab?: TabUpdateFn,
): Promise<void> {
  const fn = updateTab ?? resolveRuntimeTabsUpdate();
  if (!fn) {
    throw new BridgeOperationError({
      code: "cdp_error",
      message: "chrome.tabs.update is unavailable for non-focus-stealing tab activation.",
      nothingSent: true,
    });
  }
  await fn(tabId, { active: true });
}

export async function assertActivationTargetMatchesTab(
  api: Pick<DebuggerChromeApi, "getTargets">,
  tabId: number,
  method: string,
  params?: Record<string, unknown>,
): Promise<void> {
  if (method !== "Target.activateTarget") return;
  const requestedTargetId = typeof params?.["targetId"] === "string" ? params["targetId"] : "";
  if (requestedTargetId.length === 0) return;
  const targets = await api.getTargets().catch(() => []);
  const matched = targets.find((t) => t.id === requestedTargetId);
  if (matched !== undefined && matched.tabId !== undefined && matched.tabId !== tabId) {
    throw new BridgeOperationError({
      code: "restricted_cdp_method",
      message: `Target.activateTarget targetId "${requestedTargetId}" does not match attached tab ${tabId}.`,
      nothingSent: true,
    });
  }
}

/** Sanitize a CDP dialog frame URL (http/https only, stripping credentials, query, and fragment). */
export function sanitizeCdpDialogLocation(raw: unknown): {
  readonly origin?: string;
  readonly url?: string;
} {
  if (typeof raw !== "string") return {};
  const trimmed = raw.trim();
  if (trimmed.length === 0) return {};
  try {
    const parsed = new URL(trimmed);
    if ((parsed.protocol !== "http:" && parsed.protocol !== "https:") || parsed.origin === "null") {
      return {};
    }
    if (parsed.hostname.length === 0) return {};
    parsed.username = "";
    parsed.password = "";
    parsed.search = "";
    parsed.hash = "";
    return { origin: parsed.origin, url: parsed.toString() };
  } catch {
    return {};
  }
}

/** A drag carrying files or a URI list drops local files or links on the page (the desktop's lease schema refuses both). */
function dragCarriesFilesOrLinks(params?: Record<string, unknown>): boolean {
  const data = params?.["data"];
  if (!data || typeof data !== "object") return false;
  const record = data as { readonly files?: unknown; readonly items?: unknown };
  if (record.files !== undefined) return true;
  return (
    Array.isArray(record.items) &&
    record.items.some((item: unknown) => {
      const mime = item && typeof item === "object" ? (item as { readonly mimeType?: unknown }).mimeType : undefined;
      return typeof mime === "string" && mime.toLowerCase() === "text/uri-list";
    })
  );
}

export function isForbiddenCdpMethod(method: string, params?: Record<string, unknown>): boolean {
  // A script added for every new document outlives the call that added it and runs before the page's own code.
  if (method === "Page.setBypassCSP" || method === "Page.addScriptToEvaluateOnNewDocument") return true;
  if (method === "Page.createIsolatedWorld") {
    if (params?.["grantUniveralAccess"] === true || params?.["grantUniversalAccess"] === true) {
      return true;
    }
  }
  if (method === "Input.dispatchDragEvent" && dragCarriesFilesOrLinks(params)) return true;
  if (method === "Network.enable" && params?.["enableDurableMessages"] === true) {
    return true;
  }
  for (const prefix of FORBIDDEN_CDP_DOMAINS) {
    if (method.startsWith(prefix)) return true;
  }
  return false;
}

export function isForeignExtensionConflictError(message: string): boolean {
  return (
    /Cannot access a chrome-extension:\/\/ URL/iu.test(message) ||
    /Cannot attach to this target/iu.test(message)
  );
}

function isFileAccessDeniedError(message: string): boolean {
  return /-32000/u.test(message) && /Not allowed/iu.test(message);
}

export function isFatalAttachRefusal(err: unknown): boolean {
  const msg = toErrorMessage(err);
  return (
    isForeignExtensionConflictError(msg) ||
    /Cannot access contents of url/iu.test(msg) ||
    /Another debugger is already attached/iu.test(msg)
  );
}

export function mapCdpCommandError(method: string, err: unknown): BridgeOperationError {
  if (err instanceof BridgeOperationError) return err;
  const msg = toErrorMessage(err);
  if (method === "DOM.setFileInputFiles" && isFileAccessDeniedError(msg)) {
    return new BridgeOperationError({
      code: "file_access_not_enabled",
      cdpCode: -32000,
      message: "Chrome denied local file access for file upload (-32000 Not allowed).",
      nothingSent: true,
      nextStep: FILE_ACCESS_NEXT_STEP,
    });
  }
  if (isForeignExtensionConflictError(msg)) {
    return new BridgeOperationError({
      code: "foreign_extension_conflict",
      message: msg,
      nothingSent: true,
    });
  }
  return new BridgeOperationError({
    code: "cdp_error",
    message: msg,
    nothingSent: false,
  });
}
