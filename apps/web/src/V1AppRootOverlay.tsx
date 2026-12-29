// App-root v1 overlay host (mirrors GOAT v1 apps/web/src/routes/__root.tsx:164-169, :276).
// Mounts ToastProvider + AnchoredToastProvider + ConfirmDialogHost once inside a sibling [data-v1] boundary so v1 CSS
// never leaks onto Paper surfaces, while wrapping children in a non-DOM context provider so sub-screens see
// useHasAppRootToastProvider() === true on render 1 with zero fallback-provider remount flicker.
import { createContext, useContext, useSyncExternalStore, type ReactNode } from "react";
import { toastManager } from "./components/ui/toast";
import { AppAnchoredToastProvider, AppToastProvider } from "./popup/AppToasts.tsx";
import { registerSettingsScopeToast } from "./settings/settingsScopeToast.ts";
import { V1Boundary } from "./V1Boundary";
import { ConfirmDialogHost } from "./ConfirmDialogHost";
import { CloudHandoffHost } from "./cloud-agents/CloudSlots.tsx";
import { deferredDialog, deferredOverlay } from "./deferredDialog.ts";
import { closeHistorySearch, useHistorySearchTarget, type HistoryTarget } from "./historySearch/historySearch.ts";
import type { ThreadCleanup } from "./sidebar/threadCleanup.ts";
import { showThreadCleanup, useOpenThreadCleanup } from "./sidebar/threadCleanupStore.ts";
import { RenameThreadDialogHost } from "./RenameThreadDialog";
import { ThemeCssRejectionNotice } from "./ThemeCssRejectionNotice";

const DeferredHistorySearchDialog = deferredDialog<{ readonly target: HistoryTarget | null }>(
  () => import("./historySearch/HistorySearchDialog").then((m) => m.HistorySearchDialogHost),
  (props) => props.target !== null,
  () => closeHistorySearch(),
);

function LazyHistorySearchDialogHost() {
  const target = useHistorySearchTarget();
  return <DeferredHistorySearchDialog target={target} />;
}

const DeferredThreadCleanupDialog = deferredOverlay<{ readonly cleanup: ThreadCleanup }>(
  () => import("./sidebar/ThreadCleanupDialog.tsx").then((m) => m.ThreadCleanupDialog),
  () => showThreadCleanup(null),
);

function LazyThreadCleanupDialogHost() {
  const cleanup = useOpenThreadCleanup();
  return cleanup ? <DeferredThreadCleanupDialog cleanup={cleanup} /> : null;
}

registerSettingsScopeToast((type, title, description) => {
  toastManager.add({
    type,
    title,
    ...(description ? { description } : {}),
  });
});

const AppRootToastContext = createContext(false);

let mountedRootToastProviders = 0;
const rootOverlayListeners = new Set<() => void>();

function notifyRootOverlayListeners(): void {
  for (const listener of rootOverlayListeners) listener();
}

export function hasAppRootToastProvider(): boolean {
  return mountedRootToastProviders > 0;
}

export function subscribeAppRootToastProvider(listener: () => void): () => void {
  rootOverlayListeners.add(listener);
  return () => {
    rootOverlayListeners.delete(listener);
  };
}

/** True on render 1 when inside V1AppRootOverlay (prevents duplicate ToastProviders and frame-1 remount flicker). */
export function useHasAppRootToastProvider(): boolean {
  const fromContext = useContext(AppRootToastContext);
  const fromMount = useSyncExternalStore(
    subscribeAppRootToastProvider,
    hasAppRootToastProvider,
    hasAppRootToastProvider,
  );
  return fromContext || fromMount;
}

/** Counts the root overlay while its element is on the page. */
function countRootToastProvider(overlay: HTMLDivElement | null) {
  if (!overlay) return undefined;
  mountedRootToastProviders += 1;
  notifyRootOverlayListeners();
  return () => {
    mountedRootToastProviders = Math.max(0, mountedRootToastProviders - 1);
    notifyRootOverlayListeners();
  };
}

/** Mounts ToastProvider + AnchoredToastProvider + ConfirmDialogHost once for the whole app lifetime. */
export function V1AppRootOverlay({ children }: { readonly children?: ReactNode }) {
  return (
    <AppRootToastContext.Provider value={true}>
      <V1Boundary ref={countRootToastProvider} data-app-overlays="" style={{ display: "contents" }}>
        <AppToastProvider>
          <AppAnchoredToastProvider>
            <ConfirmDialogHost />
            <RenameThreadDialogHost />
            <CloudHandoffHost />
            <LazyHistorySearchDialogHost />
            <LazyThreadCleanupDialogHost />
            <ThemeCssRejectionNotice />
          </AppAnchoredToastProvider>
        </AppToastProvider>
      </V1Boundary>
      {children}
    </AppRootToastContext.Provider>
  );
}

/**
 * Fallback wrapper for v1 sub-screens that may be rendered in isolation (standalone browser tests without App.tsx):
 * renders local ToastProvider + AnchoredToastProvider only when V1AppRootOverlay is not already mounted at app root.
 */
export function FallbackToastProviders({ children }: { readonly children: ReactNode }) {
  const hasRoot = useHasAppRootToastProvider();
  if (hasRoot) return <>{children}</>;
  return (
    <AppToastProvider>
      <AppAnchoredToastProvider>{children}</AppAnchoredToastProvider>
    </AppToastProvider>
  );
}
