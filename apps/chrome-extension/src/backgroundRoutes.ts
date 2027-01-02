// Lifecycle RPC and extension UI message routing extracted from BridgeController.

import { findScript, type ScriptCatalog } from "@goat2/browser-core/scriptCatalog";
import type { PersistentIdentityStore, ProfileIdentity } from "./auth.ts";
import { AGENT_PAUSED_KEY, controlledTabIds } from "./backgroundState.ts";
import type { BrowserRuntimeCapabilities } from "./browserRuntime.ts";
import type { DebuggerManager } from "./debugger.ts";
import type { DownloadGuardManager } from "./downloads.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import type { NativePortManager } from "./nativePort.ts";
import { broadcastPopupSnapshot, notifyPopupPorts } from "./popupPortHub.ts";
import {
  BridgeOperationError,
  MAX_UPLOAD_CHUNK_CHARS,
  MAX_UPLOAD_PARTS,
  isRecord,
  type BridgeUiSnapshot,
  type CdpCallFrame,
  type LifecycleReqFrame,
  type UiMessage,
} from "./protocol.ts";
import { controlScriptParams } from "./sensitiveSurface.ts";
import type { TabLifecycleManager } from "./tabLifecycle.ts";
import type { AppModePopupFallbackManager } from "./uiPanelFallback.ts";
import type { UrlGuard } from "./urlGuard.ts";
import type { VaultPermissionGate } from "./vaultPermissionGate.ts";
import type { WsCarrier } from "./wsCarrier.ts";

export interface BridgeRoutesDeps {
  readonly api: ChromeGlobalApi;
  readonly capabilities: BrowserRuntimeCapabilities;
  readonly urlGuard: UrlGuard;
  readonly identityStore: PersistentIdentityStore;
  readonly humanYield: HumanYieldManager;
  readonly debuggerManager: DebuggerManager;
  readonly tabLifecycle: TabLifecycleManager;
  readonly downloadGuard: DownloadGuardManager;
  readonly nativePort: NativePortManager;
  readonly wsCarrier: WsCarrier;
  readonly vaultGate: VaultPermissionGate;
  readonly panelFallback: AppModePopupFallbackManager;
  readonly persistSessionState: () => Promise<void>;
  readonly buildUiSnapshot: () => Promise<BridgeUiSnapshot>;
  readonly setCachedIdentity: (identity: ProfileIdentity) => void;
}

export function unsupportedDebuggerError(op: string): BridgeOperationError {
  return new BridgeOperationError({
    code: "unsupported_browser_api",
    message: `Operation "${op}" requires the Chromium debugger API, which is unavailable in this browser.`,
    nothingSent: true,
  });
}

function readString(payload: Record<string, unknown>, key: string, fallback: string): string {
  const val = payload[key];
  return typeof val === "string" && val.length > 0 ? val : fallback;
}

function readOptionalString(payload: Record<string, unknown>, key: string): string | undefined {
  const val = payload[key];
  return typeof val === "string" ? val : undefined;
}

function readRequiredString(payload: Record<string, unknown>, key: string): string {
  const val = payload[key];
  if (typeof val !== "string" || val.length === 0) {
    throw new BridgeOperationError({
      code: "invalid_params",
      message: `Missing required string parameter "${key}".`,
      nothingSent: true,
    });
  }
  return val;
}

function readRequiredNumber(
  payload: Record<string, unknown>,
  primaryKey: string,
  fallbackKey: string,
): number {
  const primary = payload[primaryKey];
  if (typeof primary === "number" && Number.isInteger(primary)) return primary;
  const fallback = payload[fallbackKey];
  if (typeof fallback === "number" && Number.isInteger(fallback)) return fallback;
  throw new BridgeOperationError({
    code: "invalid_params",
    message: `Missing required numeric parameter "${primaryKey}".`,
    nothingSent: true,
  });
}

/** The command's params, with the extension's own copy of the page script the host named. */
export function withCatalogScript(catalog: ScriptCatalog, req: CdpCallFrame): Record<string, unknown> | undefined {
  if (req.scriptId === undefined) return req.params;
  const functionDeclaration = findScript(catalog, req.scriptId, req.scriptSha256);
  if (functionDeclaration !== null && req.method === "Runtime.callFunctionOn") return controlScriptParams(req.scriptId, functionDeclaration, req.params);
  throw new BridgeOperationError({
    code: "NO_SCRIPT",
    message: "This extension has no such copy of the page script. Send its text.",
    nothingSent: true,
  });
}

function assertUploadPart(payload: Record<string, unknown>): void {
  const { uploadId, seq, total, chunkBase64, fileName, mimeType } = payload;
  const isOptionalText = (value: unknown): boolean => value === undefined || typeof value === "string";
  if (
    typeof uploadId === "string" && uploadId.length > 0 &&
    typeof total === "number" && Number.isInteger(total) && total >= 1 && total <= MAX_UPLOAD_PARTS &&
    typeof seq === "number" && Number.isInteger(seq) && seq >= 0 && seq < total &&
    typeof chunkBase64 === "string" && chunkBase64.length <= MAX_UPLOAD_CHUNK_CHARS &&
    isOptionalText(fileName) && isOptionalText(mimeType)
  ) return;
  throw new BridgeOperationError({ code: "invalid_params", message: "Malformed upload part.", nothingSent: true });
}

export function isUiMessage(value: unknown): value is UiMessage {
  if (!isRecord(value)) return false;
  const type = value["type"];
  return typeof type === "string" && type.startsWith("goat.ui.");
}

/** For work the pause stops. Once a page may have loaded, the host is not told of a refusal. */
const agentPausedError = (nothingSent: boolean): BridgeOperationError =>
  new BridgeOperationError({
    code: nothingSent ? "user_in_control" : "open_tab_failed",
    message: "The person paused GOAT in this browser. Wait until they resume it.",
    nothingSent,
  });

function assertAgentNotPaused({ humanYield }: BridgeRoutesDeps): void {
  if (humanYield.isAgentPaused()) throw agentPausedError(true);
}

/** Keeps the pause for the next worker. One that cannot be saved holds in this worker, and the popup says so and has it tried again. */
async function savePause({ api, humanYield }: BridgeRoutesDeps): Promise<void> {
  humanYield.isAgentPauseSaved = await api.storage.local.set({ [AGENT_PAUSED_KEY]: true }).then(() => true, () => false);
}

/** Takes every tab from the agent, or gives it back those the pause took. A tab the person held before stays theirs. */
async function setAgentPaused(deps: BridgeRoutesDeps, paused: boolean): Promise<void> {
  const { humanYield, debuggerManager } = deps;
  if (!paused) {
    await deps.api.storage.local.set({ [AGENT_PAUSED_KEY]: false });
    const taken = humanYield.getTabsTakenByPause();
    humanYield.setAgentPause(null);
    for (const tabId of taken) humanYield.handBack(tabId);
    return;
  }
  if (humanYield.isAgentPaused()) return savePause(deps);
  // Nothing waits between choosing the tabs and taking them, or one the person takes meanwhile would count as the pause's.
  humanYield.setAgentPause([]);
  deps.tabLifecycle.withdrawOpenings(agentPausedError);
  const taken = [...controlledTabIds(deps)].filter((tabId) => !humanYield.getPauseState(tabId) && !debuggerManager.isUserCanceled(tabId));
  const yields = taken.map((tabId) => humanYield.triggerYield(tabId, "take_over_button"));
  humanYield.setAgentPause(taken);
  await Promise.all([savePause(deps), ...yields]);
}

async function handleAuthorizeVaultSession(
  deps: BridgeRoutesDeps,
  payload: Record<string, unknown>,
): Promise<unknown> {
  const sessionId = readRequiredString(payload, "sessionId");
  const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
  const origin = readRequiredString(payload, "origin");
  const ownerAuthorized = payload["ownerAuthorized"] === true;
  const ttlMs = typeof payload["ttlMs"] === "number" ? payload["ttlMs"] : undefined;
  const assertVaultEligible = (): void => {
    const tabState = deps.debuggerManager.getTabState(tabId);
    if (
      tabState === "user_in_control" ||
      tabState === "withheld" ||
      tabState === "devtools_open" ||
      tabState === "closed"
    ) {
      throw new BridgeOperationError({
        code: "vault_permission_denied",
        message: `Cannot authorize vault credentials while tab ${tabId} is in "${tabState}" state.`,
        nothingSent: true,
      });
    }
  };
  if (deps.debuggerManager.getTabState(tabId) === "devtools_open") {
    await deps.debuggerManager.probeDevtoolsClosed(tabId);
  }
  assertVaultEligible();
  const originDecision = deps.urlGuard.checkUrl(origin, { allowAboutBlank: false });
  if (!originDecision.allowed) {
    throw new BridgeOperationError({
      code: "vault_permission_denied",
      message: originDecision.message,
      nothingSent: true,
    });
  }
  const liveTab = await deps.api.tabs.get(tabId).catch(() => null);
  assertVaultEligible();
  if (!liveTab || liveTab.discarded === true) {
    throw new BridgeOperationError({
      code: "vault_permission_denied",
      message: `Cannot authorize vault credentials: tab ${tabId} is unavailable or discarded.`,
      nothingSent: true,
    });
  }
  const liveDecision = deps.urlGuard.checkTab(liveTab, { allowAboutBlank: false });
  if (
    !liveDecision.allowed ||
    liveDecision.normalizedOrigin.toLowerCase() !== originDecision.normalizedOrigin.toLowerCase()
  ) {
    throw new BridgeOperationError({
      code: "vault_permission_denied",
      message: "Cannot authorize vault credentials: live tab origin does not match requested origin.",
      nothingSent: true,
    });
  }
  return deps.vaultGate.grantSession({
    sessionId,
    tabId,
    origin: liveDecision.normalizedOrigin,
    ownerAuthorized,
    ...(ttlMs !== undefined ? { ttlMs } : {}),
  });
}

export async function handleLifecycleReqHelper(
  deps: BridgeRoutesDeps,
  req: LifecycleReqFrame,
): Promise<unknown> {
  const result = await dispatchLifecycleReq(deps, req);
  if (
    req.op === "open_tab" ||
    req.op === "claim_user_tab" ||
    req.op === "attach_tab" ||
    req.op === "detach_tab" ||
    req.op === "close_tab"
  ) {
    if (deps.api) notifyPopupPorts(deps.api);
  }
  return result;
}

async function dispatchLifecycleReq(
  deps: BridgeRoutesDeps,
  req: LifecycleReqFrame,
): Promise<unknown> {
  const payload = req.payload ?? {};
  switch (req.op) {
    case "open_tab": {
      assertAgentNotPaused(deps);
      const threadKey = readString(payload, "threadKey", "default");
      const url = readRequiredString(payload, "url");
      const made = await deps.tabLifecycle.openTab(threadKey, url);
      deps.humanYield.frames.openedByAgent(made.externalTabId);
      return made;
    }
    case "get_tab": {
      const externalTabId = readRequiredNumber(payload, "externalTabId", "tabId");
      return deps.tabLifecycle.getTabSummary(externalTabId);
    }
    case "list_tabs":
      return deps.tabLifecycle.listTabs();
    case "claim_user_tab": {
      assertAgentNotPaused(deps);
      const threadKey = readString(payload, "threadKey", "default");
      const externalTabId = readRequiredNumber(payload, "externalTabId", "tabId");
      const expectedUrl = readOptionalString(payload, "expectedUrl");
      const expectedOrigin = readOptionalString(payload, "expectedOrigin");
      const expectedTitle = readOptionalString(payload, "expectedTitle");
      return deps.tabLifecycle.claimUserTab({
        threadKey,
        externalTabId,
        ...(expectedUrl !== undefined ? { expectedUrl } : {}),
        ...(expectedOrigin !== undefined ? { expectedOrigin } : {}),
        ...(expectedTitle !== undefined ? { expectedTitle } : {}),
      });
    }
    case "attach_tab": {
      const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
      if (!deps.capabilities.hasDebugger) {
        throw unsupportedDebuggerError("attach_tab");
      }
      return deps.debuggerManager.attachTab(tabId);
    }
    case "detach_tab": {
      const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
      await deps.debuggerManager.detachTab(tabId);
      return { detached: true };
    }
    case "close_tab": {
      const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
      if (deps.humanYield.isPaused(tabId)) assertAgentNotPaused(deps);
      const allowUserOwned = payload["allowUserOwned"] === true;
      deps.tabLifecycle.assertCanCloseTab(tabId, { allowUserOwned });
      const unused = await deps.humanYield.isUnusedByPerson(tabId);
      await deps.debuggerManager.detachTab(tabId);
      const unusedByPerson = unused && !deps.humanYield.isPaused(tabId);
      await deps.tabLifecycle.closeTab(tabId, { allowUserOwned, unusedByPerson });
      deps.debuggerManager.clearTab(tabId);
      deps.humanYield.clearTab(tabId);
      deps.downloadGuard.disarmTab(tabId);
      return { closed: true };
    }
    case "arm_download_guard": {
      const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
      const sessionSlug = readString(payload, "sessionSlug", "session");
      const durationMs =
        typeof payload["durationMs"] === "number" ? payload["durationMs"] : undefined;
      return deps.downloadGuard.armDownloadGuard(tabId, sessionSlug, durationMs);
    }
    case "notify_turn_ended": {
      const threadKey = readOptionalString(payload, "threadKey");
      const tabIds =
        threadKey !== undefined ? deps.tabLifecycle.getTabIdsForThread(threadKey) : undefined;
      await deps.debuggerManager.notifyTurnEnded(tabIds);
      return { detached: true };
    }
    case "sync_blocked_hosts": {
      const hosts = Array.isArray(payload["hosts"])
        ? payload["hosts"].filter((h): h is string => typeof h === "string")
        : [];
      deps.tabLifecycle.syncBlockedHosts(hosts);
      if (Array.isArray(payload["allowlistedPrivateHosts"])) {
        const allowlisted = payload["allowlistedPrivateHosts"].filter(
          (h): h is string => typeof h === "string",
        );
        deps.urlGuard.setAllowlistedPrivateHosts(allowlisted);
      }
      await deps.persistSessionState();
      return {
        count: hosts.length,
        allowlistedCount: deps.urlGuard.getAllowlistedPrivateHosts().length,
      };
    }
    case "sync_allowlisted_hosts": {
      const hosts = Array.isArray(payload["hosts"])
        ? payload["hosts"].filter((h): h is string => typeof h === "string")
        : [];
      deps.urlGuard.setAllowlistedPrivateHosts(hosts);
      await deps.persistSessionState();
      return { count: deps.urlGuard.getAllowlistedPrivateHosts().length };
    }
    case "authorize_vault_session":
      return handleAuthorizeVaultSession(deps, payload);
    case "revoke_vault_session": {
      const sessionId = readOptionalString(payload, "sessionId");
      if (sessionId !== undefined && sessionId.length > 0) {
        return { revoked: deps.vaultGate.revokeSession(sessionId) };
      }
      const tabId = readRequiredNumber(payload, "externalTabId", "tabId");
      return { revokedCount: deps.vaultGate.revokeForTab(tabId) };
    }
    case "open_panel_fallback": {
      const windowId = readRequiredNumber(payload, "windowId", "windowId");
      return deps.panelFallback.openForWindow(windowId);
    }
    case "upload_parts":
      assertUploadPart(payload);
    // falls through: no handler puts the parts together yet.
    default:
      throw new BridgeOperationError({
        code: "unsupported_op",
        message: `Unsupported lifecycle operation: ${String(req.op)}`,
        nothingSent: true,
      });
  }
}

export async function handleUiMessageHelper(
  deps: BridgeRoutesDeps,
  message: UiMessage,
): Promise<BridgeUiSnapshot> {
  const wasPauseSaved = deps.humanYield.isAgentPauseSaved;
  const snapshot = await runUiMessage(deps, message);
  if ((message.type !== "goat.ui.get_status" || wasPauseSaved !== deps.humanYield.isAgentPauseSaved) && deps.api) {
    broadcastPopupSnapshot(deps.api, snapshot);
  }
  return snapshot;
}

async function runUiMessage(
  deps: BridgeRoutesDeps,
  message: UiMessage,
): Promise<BridgeUiSnapshot> {
  switch (message.type) {
    case "goat.ui.get_status":
      if (!deps.humanYield.isAgentPauseSaved) {
        await deps.humanYield.changeAgentPause(async () => (deps.humanYield.isAgentPaused() ? savePause(deps) : undefined));
      }
      return deps.buildUiSnapshot();
    case "goat.ui.set_profile_label": {
      const saved = await deps.identityStore.saveProfileLabel(message.profileLabel);
      deps.setCachedIdentity(await deps.identityStore.loadOrCreate());
      await deps.persistSessionState();
      if (deps.nativePort.isAuthenticated()) {
        await deps.nativePort.reconnectNow();
      }
      const snap = await deps.buildUiSnapshot();
      return { ...snap, profileLabel: saved };
    }
    case "goat.ui.take_over_tab":
      await deps.humanYield.triggerYield(message.tabId, "take_over_button");
      return deps.buildUiSnapshot();
    case "goat.ui.hand_back_tab":
      deps.humanYield.handBack(message.tabId);
      return deps.buildUiSnapshot();
    case "goat.ui.set_agent_paused":
      await deps.humanYield.changeAgentPause(() => setAgentPaused(deps, message.paused === true));
      return deps.buildUiSnapshot();
    case "goat.ui.detach_all":
      await deps.debuggerManager.detachAll();
      return deps.buildUiSnapshot();
    case "goat.ui.reconnect":
      await deps.nativePort.reconnectNow();
      return deps.buildUiSnapshot();
    case "goat.ui.open_panel":
      await deps.panelFallback.openForWindow(message.windowId);
      return deps.buildUiSnapshot();
    case "goat.ui.ws_pair":
      await deps.wsCarrier.pair(String(message.code));
      return deps.buildUiSnapshot();
    case "goat.ui.ws_forget":
      await deps.wsCarrier.forget();
      return deps.buildUiSnapshot();
  }
}
