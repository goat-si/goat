import { isBlockedAutoSaveExecutable } from "../Downloads.ts";
import { verifyAndHashDownloadFile } from "../DownloadVerify.ts";
import type { DesktopPreviewDownloadRecord } from "../previewContracts.ts";
import {
  BrowserStateConsentError,
  type BrowserStateConsentScope,
  type BrowserStateImportReceipt,
  type BrowserStatePayload,
} from "../StateHandoff.ts";
import type { DownloadInfo, LeapfrogContext } from "./AutomationLeapfrogActions.ts";
import {
  DispatchExpiredError,
  refusal,
  relayDeadlinePassed,
  type AgentTabRef,
  type AutomationReceipt,
  type AutomationRefusal,
} from "./AutomationPort.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import { EffectRefusedError } from "./AutomationRoutes.ts";
import {
  canonicalLoopbackOrigin,
  checkAgentUrlDns,
  checkAgentUrlSync,
  type AgentEgressOptions,
} from "./egressGuard.ts";

const MAX_PATH_CHARS = 4_096;

export interface GuardedNavTab {
  authorizedLoopbackOrigin?: string | null;
  inFlightAgentNavOrigin?: string | null;
}

export interface GuardedNavDeps {
  readonly tabs: Pick<AutomationTabSource, "navigate">;
  readonly fence: {
    hasTabFence(tabId: string): boolean;
    learnCurrentDoc(tabId: string, readDoc: (id: string) => Promise<unknown>): Promise<void>;
  };
  readonly readDoc: (tabId: string) => Promise<unknown>;
  readonly held: () => boolean;
}

export interface LeapfrogNavigateGuard {
  readonly preflight: (url: string) => Promise<{ readonly normalized: string } | AutomationRefusal>;
  readonly run: (
    ref: AgentTabRef,
    tab: GuardedNavTab,
    url: string,
    normalizedUrl: string,
    requestId: string,
    deadlineAt?: number,
  ) => Promise<void>;
}

export const preflightNavigateTarget = async (
  url: string,
  egress: AgentEgressOptions | undefined,
  needsDnsCheck: boolean,
): Promise<{ readonly normalized: string } | AutomationRefusal> => {
  const checkedUrl = checkAgentUrlSync(url, egress);
  if ("kind" in checkedUrl) return checkedUrl;
  if (needsDnsCheck) {
    const dnsBad = await checkAgentUrlDns(checkedUrl.normalized, egress);
    if (dnsBad) return dnsBad;
  }
  return checkedUrl;
};

export const runGuardedNavigation = async (
  deps: GuardedNavDeps,
  ref: AgentTabRef,
  tab: GuardedNavTab,
  url: string,
  normalizedUrl: string,
  requestId: string,
  deadlineAt?: number,
): Promise<void> => {
  if (deps.fence.hasTabFence(ref.tabId)) await deps.fence.learnCurrentDoc(ref.tabId, deps.readDoc);
  if (relayDeadlinePassed(requestId, deadlineAt) || !deps.held()) throw new DispatchExpiredError();
  const loopbackOrigin = canonicalLoopbackOrigin(normalizedUrl);
  tab.authorizedLoopbackOrigin = loopbackOrigin;
  tab.inFlightAgentNavOrigin = loopbackOrigin;
  try {
    await deps.tabs.navigate(ref.tabId, url, deadlineAt, deps.held);
  } finally {
    if (tab.inFlightAgentNavOrigin === loopbackOrigin) tab.inFlightAgentNavOrigin = null;
    if (deps.fence.hasTabFence(ref.tabId)) await deps.fence.learnCurrentDoc(ref.tabId, deps.readDoc);
  }
};

export const buildVerifiedDownloadInfo = async (
  done: DesktopPreviewDownloadRecord,
  url: string,
): Promise<DownloadInfo> => {
  let bytes =
    done.receivedBytes > 0 ? done.receivedBytes : done.state === "completed" && done.totalBytes > 0 ? done.totalBytes : 0;
  let blockedReason: string | undefined =
    isBlockedAutoSaveExecutable(done.filename) ||
    done.refusedReason === "program_blocked" ||
    done.refusedReason === "dangerous_data_uri"
      ? "blocked_executable"
      : done.refusedReason === "too_large" || done.refusedReason === "data_uri_too_large"
        ? "too_large"
        : done.refusedReason;
  let safePath =
    blockedReason === undefined && done.state === "completed" && done.savePath.length <= MAX_PATH_CHARS
      ? done.savePath
      : "";
  let sha256: string | undefined;
  let state: string = done.state;
  if (blockedReason === undefined && done.state === "completed" && safePath.length > 0) {
    const verified = await verifyAndHashDownloadFile(safePath);
    if (verified.ok) {
      bytes = Math.max(bytes, verified.bytes);
      sha256 = verified.sha256;
    } else {
      blockedReason = verified.reason;
      safePath = "";
      state = verified.reason === "too_large" ? "too_large" : "interrupted";
    }
  }
  return {
    filename: done.filename,
    suggestedFilename: done.filename,
    path: safePath,
    bytes,
    mimeType: done.mimeType.slice(0, 128),
    ...(sha256 !== undefined ? { sha256 } : {}),
    state: blockedReason === "blocked_executable" ? "blocked_executable" : blockedReason === "too_large" ? "too_large" : state,
    url,
    ...(done.refusedReason !== undefined ? { reason: done.refusedReason } : {}),
    ...(blockedReason !== undefined ? { blockedReason } : {}),
  };
};

export const createStateHandoffLeapfrogActions = (ctx: LeapfrogContext) => ({
  async exportBrowserState(
    ref: AgentTabRef,
    consent: BrowserStateConsentScope,
  ): Promise<{ readonly value: BrowserStatePayload } | AutomationRefusal> {
    const checked = ctx.live(ref);
    if ("kind" in checked) return checked;
    const exportTabState = ctx.tabs.exportTabState;
    if (typeof exportTabState !== "function") {
      return refusal("method_not_allowed", "Browser session state export is not wired on this desktop build.");
    }
    try {
      return { value: await exportTabState(ref.tabId, consent) };
    } catch (err) {
      if (err instanceof BrowserStateConsentError) {
        return refusal(err.code === "params_not_allowed" ? "params_not_allowed" : "unavailable", err.message);
      }
      return refusal("unavailable", "Browser session state export failed.");
    }
  },

  async importBrowserState(
    requestId: string,
    ref: AgentTabRef,
    consent: BrowserStateConsentScope,
    payload: BrowserStatePayload,
    options?: { readonly navigateUrl?: string; readonly deadlineAt?: number },
  ): Promise<{ readonly receipt: AutomationReceipt; readonly value?: BrowserStateImportReceipt }> {
    const checked = ctx.live(ref);
    if ("kind" in checked) return { receipt: checked };
    const importTabState = ctx.tabs.importTabState;
    if (typeof importTabState !== "function") {
      return { receipt: refusal("method_not_allowed", "Browser session state import is not wired on this desktop build.") };
    }
    let normalizedNavUrl: string | undefined;
    if (options?.navigateUrl !== undefined) {
      if (!ctx.navigateGuard) {
        return { receipt: refusal("method_not_allowed", "Guarded navigation is not wired on this desktop build.") };
      }
      const checkedNav = await ctx.navigateGuard.preflight(options.navigateUrl);
      if ("kind" in checkedNav) return { receipt: checkedNav };
      normalizedNavUrl = checkedNav.normalized;
    }
    let importReceipt: BrowserStateImportReceipt | undefined;
    // Keep skipCollabGuard = false so human edits and latched unknown effects block state import.
    const receipt = await ctx.effect(
      requestId,
      "import_browser_state|" + ref.tabId + "|" + consent.consentId,
      ref,
      async () => {
        const beforeStorageNavigate =
          options?.navigateUrl !== undefined && normalizedNavUrl !== undefined && ctx.navigateGuard
            ? async () => {
                const targetUrl = options.navigateUrl as string;
                await ctx.navigateGuard?.run(
                  ref,
                  checked.tab as GuardedNavTab,
                  targetUrl,
                  normalizedNavUrl as string,
                  requestId,
                  options.deadlineAt,
                );
                return targetUrl;
              }
            : undefined;
        try {
          importReceipt = await importTabState(ref.tabId, consent, payload, beforeStorageNavigate);
        } catch (err) {
          // StateHandoff only throws BrowserStateConsentError before any cookie/navigation/storage mutation.
          if (err instanceof BrowserStateConsentError) {
            throw new EffectRefusedError(
              refusal(err.code === "params_not_allowed" ? "params_not_allowed" : "unavailable", err.message),
            );
          }
          throw err;
        }
      },
      options?.deadlineAt,
    );
    return receipt.kind === "dispatched" && importReceipt !== undefined ? { receipt, value: importReceipt } : { receipt };
  },
});
