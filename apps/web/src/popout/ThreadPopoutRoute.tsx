import { DesktopRestartCoordinator } from "../desktop/RestartCoordinators.tsx";
// P15 + standalone surface popouts: route entry for /popout/thread/<id>[?surface=file|diff|terminal&...].
// main.tsx loads this module only for /popout/thread/* in its own lazy chunk. Plain thread popouts draw one
// thread with compact chrome; surface popouts lazy-load SurfacePopoutViews for dedicated File, Diff, and
// Terminal windows. None of the main workspace's app-wide effects run here (notifications, tray feed, deep
// links, persisted workspace layout).
import { usePendingProjectCard } from "../threads/usePendingProjectCard.ts";
import { lazy, Suspense, type ReactNode } from "react";
import { useShallow } from "zustand/react/shallow";
import { WithProviders } from "../app/AppRoot.tsx";
import { HostedFullScreenOverlay, hostedAuthGateSnapshot, hostedFullScreenOverlayKind } from "../app/hostedGate.tsx";
import { DeferredCloudAuthGate } from "../auth/deferredCloudAuthGate.tsx";
import { MinimizeIcon } from "../components/solar";
import { threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import type { DesktopThreadPopoutRef } from "../env.d.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useClient, useHostContext, useHostSelector } from "../host/HostProvider.tsx";
import { startHostedProviderSignIn, useHostedAuthStore } from "../hosted/hostedAuth.ts";
import { extractAndStripPairingFragment, isHostedBrowserOrigin, useHostedWorkspaceStore } from "../hosted/hostedRuntime.ts";
import { OwnerPendingNotice } from "../host/OwnerPending.tsx";
import { resolveThreadOpenKey, THREAD_LINK_AMBIGUOUS, threadKey } from "../host/threadIdentity.ts";
import { useHostProjects } from "../host/useHostProjects.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { shortcutActionToast, V1AppRootOverlay, V1I18n, V1TooltipProvider } from "../surfaces.ts";
import { ThreadHeaderBreadcrumb } from "../surfaces.threads.ts";
import { useThreadFindShortcut } from "../threads/threadFindShortcut.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { threadProjectLabel } from "../threads/threadProject.ts";
import { PopoutWindowFrame, SurfacePopoutState } from "./SurfacePopoutChrome.tsx";
import { installPopoutPanelHost, openThreadOutsidePopout } from "./popoutPanelHost.ts";
import { parsePopoutLocation, type PopoutSurfaceKind } from "./threadPopoutLocation.ts";

const SurfacePopoutViews = lazy(() =>
  import("./SurfacePopoutViews.tsx").then((m) => ({ default: m.SurfacePopoutViews })),
);

/** This window's right panel host and thread-link navigator, for as long as its page is drawn. */
const attachPanelHost = (node: HTMLDivElement | null) => (node ? installPopoutPanelHost() : undefined);

export interface ThreadPopoutRouteProps {
  /** Optional location override for isolated browser tests. */
  readonly locationOverride?: { readonly pathname: string; readonly search: string };
}

export function ThreadPopoutRoute({ locationOverride }: ThreadPopoutRouteProps = {}) {
  const { desktop } = useHostContext();
  const isHostedLive = isHostedBrowserOrigin() && !desktop && !window.goat2Host;
  const pathname = locationOverride?.pathname ?? location.pathname;
  const search = locationOverride?.search ?? location.search;
  const target = parsePopoutLocation(pathname, search);
  const content = (
    <V1TooltipProvider delay={120} closeDelay={0} timeout={400}>
      <V1I18n>
        <div data-host-shell="">
          <OwnerPendingNotice />
          <div data-host-app="" ref={attachPanelHost}>
            <WithProviders>
              <V1AppRootOverlay>
                <DesktopRestartCoordinator />
                {target === null ? (
                  <PopoutMessage kind="unavailable" onClose={() => window.close()} />
                ) : target.kind === "surface" ? (
                  <Suspense fallback={<SurfacePopoutLoadingFrame surface={target.surface} />}>
                    <SurfacePopoutViews popout={target} />
                  </Suspense>
                ) : (
                  <ThreadPopout popout={{ threadId: target.threadId, machineId: target.machineId }} />
                )}
              </V1AppRootOverlay>
            </WithProviders>
          </div>
        </div>
      </V1I18n>
    </V1TooltipProvider>
  );
  return isHostedLive ? <HostedPopoutAuthGate>{content}</HostedPopoutAuthGate> : content;
}

function HostedPopoutAuthGate({ children }: { readonly children: ReactNode }) {
  extractAndStripPairingFragment();
  const hostedAuthSnap = useHostedAuthStore(useShallow((snapshot) => ({ status: snapshot.status, error: snapshot.error })));
  const hostedSnap = useHostedWorkspaceStore(useShallow((snapshot) => ({ active: snapshot.active, gate: snapshot.gate })));
  const authGateSnap = hostedAuthGateSnapshot(true, hostedAuthSnap);
  if (authGateSnap !== null) {
    return (
      <V1I18n>
        <DeferredCloudAuthGate
          forceVisible
          hideLocalSkip
          snapshotOverride={authGateSnap}
          onHostedSignIn={(provider) => startHostedProviderSignIn(provider)}
        />
      </V1I18n>
    );
  }
  const overlayKind = hostedFullScreenOverlayKind({
    hostedTierGated: hostedAuthSnap.status === "tier_gated",
    active: hostedSnap.active,
    gate: hostedSnap.gate,
    showHostedMobileHandoff: false,
    showHostedMobileLite: false,
  });
  if (overlayKind !== null) {
    return (
      <V1I18n>
        <div data-hosted-overlay-scroll="" style={{ height: "100%", overflowY: "auto" }}>
          <HostedFullScreenOverlay kind={overlayKind} isHostedLive={true} setAuthGateDismissed={() => {}} />
        </div>
      </V1I18n>
    );
  }
  if (hostedAuthSnap.status !== "authenticated") {
    const fallbackSnap = hostedAuthGateSnapshot(true, { status: "unauthenticated", error: hostedAuthSnap.error });
    if (fallbackSnap !== null) {
      return (
        <V1I18n>
          <DeferredCloudAuthGate
            forceVisible
            hideLocalSkip
            snapshotOverride={fallbackSnap}
            onHostedSignIn={(provider) => startHostedProviderSignIn(provider)}
          />
        </V1I18n>
      );
    }
    return null;
  }
  return children;
}

function SurfacePopoutLoadingFrame({ surface }: { readonly surface: PopoutSurfaceKind }) {
  return (
    <PopoutWindowFrame surface={surface} header={null}>
      <SurfacePopoutState kind="loading" surface={surface} />
    </PopoutWindowFrame>
  );
}

type PopoutStatus = "running" | "queued" | "needsYou" | "failed" | "idle";
const STATUS_OF: Readonly<Record<string, PopoutStatus>> = {
  running: "running",
  queued: "queued",
  needs_you: "needsYou",
  failed: "failed",
  idle: "idle",
};
// FE-COLOR-RESTRAINT-01 (DESIGN.md): needs-you is the one live signal colour; failed and the rest stay neutral ink.
const STATUS_DOT: Readonly<Record<PopoutStatus, string>> = {
  running: "var(--fg-primary)",
  queued: "var(--fg-muted)",
  needsYou: "var(--signal-needs)",
  failed: "var(--fg-muted)",
  idle: "var(--fg-faint)",
};

function ThreadPopout({ popout }: { readonly popout: DesktopThreadPopoutRef }) {
  const t = useWebT();
  const client = useClient();
  const key = threadKey(popout.threadId, popout.machineId === null ? null : { nodeId: popout.machineId });
  const cards = useHostSelector((s) => s.state.cards, Object.is);
  const caughtUp = useHostSelector((s) => s.state.cardsCaughtUp, Object.is);
  const refused = useHostSelector((s) => Boolean(s.accessRefused), Object.is);
  const card: ThreadCard | undefined = cards[key];
  const lookup = usePendingProjectCard(client, card ? null : key, caughtUp);
  const sideChatOf = card?.sideChatOf ? cards[threadKey(card.sideChatOf, card.machine)] : undefined;
  const unavailable =
    card === undefined || Boolean(card.archivedAt) || (Boolean(card.sideChatOf) && sideChatOf === undefined);
  const { projects } = useHostProjects(card?.machine);
  const bridge = threadPopoutsBridge();
  const title = card?.title || t("popout.windowTitle");
  useThreadFindShortcut(card && !unavailable ? key : null);
  const dock = bridge ? () => void bridge.dock(popout).catch(() => undefined) : null;
  // Another thread opened from this one (a fork it started, a link in its timeline, a child in a banner) opens in the
  // main window, resolved as the main window's thread view resolves it (ThreadMode openFromThread / openThreadKey).
  const showIdInMain = (id: string) => {
    const resolved = resolveThreadOpenKey(client.getSnapshot().state.cards, id, popout.machineId);
    if (resolved.ambiguous) shortcutActionToast("error", THREAD_LINK_AMBIGUOUS);
    else openThreadOutsidePopout(resolved.key);
  };
  const status = card ? (STATUS_OF[card.status] ?? "idle") : null;
  return (
    <PopoutWindowFrame
      header={
        <>
          {/* The window's title (Window menu, task switcher) is the thread's: React hoists it into the document head. */}
          <title>{title}</title>
          <div style={{ display: "flex", flex: "1 1 0%", minWidth: 0 }}>
            {card ? <ThreadHeaderBreadcrumb project={threadProjectLabel(card, projects)} title={title} /> : null}
          </div>
          {status ? (
            <span
              data-thread-popout-status={status}
              style={{
                alignItems: "center",
                border: "1px solid var(--border-subtle)",
                borderRadius: 999,
                color: "var(--fg-secondary)",
                display: "inline-flex",
                flexShrink: 0,
                fontSize: 12,
                fontWeight: 500,
                gap: 6,
                height: 22,
                lineHeight: "16px",
                padding: "0 8px",
                whiteSpace: "nowrap",
              }}
            >
              <span
                aria-hidden="true"
                style={{ backgroundColor: STATUS_DOT[status], borderRadius: 999, height: 6, width: 6 }}
              />
              {t(("popout.status." + status) as "popout.status.idle")}
            </span>
          ) : null}
          {dock ? (
            // An icon like the main header's Pop out thread, so the thread's title keeps the room in a narrow window.
            <HintTooltip label={t("popout.dock")}>
              <button
                type="button"
                className="goat2-btn goat2-btn--icon"
                data-thread-popout-dock=""
                aria-label={t("popout.dock")}
                onClick={dock}
                style={{ flexShrink: 0 }}
              >
                <MinimizeIcon aria-hidden="true" size={16} />
              </button>
            </HintTooltip>
          ) : null}
        </>
      }
    >
      {refused ? (
        <PopoutMessage kind="refused" />
      ) : card && !unavailable ? (
        <ThreadColumn
          key={key}
          card={card}
          cards={cards}
          onStarted={showIdInMain}
          onOpenThreadKey={openThreadOutsidePopout}
          {...(sideChatOf ? { sideChatOf } : {})}
        />
      ) : !caughtUp || lookup === "pending" ? (
        <PopoutMessage kind="loading" />
      ) : (
        <PopoutMessage kind="unavailable" onClose={() => window.close()} />
      )}
    </PopoutWindowFrame>
  );
}

function PopoutMessage({
  kind,
  onClose,
}: {
  readonly kind: "loading" | "unavailable" | "refused";
  readonly onClose?: () => void;
}) {
  const t = useWebT();
  return (
    <div
      role="status"
      data-thread-popout-state={kind}
      style={{
        alignItems: "center",
        color: "var(--fg-muted)",
        display: "flex",
        flex: 1,
        flexDirection: "column",
        fontSize: 13,
        gap: 12,
        justifyContent: "center",
        lineHeight: "18px",
        padding: 24,
        textAlign: "center",
      }}
    >
      <p style={{ margin: 0, maxWidth: 360 }}>
        {t(kind === "loading" ? "popout.loading" : kind === "refused" ? "popout.refused" : "popout.unavailable")}
      </p>
      {onClose ? (
        <button type="button" className="goat2-btn goat2-btn--sm" onClick={onClose}>
          {t("popout.closeWindow")}
        </button>
      ) : null}
    </div>
  );
}
