// The app root: scene gating, the providers and app-wide mounts around the workspace.
import { Suspense, useEffect, useState, type ReactNode } from "react";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { StorageCleanupFeed } from "@goat2/client";
import { type UiStore } from "../ui-state/uiState.ts";
import { FaceGallery, type RenderFace } from "@goat2/bot-face";
import { ThreadNotifications } from "../notifications/ThreadNotifications.tsx";
import { ComputerUseEmergencyStopCoordinator, RemoteViewerIndicator, DeviceSystemCoordinator, connectAppearanceHost, mountAppearanceGuard, connectKeybindingsHost, connectSnoozeSettings, Goat2BrowserHost, installProviderPort, installDiskUsagePort, installCleanupPort, installStorageCleanupSettingsWrite, installWorkspaceRestorePort, V1WorktreeCleanupNotice, V1DiskPressureNotificationCoordinator, V1AppRootOverlay, V1ProjectCloneToastCoordinator, setHostProjectClones, V1Boundary, V1BotFaceAt } from "../surfaces.shell.ts";
import { InboxBridge } from "../inbox/InboxBridge.tsx";
import { hostProviderPort, type HostProviderPort } from "../providers/hostProviderPort.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import { startThreadPopoutOutboxAdoption } from "../desktop/threadPopoutOutbox.ts";
import { reconcileAccountReturn } from "../auth/cloudAccountClient.ts";
import { requestSignInReconcile } from "../auth/signInReconcile.ts";
import { useDesktopStrings } from "../desktop/useDesktopStrings.ts";
import { LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { configureCloudAccountFakeScene, isAuthGateFakeScene } from "../auth/cloudAccountClient.ts";
import { configureFleetRuntimeFakeMode } from "../fleet/fleetRuntimeClient.ts";
import { configureRemoteMcpFakeMode } from "../fleet/remoteMcpClient.ts";
import { bootstrapHostedAuthIfNeeded } from "../hosted/hostedAuth.ts";
import { configureHostedFakeScene, extractAndStripPairingFragment, isHostedBrowserOrigin, isHostedFakeScene } from "../hosted/hostedRuntime.ts";
import { DesktopRestartCoordinator } from "../desktop/RestartCoordinators.tsx";
import { mountPrivacyMask } from "../privacy/privacyMaskController.ts";
import { Disconnected } from "./workspaceParts.tsx";
import { Workspace } from "./Workspace.tsx";

const loadTrayMenuFeed = () => import("../desktop/trayMenuFeed.ts");

export function applyHostedOriginSceneGate(scene: string | null, hostedOrigin = isHostedBrowserOrigin()): string | null {
  if (hostedOrigin) {
    void bootstrapHostedAuthIfNeeded({ hostedOrigin: true });
    extractAndStripPairingFragment();
    return null;
  }
  if (isAuthGateFakeScene(scene)) {
    configureCloudAccountFakeScene(scene);
    configureFleetRuntimeFakeMode(scene === "fleet-unified");
  }
  if (scene === "fleet-remote-mcp") {
    configureFleetRuntimeFakeMode(true);
    configureRemoteMcpFakeMode(true, "active");
  } else if (scene === "fleet-unified") {
    configureRemoteMcpFakeMode(true, "off");
  }
  if (isHostedFakeScene(scene)) {
    configureHostedFakeScene(scene);
    // The QR sign-in with its key crypto is the sign-in gate's chunk; only its own scene needs it here.
    if (scene === "hosted-qr") void import("../hosted/hostedQrAuth.ts").then((m) => m.configureHostedQrFakeScene("hosted-qr"));
  }
  return scene;
}

export function App({ ui: store, scene }: { ui: UiStore; scene: string | null }) {
  useDesktopStrings();
  const effectiveScene = applyHostedOriginSceneGate(scene);
  const refused = useHostSelector((s) => s.accessRefused, Object.is);
  if (refused && !isHostedBrowserOrigin()) return <Disconnected />;
  if (effectiveScene === "2D0-1") return <div style={{ height: "100%", overflow: "auto" }}><FaceGallery renderFace={(face, size, state) => <GalleryFace face={face} size={size} state={state} />} /></div>;
  // The inbox bridge stays mounted in every mode: the rail count and the inbox read it (gap G6).
  // Thread notifications run in every mode too (P5-N; v1 starts them at app start).
  // Built-in browser tabs are hosted once at the app root (P3-B; v1 mounts ElectronBrowserHost at its root): a tab's
  // <webview> keeps its page while its panel tab is hidden or another thread is open.
  // App-root overlays (ToastProvider, AnchoredToastProvider, ConfirmDialogHost) stay mounted across every mode inside
  // a sibling [data-v1] boundary, while a non-DOM context tells sub-screens on render 1 not to mount duplicate toasts.
  return <WithProviders><V1AppRootOverlay><InboxBridge /><NotificationsMount ui={store} /><ProjectCloneMount /><ComputerUseEmergencyStopCoordinator /><RemoteViewerIndicator /><DeviceSystemCoordinator />
    {/* v1 routes/__root.tsx:273-274: keep disk and cleanup notices mounted in every mode. */}
    <V1Boundary style={{ display: "contents" }}><V1DiskPressureNotificationCoordinator /><V1WorktreeCleanupNotice /><DesktopRestartCoordinator /></V1Boundary>
    <V1Boundary data-browser-host-root="" style={{ display: "contents" }}><LazyRouteBoundary route="browser-host"><Suspense fallback={null}><Goat2BrowserHost /><LazyRouteLoaded route="browser-host" /></Suspense></LazyRouteBoundary></V1Boundary>
    <Workspace ui={store} scene={effectiveScene} /></V1AppRootOverlay></WithProviders>;
}

function ProjectCloneMount() {
  const client = useClient();
  // oxlint-disable-next-line goat/react-effect-budget -- bridges the host clone subscription to the app-root coordinator
  useEffect(() => client.watchProjectClones((feed) => setHostProjectClones(feed.clones)), [client]);
  return <V1Boundary style={{ display: "contents" }}><V1ProjectCloneToastCoordinator /></V1Boundary>;
}

/** Thread notifications and the dock badge (the count of what waits on the person, PRD part6/health.md 알림). */
function NotificationsMount({ ui }: { ui: UiStore }) {
  const client = useClient();
  useEffect(() => {
    const bridge = window.goat2Desktop;
    if (!bridge) return;
    // The tray menu feed is its own chunk (only the desktop app runs it), started once it arrives after the first frame.
    let stopTrayFeed: (() => void) | null = null;
    let disposed = false;
    void loadTrayMenuFeed().then(
      ({ startTrayMenuFeed }) => {
        if (!disposed) stopTrayFeed = startTrayMenuFeed(client, ui, bridge);
      },
      (error: unknown) => console.error("GOAT 2 tray menu feed did not load", error),
    );
    // P15: messages a closed thread popout still had come back here (desktop/threadPopoutOutbox.ts).
    const stopPopoutOutboxes = startThreadPopoutOutboxAdoption(client, bridge.threadPopouts);
    return () => {
      disposed = true;
      stopPopoutOutboxes();
      stopTrayFeed?.();
    };
  }, [client, ui]);
  return <ThreadNotifications ui={ui} />;
}

/** One provider port per host client: the GOAT 2 provider screens read it from context, the lifted v1 seam from
 * installProviderPort (docs/part2/provider-wire.md). A desktop thread popout (popout/ThreadPopoutRoute.tsx) mounts it too. */
export function WithProviders({ children }: { children: ReactNode }) {
  const client = useClient();
  const [port, setPort] = useState<HostProviderPort | null>(null);
  useEffect(() => {
    const p = hostProviderPort(client);
    installProviderPort(p);
    installDiskUsagePort({ watch: (cb) => client.watchHostStatus(cb) });
    installWorkspaceRestorePort({
      status: (threadId) => client.getThreadWorkspaceStatus(threadId),
      restore: (threadId, mode) => client.restoreThreadWorkspace(threadId, mode),
      isOpen: () => client.getSnapshot().connection === "open",
      subscribeOpen: (listener) => {
        let prev = client.getSnapshot().connection;
        const sub = client.subscribeConnection ?? client.subscribe;
        return sub(() => {
          const next = client.getSnapshot().connection;
          if (next === "open" && prev !== "open") listener();
          prev = next;
        });
      },
    });
    installCleanupPort({
      // The wire feed keeps a report entry's kind open for newer hosts; v1's panel types the three kinds it renders.
      watch: (cb) => client.watchStorageCleanup(cb as (feed: StorageCleanupFeed) => void),
      respond: async (input) => { const result = await client.respondWorktreeCleanupPreview(input); if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup failed."); },
    });
    // P5-U: the snooze menu and Settings > General snooze rows read the host's snooze settings (C5-32).
    const stopSnoozeSettings = connectSnoozeSettings(client);
    // Sync appearance theme mode, palettes, and custom/environment themes with host appearance state (localStorage cache fallback).
    const stopAppearanceHost = connectAppearanceHost(client);
    // The agent theme review and safe mode bar, outside the themed tree (Layers 1 and 4).
    const stopAppearanceGuard = mountAppearanceGuard();
    // Non-destructive CSS.highlights screen-share Privacy Mask controller (0 React effects).
    const stopPrivacyMask = mountPrivacyMask();
    // P6-K: Settings > Shortcuts saves to this machine's <dataDir>/keybindings.json when the host keeps it.
    const stopKeybindingsHost = connectKeybindingsHost(client);
    // A sign-in this machine runs (MCP server, GitHub App) changed: the open Settings card re-reads it at once.
    const stopSignInChanged = client.watchSignInChanged((kind) => {
      if (kind === "account" || kind === "accountSignedOut") void reconcileAccountReturn(kind);
      else requestSignInReconcile(kind);
    });
    installStorageCleanupSettingsWrite(async (patch) => { const result = await client.updateStorageCleanupSettings(patch); if (!result.ok) throw new Error(result.error?.message ?? "Worktree cleanup settings failed."); });
    setPort(p);
    return () => { stopSignInChanged(); stopKeybindingsHost(); stopPrivacyMask(); stopAppearanceGuard(); stopAppearanceHost(); stopSnoozeSettings(); installDiskUsagePort(null); installStorageCleanupSettingsWrite(null); installWorkspaceRestorePort(null); installCleanupPort(null); installProviderPort(null); setPort(null); p.dispose(); };
  }, [client]);
  return <ProvidersProvider port={port}>{children}</ProvidersProvider>;
}

/** The face gallery's faces (board 2D0-1): v1's face engine in a given state. */
function GalleryFace({ face, size, state }: { face: Parameters<RenderFace>[0]; size: number; state: Parameters<RenderFace>[2] }) {
  return <V1BotFaceAt shape={face.shape} color={face.color} main={face.main} size={size} place={size === 160 ? "header" : "list"} state={state} />;
}
