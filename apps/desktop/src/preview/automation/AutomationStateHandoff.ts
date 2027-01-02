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
import { refusal, type AgentTabRef, type AutomationReceipt, type AutomationRefusal } from "./AutomationPort.ts";
import { EffectRefusedError } from "./AutomationRoutes.ts";

const MAX_PATH_CHARS = 4_096;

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
    let importReceipt: BrowserStateImportReceipt | undefined;
    const receipt = await ctx.effect(
      requestId,
      "import_browser_state|" + ref.tabId + "|" + consent.consentId,
      ref,
      async () => {
        try {
          importReceipt = await importTabState(ref.tabId, consent, payload);
          if (options?.navigateUrl !== undefined) {
            await ctx.tabs.navigate(ref.tabId, options.navigateUrl, options.deadlineAt);
          }
        } catch (err) {
          if (err instanceof BrowserStateConsentError) {
            throw new EffectRefusedError(
              refusal(err.code === "params_not_allowed" ? "params_not_allowed" : "unavailable", err.message),
            );
          }
          throw err;
        }
      },
      options?.deadlineAt,
      true,
    );
    return receipt.kind === "dispatched" && importReceipt !== undefined ? { receipt, value: importReceipt } : { receipt };
  },
});
