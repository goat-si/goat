// Takeover control & navigation RPC helpers extracted from RemoteBrowserLiveView.tsx
// to keep every browser live-view module strictly <= 600 lines.
import type { ScopedThreadRef } from "@goat2/contracts";
import type { LiveViewControlState, MachineRef } from "@goat2/contracts-rs";

import type { HostClient } from "../host/client.ts";
import type { WebTranslationKey } from "../i18n/index";
import { toastManager } from "../components/ui/toast";
import { getClientSettings } from "../hooks/useSettings";
import { useRightPanelStore } from "../rightPanelStore";
import { clearLiveViewControl } from "../preview-sessions/livePictureSource";
import {
  remoteBrowserErrorMessage,
  resolveRemoteBrowserAddressInput,
  siteLabelForUrl,
} from "./remoteBrowserInput";
import { noteRemoteBrowserTabUrl, replaceRemoteBrowserSurface } from "./remoteBrowserTabs";
import { resolveSearchUrlTemplate } from "@goat2/client/runtime/shared/preview";
import type { BrowserLiveThread } from "./remoteBrowserHooks";

export interface LiveControlTargetInput {
  readonly threadId: string;
  readonly machine?: MachineRef;
  readonly surface: "browser";
  readonly tabId?: string;
}

type TranslateFn = (key: WebTranslationKey, vars?: Record<string, string | number>) => string;

export function executeTakeControlRpc(args: {
  readonly client: HostClient;
  readonly liveControlTarget: LiveControlTargetInput;
  readonly machineName: string;
  readonly t: TranslateFn;
  readonly onFocused: () => void;
  readonly setControlBusy: (busy: boolean) => void;
}): Promise<boolean> {
  const { client, liveControlTarget, machineName, t, onFocused, setControlBusy } = args;
  setControlBusy(true);
  return Promise.resolve(client.liveViewTakeControl(liveControlTarget))
    .then(
      (res) => {
        if (!res.ok) {
          toastManager.add({
            type: "error",
            title: t("browser.remote.takeControlFailed", { machine: machineName }),
            description: remoteBrowserErrorMessage(res, t("browser.remote.takeControlFailed", { machine: machineName })),
          });
          return false;
        }
        const ctrl = res.value?.liveViewControl;
        if (ctrl?.controller === "anotherViewer") {
          toastManager.add({
            type: "error",
            title: t("browser.remote.anotherViewer"),
          });
          return false;
        }
        onFocused();
        return ctrl?.controller === "you";
      },
      (error) => {
        toastManager.add({
          type: "error",
          title: t("browser.remote.takeControlFailed", { machine: machineName }),
          description: remoteBrowserErrorMessage(error, t("browser.remote.takeControlFailed", { machine: machineName })),
        });
        return false;
      },
    )
    .finally(() => setControlBusy(false));
}

export function executeReleaseControlRpc(args: {
  readonly client: HostClient;
  readonly liveControlTarget: LiveControlTargetInput;
  readonly liveControl: LiveViewControlState | null;
  readonly machineName: string;
  readonly t: TranslateFn;
  readonly setControlBusy: (busy: boolean) => void;
}): void {
  const { client, liveControlTarget, liveControl, machineName, t, setControlBusy } = args;
  setControlBusy(true);
  const effectiveTabId = liveControl?.tabId ?? liveControlTarget.tabId;
  void Promise.resolve(
    client.liveViewReleaseControl({
      ...liveControlTarget,
      ...(effectiveTabId ? { tabId: effectiveTabId } : {}),
    }),
  )
    .then(
      (res) => {
        if (!res.ok) {
          toastManager.add({
            type: "error",
            title: t("browser.remote.releaseControlFailed", { machine: machineName }),
            description: remoteBrowserErrorMessage(res, t("browser.remote.releaseControlFailed", { machine: machineName })),
          });
        }
      },
      (error) => {
        toastManager.add({
          type: "error",
          title: t("browser.remote.releaseControlFailed", { machine: machineName }),
          description: remoteBrowserErrorMessage(error, t("browser.remote.releaseControlFailed", { machine: machineName })),
        });
      },
    )
    .finally(() => setControlBusy(false));
}

export function executeNavigateRpc(args: {
  readonly client: HostClient;
  readonly rawValue: string;
  readonly openNewTab: boolean;
  readonly thread: BrowserLiveThread;
  readonly threadRef: ScopedThreadRef;
  readonly tabId: string | null;
  readonly panelKey: string;
  readonly isRemote: boolean;
  readonly controlStoreThreadId: string;
  readonly machineName: string;
  readonly t: TranslateFn;
  readonly setNavigating: (busy: boolean) => void;
  readonly onResetAddressDraft: () => void;
}): void {
  const {
    client,
    rawValue,
    openNewTab,
    thread,
    threadRef,
    tabId,
    panelKey,
    isRemote,
    controlStoreThreadId,
    machineName,
    t,
    setNavigating,
    onResetAddressDraft,
  } = args;
  const normalized = resolveRemoteBrowserAddressInput(
    rawValue,
    resolveSearchUrlTemplate(getClientSettings()),
  );
  if (!normalized.ok) {
    toastManager.add({
      type: "error",
      title: t("browser.remote.navigateFailed", { machine: machineName }),
      description: t("browser.remote.addressPlaceholder", { machine: machineName }),
    });
    return;
  }
  const resolved = normalized.url;
  setNavigating(true);
  void Promise.resolve(
    client.liveViewNavigate({
      threadId: thread.threadId,
      ...(thread.machine ? { machine: thread.machine } : {}),
      ...(tabId && !openNewTab ? { tabId } : {}),
      url: resolved,
      ...(openNewTab ? { openNewTab: true } : {}),
    }),
  )
    .then(
      (res) => {
        if (!res.ok) {
          toastManager.add({
            type: "error",
            title: t("browser.remote.navigateFailed", { machine: machineName }),
            description: remoteBrowserErrorMessage(res, t("browser.remote.navigateFailed", { machine: machineName })),
          });
          return;
        }
        const returnedTabId = res.value?.liveViewControl?.tabId ?? tabId;
        const siteLabel = siteLabelForUrl(resolved);
        if (returnedTabId) {
          noteRemoteBrowserTabUrl(panelKey, returnedTabId, resolved, siteLabel);
        }
        onResetAddressDraft();
        if (returnedTabId && (openNewTab || tabId === null || returnedTabId !== tabId)) {
          if (isRemote && !openNewTab && returnedTabId !== tabId) {
            clearLiveViewControl(client, {
              threadId: controlStoreThreadId,
              surface: "browser",
              tabId: returnedTabId,
            });
            clearLiveViewControl(client, {
              threadId: controlStoreThreadId,
              surface: "browser",
            });
          }
          if (openNewTab) {
            useRightPanelStore.getState().openBrowser(threadRef, returnedTabId);
          } else {
            replaceRemoteBrowserSurface(threadRef, tabId, returnedTabId);
          }
        }
      },
      (error) => {
        toastManager.add({
          type: "error",
          title: t("browser.remote.navigateFailed", { machine: machineName }),
          description: remoteBrowserErrorMessage(error, t("browser.remote.navigateFailed", { machine: machineName })),
        });
      },
    )
    .finally(() => setNavigating(false));
}
