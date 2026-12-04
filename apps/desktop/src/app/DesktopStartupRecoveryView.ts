import { nativeText, type NativeLocale } from "../i18n/nativeMessages.ts";
import type { DesktopUpdateState } from "@goat/contracts";
import type { BackendStartupFailure } from "../backend/DesktopBackendStartup.ts";

export const ACTION_ORIGIN = "https://startup-recovery.invalid";
export const STARTUP_RECOVERY_ACTIONS = [
  "update",
  "reinstall",
  "releases",
  "copy",
  "quit",
] as const;
export type StartupRecoveryAction = (typeof STARTUP_RECOVERY_ACTIONS)[number];

type StartupRecoveryOffer =
  | { readonly _tag: "Checking" }
  | { readonly _tag: "Update"; readonly version: string }
  | { readonly _tag: "Downloading"; readonly version: string; readonly percent: number | null }
  | { readonly _tag: "Reinstall"; readonly version: string }
  | { readonly _tag: "Releases" };

export function resolveStartupRecoveryOffer(
  update: DesktopUpdateState,
  lastStartedVersion: string | null,
): StartupRecoveryOffer {
  if (update.status === "downloading" && update.availableVersion !== null) {
    return {
      _tag: "Downloading",
      version: update.availableVersion,
      percent: update.downloadPercent,
    };
  }
  const version =
    update.downloadedVersion ?? (update.status === "available" ? update.availableVersion : null);
  if (version !== null && version !== update.notAppliedVersion) {
    return { _tag: "Update", version };
  }
  if (update.enabled && (update.status === "idle" || update.status === "checking")) {
    return { _tag: "Checking" };
  }
  if (lastStartedVersion !== null && lastStartedVersion !== update.currentVersion) {
    return { _tag: "Reinstall", version: lastStartedVersion };
  }
  return { _tag: "Releases" };
}

const escapeHtml = (value: string) =>
  value.replace(
    /[&<>"']/g,
    (char) =>
      ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[char] ?? char,
  );

const actionLink = (action: StartupRecoveryAction, label: string) =>
  `<a href="${ACTION_ORIGIN}/${action}">${escapeHtml(label)}</a>`;

function describeOffer(offer: StartupRecoveryOffer, locale: NativeLocale) {
  switch (offer._tag) {
    case "Checking":
      return { text: nativeText(locale, "Checking for a GOAT update…"), action: "" };
    case "Downloading":
      return {
        text: nativeText(
          locale,
          "Downloading GOAT {version}…",
          offer.percent === null
            ? offer.version
            : `${offer.version} (${Math.floor(offer.percent / 10) * 10}%)`,
        ),
        action: "",
      };
    case "Update":
      return {
        text: nativeText(
          locale,
          "GOAT {version} is available. Install it and restart to try again.",
          offer.version,
        ),
        action: actionLink("update", nativeText(locale, "Update to {version}", offer.version)),
      };
    case "Reinstall":
      return {
        text: nativeText(
          locale,
          "GOAT {version} started successfully on this computer. You can download and reinstall it.",
          offer.version,
        ),
        action: actionLink("reinstall", nativeText(locale, "Download {version}", offer.version)),
      };
    case "Releases":
      return {
        text: nativeText(locale, "Download another GOAT release to recover."),
        action: actionLink("releases", nativeText(locale, "Download GOAT")),
      };
  }
}

export function buildStartupRecoveryHtml(input: {
  readonly locale?: NativeLocale;
  readonly appVersion: string;
  readonly failure: BackendStartupFailure;
  readonly offer: StartupRecoveryOffer;
  readonly logDir: string;
  readonly updateMessage?: string | null;
}) {
  const locale = input.locale ?? "en";
  const title = escapeHtml(nativeText(locale, "GOAT could not start"));
  const offer = describeOffer(input.offer, locale);
  return `<!doctype html><html lang="${locale}"><head><meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
<title>${title}</title><style>
:root{color-scheme:light dark;font:14px/1.6 system-ui,-apple-system,'Segoe UI',sans-serif;background:#fff;color:#1f2937}
@media(prefers-color-scheme:dark){:root{background:#171717;color:#f8fafc}}
body{margin:24px}h1{font-size:22px;line-height:1.3}p{margin:12px 0}nav{display:flex;flex-wrap:wrap;gap:16px;margin:20px 0}
a{color:inherit;text-underline-offset:4px}pre{max-height:180px;overflow:auto;padding:12px;border:1px solid #80808060;border-radius:8px;white-space:pre-wrap;overflow-wrap:anywhere;font:12px/1.5 ui-monospace,monospace}
footer{font-size:12px;opacity:.7;overflow-wrap:anywhere}
</style></head><body><h1>${title}</h1>
<p>${escapeHtml(input.failure.reason)}</p><p>${escapeHtml(offer.text)}</p>
${input.updateMessage ? `<p role="status">${escapeHtml(input.updateMessage)}</p>` : ""}
<nav>${offer.action}${actionLink("copy", nativeText(locale, "Copy details"))}${actionLink("quit", nativeText(locale, "Quit GOAT"))}</nav>
<pre>${escapeHtml(input.failure.output.trim() || nativeText(locale, "The server wrote no output."))}</pre>
<footer>${escapeHtml(nativeText(locale, "GOAT {version} keeps trying in the background.", input.appVersion))}<br>${escapeHtml(nativeText(locale, "Logs"))}: ${escapeHtml(input.logDir)}</footer>
</body></html>`;
}
