// P15: a desktop thread popout window's page. The desktop app opens /popout/thread/<id> in its own window
// (apps/desktop/src/window/threadPopoutWindow.ts); main.tsx loads this module only for that address, in its own chunk.
// One thread with compact chrome: the breadcrumb, a status pill, the timeline and composer (ThreadColumn, as the split
// pane draws it) and "Dock back to main window". None of the workspace's app-wide effects run here (notifications, the
// tray feed, deep links, the persisted UI state): the main window keeps them, so a popout never shows a notification
// twice or moves the main window's place.
import { useEffect, type ReactNode } from "react";
import { WithProviders } from "../app/AppRoot.tsx";
import { MinimizeIcon } from "../components/solar";
import type { DesktopThreadPopoutRef } from "../env.d.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { resolveThreadOpenKey, THREAD_LINK_AMBIGUOUS, threadKey } from "../host/threadIdentity.ts";
import { useHostProjects } from "../host/useHostProjects.ts";
import type { ThreadCard } from "../host/wire.ts";
import { useWebT } from "../i18n/index.ts";
import { syncDocumentWindowControlsOverlayClass } from "../lib/windowControlsOverlay.ts";
import { shortcutActionToast, ThreadHeaderBreadcrumb, V1AppRootOverlay, V1I18n, V1TooltipProvider } from "../surfaces.ts";
import { useThreadFindShortcut } from "../threads/threadFindShortcut.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";
import { threadProjectLabel } from "../threads/threadProject.ts";
import { threadPopoutRefOfKey, threadPopoutsBridge } from "../desktop/threadPopouts.ts";
import { parseThreadPopoutLocation } from "./threadPopoutLocation.ts";

/** The macOS traffic lights sit at x 16 in a 40px title bar (apps/desktop DesktopWindowAppearance.ts): content starts after them. */
const MAC_TITLEBAR_INSET = 84;

export function ThreadPopoutRoute() {
  const ref = parseThreadPopoutLocation(location.pathname, location.search);
  return (
    <V1TooltipProvider delay={120} closeDelay={0} timeout={400}>
      <V1I18n>
        <div data-host-shell="">
          <div data-host-app="">
            <WithProviders>
              <V1AppRootOverlay>{ref ? <ThreadPopout popout={ref} /> : <PopoutMessage kind="unavailable" />}</V1AppRootOverlay>
            </WithProviders>
          </div>
        </div>
      </V1I18n>
    </V1TooltipProvider>
  );
}

type PopoutStatus = "running" | "queued" | "needsYou" | "failed" | "idle";
const STATUS_OF: Readonly<Record<string, PopoutStatus>> = { running: "running", queued: "queued", needs_you: "needsYou", failed: "failed", idle: "idle" };
// FE-COLOR-RESTRAINT-01 (DESIGN.md): needs-you is the one live signal colour; failed and the rest stay neutral ink.
const STATUS_DOT: Readonly<Record<PopoutStatus, string>> = {
  running: "var(--fg-primary)",
  queued: "var(--fg-muted)",
  needsYou: "var(--signal-needs, var(--goat2-accent-blue))",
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
  const sideChatOf = card?.sideChatOf ? cards[threadKey(card.sideChatOf, card.machine)] : undefined;
  const unavailable = card === undefined || Boolean(card.archivedAt) || (Boolean(card.sideChatOf) && sideChatOf === undefined);
  const { projects } = useHostProjects();
  const bridge = threadPopoutsBridge();
  const title = card?.title || t("popout.windowTitle");
  // The window's title (Window menu, task switcher) is the thread's.
  // ratchet-allow react-effect-hooks -- mirrors the thread title into document.title, which the desktop window shows
  useEffect(() => {
    document.title = title;
  }, [title]);
  useThreadFindShortcut(card && !unavailable ? key : null);
  const dock = bridge ? () => void bridge.dock(popout).catch(() => undefined) : null;
  // Another thread opened from this one (a fork it started, a link in its timeline, a child in a banner) opens in the
  // main window, resolved as the main window's thread view resolves it (ThreadMode openFromThread / openThreadKey).
  const showKeyInMain = (openKey: string) => void bridge?.dock(threadPopoutRefOfKey(openKey)).catch(() => undefined);
  const showIdInMain = (id: string) => {
    const resolved = resolveThreadOpenKey(client.getSnapshot().state.cards, id, popout.machineId);
    if (resolved.ambiguous) shortcutActionToast("error", THREAD_LINK_AMBIGUOUS);
    else showKeyInMain(resolved.key);
  };
  const status = card ? (STATUS_OF[card.status] ?? "idle") : null;
  return (
    <PopoutFrame
      header={
        <>
          <div style={{ display: "flex", flex: "1 1 0%", minWidth: 0 }}>
            {card ? <ThreadHeaderBreadcrumb project={threadProjectLabel(card, projects)} title={title} /> : null}
          </div>
          {status ? (
            <span data-thread-popout-status={status} style={{ alignItems: "center", border: "1px solid var(--border-subtle)", borderRadius: 999, color: "var(--fg-secondary)", display: "inline-flex", flexShrink: 0, fontSize: 11.5, fontWeight: 500, gap: 6, height: 22, lineHeight: "16px", padding: "0 8px", whiteSpace: "nowrap" }}>
              <span aria-hidden="true" style={{ backgroundColor: STATUS_DOT[status], borderRadius: 999, height: 6, width: 6 }} />
              {t(("popout.status." + status) as "popout.status.idle")}
            </span>
          ) : null}
          {dock ? (
            // An icon like the main header's Pop out thread, so the thread's title keeps the room in a narrow window.
            <HintTooltip label={t("popout.dock")}>
              <button type="button" className="goat2-btn goat2-btn--icon" data-thread-popout-dock="" aria-label={t("popout.dock")} onClick={dock} style={{ flexShrink: 0 }}>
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
        <ThreadColumn key={key} card={card} cards={cards} onStarted={showIdInMain} onOpenThreadKey={showKeyInMain} {...(sideChatOf ? { sideChatOf } : {})} />
      ) : !caughtUp ? (
        <PopoutMessage kind="loading" />
      ) : (
        <PopoutMessage kind="unavailable" onClose={() => window.close()} />
      )}
    </PopoutFrame>
  );
}

function PopoutFrame({ header, children }: { readonly header: ReactNode; readonly children: ReactNode }) {
  const platform = threadPopoutsBridge() ? window.goat2Desktop?.platform : undefined;
  // Windows and Linux draw the window buttons over the title bar's right end (titleBarOverlay): keep clear of them.
  // ratchet-allow react-effect-hooks -- tracks the native window-controls overlay so the title bar keeps clear of it
  useEffect(() => (platform !== undefined && platform !== "darwin" ? syncDocumentWindowControlsOverlayClass() : undefined), [platform]);
  return (
    <div data-desktop={platform !== undefined ? "" : undefined} data-thread-popout="" style={{ backgroundColor: "var(--surface-shell)", color: "var(--fg-primary)", display: "flex", flexDirection: "column", height: "100%", minHeight: 0 }}>
      <div data-topbar="" data-chat-header="" style={{ alignItems: "center", boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 8, height: 40, paddingLeft: platform === "darwin" ? MAC_TITLEBAR_INSET : 16, paddingRight: "var(--workspace-native-controls-inset, 12px)" }}>
        {header}
      </div>
      <div data-main-well="" style={{ backgroundColor: "var(--surface-well)", borderTop: "1px solid var(--well-rim)", display: "flex", flex: 1, flexDirection: "column", minHeight: 0, overflow: "clip" }}>
        {children}
      </div>
    </div>
  );
}

function PopoutMessage({ kind, onClose }: { readonly kind: "loading" | "unavailable" | "refused"; readonly onClose?: () => void }) {
  const t = useWebT();
  return (
    <div role="status" data-thread-popout-state={kind} style={{ alignItems: "center", color: "var(--fg-muted)", display: "flex", flex: 1, flexDirection: "column", fontSize: 13, gap: 12, justifyContent: "center", lineHeight: "18px", padding: 24, textAlign: "center" }}>
      <p style={{ margin: 0, maxWidth: 360 }}>{t(kind === "loading" ? "popout.loading" : kind === "refused" ? "popout.refused" : "popout.unavailable")}</p>
      {onClose ? (
        <button type="button" className="goat2-btn goat2-btn--sm" onClick={onClose}>
          {t("popout.closeWindow")}
        </button>
      ) : null}
    </div>
  );
}
