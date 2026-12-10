import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { desktopText } from "../i18n/desktopText.ts";
import type { DesktopUpdateErrorDetail, DesktopUpdateStatus } from "./updateMachine.ts";
// Adapted from apps/desktop/src/updates/updateFailures.ts:30-109 @ 916b5ccc1b2.
export class UpdaterRequestStalledError extends Error {}
function errorTag(cause: unknown): string {
  if (cause instanceof Error) return cause.name;
  if (cause === null) return "null";
  return typeof cause;
}

function redactMessage(message: string): string {
  return (message.split(/[\r\n]/, 1)[0] ?? "")
    .replace(/\b(?:https?|file):\/\/[^\s"'<>]+/gi, () => desktopText("updateRedactedUrl"))
    .replace(/\b(?:Bearer|Basic)\s+[^\s,;]+/gi, () => desktopText("updateRedactedCredential"))
    .replace(
      /\b(?:authorization|proxy-authorization|cookie|set-cookie)\s*[:=].*$/gi,
      () => desktopText("updateRedactedHeader"),
    )
    .replace(
      /\b[\w-]*(?:token|password|secret|credential|api[_-]?key)[\w-]*\s*[:=]\s*(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi,
      () => desktopText("updateRedactedCredential"),
    )
    .slice(0, 512)
    .replace(/\p{Surrogate}$/u, "");
}

function summarizeCause(cause: unknown, depth: number): string {
  if (depth >= 3) return desktopText("updateTruncatedCause");
  if (typeof cause === "string") return redactMessage(cause);
  if (typeof cause !== "object" || cause === null) return errorTag(cause);

  const error = cause as {
    readonly message?: unknown;
    readonly code?: unknown;
    readonly cause?: unknown;
  };
  const code =
    typeof error.code === "string" && /^[A-Z][A-Z0-9_]{0,127}$/.test(error.code)
      ? ` [${error.code}]`
      : "";
  const visibleMessage = cause instanceof UpdateDiagnostic ? cause.localizedMessage() : error.message;
  const message = typeof visibleMessage === "string" ? `: ${redactMessage(visibleMessage)}` : "";
  const current = `${errorTag(cause)}${code}${message}`;
  return error.cause === undefined ? current : desktopText("updateNestedCause", { error: current, cause: summarizeCause(error.cause, depth + 1) });
}

export function describeUpdateErrorCause(cause: unknown): string {
  try {
    return summarizeCause(cause, 0)
      .slice(0, 1024)
      .replace(/\p{Surrogate}$/u, "");
  } catch {
    return "UnknownError";
  }
}

export function checkFailureMessage(reason: string): string {
  return desktopText("updateCheckReason", { reason });
}

/**
 * Lifted from GOAT 1 #3993 (P1-04.3 item 4; never merged there): an installer's own filesystem code becomes guidance the
 * person can act on. Package managers and servers can return unrelated errors, so only the installer's code counts.
 */
export function installFailureMessage(cause: unknown, fallback: string): string {
  if (typeof cause !== "object" || cause === null) return fallback;
  switch (Object.getOwnPropertyDescriptor(cause, "code")?.value) {
    case "EACCES":
    case "EPERM":
      return desktopText("updateAccessDenied");
    case "EROFS":
      return desktopText("updateReadOnly");
    default:
      return fallback;
  }
}

export function downloadFailureMessage(cause: unknown): string {
  return cause instanceof UpdaterRequestStalledError
    ? desktopText("updateDownloadStopped", { reason: cause.message })
    : desktopText("updateDownloadFailed", { reason: describeUpdateErrorCause(cause) });
}

/**
 * electron-updater reports a failed check with this "error" detail. A check that outlived
 * its deadline can fail later, while a download or install that has nothing to do with it runs.
 */
export function isAbandonedCheckFailure(detail: unknown, activeAction: string | undefined) {
  return (
    typeof detail === "string" &&
    detail.startsWith("Cannot check for updates") &&
    activeAction !== undefined &&
    activeAction !== "check"
  );
}

/** Classifies staging/restart errors into typed FSM error statuses and structured details. */
export function classifyTypedUpdateError(
  error: unknown,
  context: DesktopUpdateErrorDetail["context"],
  message: string,
  extra: { readonly logPath?: string; readonly manualDownloadVersion?: string } = {},
): { readonly status: DesktopUpdateStatus; readonly detail: DesktopUpdateErrorDetail } {
  const errObj = typeof error === "object" && error !== null
    ? (error as { code?: unknown; textId?: unknown; requiredBytes?: unknown; availableBytes?: unknown })
    : null;
  const code = typeof errObj?.code === "string" ? errObj.code : null;
  const textId = typeof errObj?.textId === "string" ? errObj.textId : null;
  const requiredBytes = typeof errObj?.requiredBytes === "number" ? errObj.requiredBytes : undefined;
  const availableBytes = typeof errObj?.availableBytes === "number" ? errObj.availableBytes : undefined;

  if (code === "ENOSPC" || code === "EDQUOT" || requiredBytes !== undefined) {
    return {
      status: "error_disk_space",
      detail: {
        context,
        code: code ?? "ENOSPC",
        message,
        ...(requiredBytes !== undefined ? { requiredBytes } : {}),
        ...(availableBytes !== undefined ? { availableBytes } : {}),
        ...(extra.logPath ? { logPath: extra.logPath } : {}),
        ...(extra.manualDownloadVersion ? { manualDownloadVersion: extra.manualDownloadVersion } : {}),
      },
    };
  }
  if (
    code === "EROFS" ||
    textId === "updateInstallTranslocated" ||
    textId === "updateInstallReadOnly" ||
    textId === "updateInstallReadOnlyVolume" ||
    textId === "updateInstallLinuxFlatpak" ||
    textId === "updateInstallLinuxSnap" ||
    textId === "updateInstallLinuxNix" ||
    textId === "updateInstallLinuxReadOnly"
  ) {
    return {
      status: "error_translocated_or_readonly",
      detail: {
        context,
        code: code ?? textId,
        message,
        ...(extra.logPath ? { logPath: extra.logPath } : {}),
        ...(extra.manualDownloadVersion ? { manualDownloadVersion: extra.manualDownloadVersion } : {}),
      },
    };
  }
  if (code === "EACCES" || code === "EPERM" || textId === "updateInstallNeedsAdmin") {
    return {
      status: "error_permission",
      detail: {
        context,
        code: code ?? textId ?? "EACCES",
        message,
        ...(extra.logPath ? { logPath: extra.logPath } : {}),
        ...(extra.manualDownloadVersion ? { manualDownloadVersion: extra.manualDownloadVersion } : {}),
      },
    };
  }
  return {
    status: "error_retryable",
    detail: {
      context,
      code: code ?? textId,
      message,
      ...(extra.logPath ? { logPath: extra.logPath } : {}),
      ...(extra.manualDownloadVersion ? { manualDownloadVersion: extra.manualDownloadVersion } : {}),
    },
  };
}
