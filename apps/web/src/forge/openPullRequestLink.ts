// Seam (lane F, wp7 / message markdown; wired to GOAT 2 Forge right panel): replaces v1 apps/web/src/lib/openPullRequestLink.ts @916b5cc.
// Opens recognized change-request URLs in the active thread's right panel when in-app PR links and host forge capability are active;
// returns false otherwise (no active thread, non-PR URL, forge disabled, or modified click) so external fallback runs.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { sourceControlClients } from "@goat2/client/runtime/sourceControlClients";
import type { EnvironmentId, ScopedThreadRef } from "@goat2/contracts";
import type { MouseEvent } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { stackedThreadToast, toastManager } from "../components/ui/toast";
import { canShowRightPanel } from "../rightPanel/panelHost";
import { openPanelTab } from "../rightPanel/openPanelTab";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { usePanelThreadRef } from "../rightPanel/panelThreadContext";
import { useOpenLink } from "../browser/useOpenLink";
import { useForgeCapability } from "../forge/forgePort";
import { timelineHostAtom } from "../timeline/hostItems";
import { useClientSettings } from "../hooks/useSettings";

function hasPullRequestAnchor(url: string): boolean {
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return false;
  }
  if (parsed.hash.length > 1) return true;
  const tab = /\/(?:pulls?|-\/merge_requests)\/\d+\/([a-z]+)(?:\/(.*))?$/i.exec(parsed.pathname);
  const section = tab?.[1]?.toLowerCase();
  const rest = tab?.[2] ?? "";
  if (section === "files" || section === "changes" || section === "diffs") return true;
  if (section === "commits") return rest === "" || /^[a-f0-9]{40}\/?$/i.test(rest);
  if (section === "checks" || section === "pipelines") return rest === "";
  return false;
}

function shouldOpenPullRequestExternally(
  event: Pick<MouseEvent<HTMLElement>, "metaKey" | "ctrlKey"> &
    Partial<Pick<MouseEvent<HTMLElement>, "button">>,
): boolean {
  return event.metaKey || event.ctrlKey || event.button === 1;
}

export function useOpenChangeRequestLink(
  threadRef?: ScopedThreadRef,
  panelRef?: ScopedThreadRef,
): (
  event: Pick<MouseEvent<HTMLElement>, "preventDefault" | "stopPropagation" | "metaKey" | "ctrlKey"> &
    Partial<Pick<MouseEvent<HTMLElement>, "button">>,
  targetUrl: string,
  targetThreadRef?: ScopedThreadRef,
  targetEnvironmentId?: EnvironmentId,
) => boolean {
  const openInApp = useClientSettings((settings) => settings.pullRequestLinksOpenInApp);
  const client = useOptionalHostClient() ?? appAtomRegistry.get(timelineHostAtom);
  const forgeEnabled = useForgeCapability(client);
  const mountedPanelRef = usePanelThreadRef(threadRef);

  return (event, targetUrl, targetThreadRef, _targetEnvironmentId) => {
    if (!openInApp || !forgeEnabled || shouldOpenPullRequestExternally(event)) return false;
    const resolvedPanelRef = panelRef ?? targetThreadRef ?? mountedPanelRef;
    // Where the panel cannot be shown the link opens in the browser, as any other web link there.
    if (resolvedPanelRef === undefined || !canShowRightPanel(resolvedPanelRef)) return false;
    const parsed = sourceControlClients.parseChangeRequestUrl(targetUrl)?.link;
    if (parsed === undefined) return false;

    const host = parsed.authority ?? parsed.host;
    const revealUrl = hasPullRequestAnchor(targetUrl) ? targetUrl : undefined;
    event.preventDefault();
    event.stopPropagation();
    openPanelTab(resolvedPanelRef, (store) =>
      store.openPullRequest(resolvedPanelRef, {
        projectId: "forge",
        ...(host === undefined ? {} : { host }),
        repository: parsed.repository,
        number: parsed.number,
        url: targetUrl,
        ...(revealUrl === undefined ? {} : { revealUrl }),
      }),
    );
    return true;
  };
}

export function useOpenPrLink(threadRef?: ScopedThreadRef) {
  const t = useWebT();
  const openChangeRequest = useOpenChangeRequestLink(threadRef);
  const openLink = useOpenLink(threadRef);
  return (event: MouseEvent<HTMLElement>, prUrl: string, targetThreadRef?: ScopedThreadRef): boolean => {
    if (event.button > 1) return false;
    event.stopPropagation();
    const openInBrowser = shouldOpenPullRequestExternally(event);
    const isAnchor =
      event.currentTarget instanceof HTMLAnchorElement && event.currentTarget.href.length > 0;
    // Native links handle modified clicks; buttons still need openExternal.
    if (openInBrowser && isAnchor) return false;

    event.preventDefault();
    if (!openInBrowser && openChangeRequest(event, prUrl, targetThreadRef)) return true;

    void openLink(prUrl, { event, threadRef: targetThreadRef }).catch((error: unknown) => {
      console.error(error);
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: t("pullRequestPanel.openLinkFailedTitle"),
          description: error instanceof Error ? localizeHostError(error.message) : t("pullRequestPanel.genericError"),
        }),
      );
    });
    return false;
  };
}
