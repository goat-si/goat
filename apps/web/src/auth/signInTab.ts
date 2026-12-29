import { openSafeExternalUrl, sanitizeExternalUrl } from "../settings/safeExternalUrl.ts";
import { closeReservedTab, hasDesktopOpener, openInDesktopBrowser, pointReservedTab, reserveBrowserTab } from "./browserTab.ts";
import { beginCloudSignIn, CloudSignInUnavailableError, type CloudAuthProvider } from "./cloudAccountClient.ts";

export { hasDesktopOpener, openInDesktopBrowser };

// `opened` includes flows without a page. A blocked opener needs a fallback link. `unavailable`
// means no host, and the account store holds the error for `failed`.
export type SignInStart = "opened" | "blocked" | "unavailable" | "failed";

/** Call from the tap handler itself: a plain browser's tab is reserved synchronously, before any await. */
export function startSignInFromTap(provider: CloudAuthProvider, onOpenExternalUrl?: (url: string) => void): Promise<SignInStart> {
  // Desktop IPC and embedder hooks can open the page after the host responds.
  const usesDesktop = onOpenExternalUrl === undefined && hasDesktopOpener();
  const usesOpener = onOpenExternalUrl !== undefined || usesDesktop;
  const tab = usesOpener ? null : reserveBrowserTab();
  return beginCloudSignIn(provider).then(
    (flow): SignInStart | Promise<SignInStart> => {
      const url = flow?.verificationUrl ? sanitizeExternalUrl(flow.verificationUrl) : null;
      if (url === null) {
        closeReservedTab(tab);
        return "opened";
      }
      if (usesDesktop) {
        return openInDesktopBrowser(url).then((opened): SignInStart => (opened ? "opened" : "blocked"));
      }
      if (usesOpener) {
        openSafeExternalUrl(url, onOpenExternalUrl);
        return "opened";
      }
      return pointReservedTab(tab, url) ? "opened" : "blocked";
    },
    (err: unknown): SignInStart => {
      closeReservedTab(tab);
      return err instanceof CloudSignInUnavailableError ? "unavailable" : "failed";
    },
  );
}

// Call during the tap to avoid popup blockers. Clear the warning only on success.
// An embedder hook counts as success because it returns no status.
export function reopenSignInPageFromTap(url: string, onOpenExternalUrl?: (url: string) => void): Promise<boolean> {
  const safeUrl = sanitizeExternalUrl(url);
  if (safeUrl === null) return Promise.resolve(false);
  if (onOpenExternalUrl !== undefined) {
    onOpenExternalUrl(safeUrl);
    return Promise.resolve(true);
  }
  if (hasDesktopOpener()) return openInDesktopBrowser(safeUrl);
  return Promise.resolve(pointReservedTab(reserveBrowserTab(), safeUrl));
}
