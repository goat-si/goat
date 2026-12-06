// Adapted from GOAT 1 PreviewSessionStack / AgentScreenCard @ aff016ec4486.
import { type ReactNode, useContext, useEffect, useState } from "react";
import { GlobeIcon, MonitorIcon, MousePointerClickIcon, PinIcon, SquareIcon, MaximizeIcon, MinimizeIcon, XIcon } from "../../../components/solar/index.tsx";
import { selectThreadRightPanelState } from "../../../rightPanelStore.ts";
import { useAssetUrlState } from "../../assets/assetUrls.ts";
import { buildNativeAppIconRef } from "../../assets/NativeAppLogo.tsx";
import { AgentStackLayoutContext, PreviewSessionStackSurface } from "./PreviewSessionStackSurface.tsx";
import { isPreviewStackShown, usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ScreenCellImageRef } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { deriveThread } from "../../../../host/store.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";
import { Placeholder, PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import { useGoat2HostedBrowserTab } from "../browser/Goat2BrowserHost.tsx";
import { useThreadHold } from "../browser/personHold.ts";
import { AGENT_CARDS_SCROLL_ATTRIBUTE, NativeBrowserPicture } from "./NativeBrowserPicture.tsx";
import { useDocumentVisible } from "./livePictureSource.ts";
import { BrowserEnginePill } from "../browser/BrowserEnginePill.tsx";
import { useLocalMachineName } from "../browser/localMachineName.ts";

export interface PreviewCard {
  readonly id: string;
  readonly threadId?: string | undefined;
  readonly target: string;
  readonly thread: string;
  readonly status: "working" | "waiting" | "paused" | "stopped";
  readonly kind: "desktop" | "browser" | "unresolved";
  readonly image?: string;
  readonly imageRef?: ScreenCellImageRef;
  readonly bundleId?: string;
  readonly tabId?: string;
  /** The run whose screen_run call shows this target; an app card draws only that run's cursor. */
  readonly runId?: string;
  /** What the agent said it needs from a person while waiting on a handoff request. */
  readonly handoffReason?: string;
}

const STATUS_TONE: Record<PreviewCard["status"], string> = {
  working: "bg-emerald-500 animate-pulse",
  waiting: "bg-amber-500",
  paused: "bg-amber-500",
  stopped: "bg-muted-foreground/60",
};

function CardHeaderIcon({ card }: { readonly card: PreviewCard }) {
  const ref = card.kind === "desktop" ? buildNativeAppIconRef({ bundleId: card.bundleId, name: card.target }) : null;
  const resource =
    ref === null
      ? null
      : ref._tag === "app-path"
        ? ({ _tag: "native-app-icon", app: { _tag: "app-path", path: ref.path } } as const)
        : ref._tag === "bundle-id"
          ? ({ _tag: "native-app-icon", app: { _tag: "app-id", appId: ref.bundleId } } as const)
          : ref._tag === "app-id"
            ? ({ _tag: "native-app-icon", app: { _tag: "app-id", appId: ref.appId } } as const)
            : ({ _tag: "native-app-icon", app: { _tag: "display-name", displayName: ref.displayName } } as const);
  const minted = useAssetUrlState(GOAT2_ENVIRONMENT_ID, resource);
  const iconUrl = minted._tag === "Success" ? minted.url : null;
  if (card.kind === "browser") return <GlobeIcon className="size-4" />;
  if (iconUrl) {
    return (
      <span
        data-native-app-icon="true"
        data-icon-src={iconUrl}
        className="size-4 shrink-0 rounded-[3px] bg-contain bg-center bg-no-repeat"
        style={{ backgroundImage: `url("${encodeURI(iconUrl)}")` }}
      />
    );
  }
  return <MonitorIcon className="size-4" />;
}

interface CardsProps {
  readonly cards: readonly PreviewCard[];
  readonly stopped: boolean;
  readonly desktopActive?: boolean | undefined;
  readonly dockedHidden?: boolean | undefined;
  readonly onStop: (card: PreviewCard) => void;
  readonly onTakeOver: (card: PreviewCard) => void;
  readonly onResume: () => void;
  readonly threadId?: string | undefined;
}

/**
 * A card's picture. A browser tab this window hosts shows its own webview over the picture (GOAT 1 AgentScreenCard.tsx
 * :550-563 @916b5ccc1b2); when a hosted browser tab cannot be shown, its fallback is a globe, not an unverified screenshot. A card
 * is a passive view and never shows a page a person drives, including when expanded. Unlike v1 :253-259, the
 * desktop's human-input events have no window identity, so an expanded card cannot identify the person's window.
 * The mask does not depend on the tab being drawn here or the session running (v1 masks on the owner alone): a browser
 * card whose tab this window does not host (a screen_run card with only a screenshot, a hibernated or closed tab) has
 * unknown ownership, so it fails closed while a person holds any browser tab of its thread (personHold.ts).
 * A window that could not know who held what (personHold.ts) says so in the mask.
 */
function CardPicture({ card, stopped, large, controls, agentCursor, allowUnscopedCursor }: { readonly card: PreviewCard; readonly stopped: boolean; readonly large: boolean; readonly controls: (layer: { readonly overWebview: boolean }) => ReactNode; readonly agentCursor: boolean; readonly allowUnscopedCursor: boolean }) {
  const t = useWebT();
  const browser = card.kind === "browser";
  const hosted = useGoat2HostedBrowserTab(browser ? card.threadId : undefined, browser ? card.tabId : undefined);
  const threadHold = useThreadHold(browser ? card.threadId : undefined);
  const visible = useDocumentVisible();
  const layoutVersion = useContext(AgentStackLayoutContext);
  const picture = <div className="flex size-full items-center justify-center overflow-hidden text-muted-foreground">{browser ? <Placeholder icon="globe" text={stopped || card.status === "stopped" ? undefined : t("previewSessions.noPreview")} dimmed={stopped || card.status === "stopped"} /> : <TimelineThreadContext.Provider value={card.threadId ?? null}><PreviewSessionPicture card={card} stopped={stopped} agentCursor={agentCursor} allowUnscopedCursor={allowUnscopedCursor} /></TimelineThreadContext.Provider>}</div>;
  const mask = !browser ? null : hosted ? (hosted.overlay?.controller === "human" ? "person" : hosted.hold) : card.threadId === undefined ? "unknown" : threadHold;
  if (mask) {
    return <><div data-browser-card-mask={mask} className="flex size-full items-center justify-center overflow-hidden"><Placeholder icon={mask === "person" ? "person" : "lock"} text={t(mask === "person" ? "previewSessions.personInControl" : "previewSessions.ownershipUnknown")} /></div>{controls({ overWebview: false })}</>;
  }
  if (hosted && card.status !== "stopped") {
    return <NativeBrowserPicture hosted={hosted} live={visible} layoutVersion={`${layoutVersion}|${large ? "large" : "card"}`} controls={controls} fallback={picture} />;
  }
  return <>{picture}{controls({ overWebview: false })}</>;
}

export function PreviewSessionCards({ cards, stopped, desktopActive, dockedHidden = false, onStop, onTakeOver, onResume, threadId }: CardsProps) {
  const t = useWebT();
  // Browser cards say which engine drives the tab and on which machine (PRD part3/engines.md:181). The cards are this
  // machine's own threads (useComputerUseSessions skips cards with a machine), and a screen_run tab target is GOAT 2's
  // built-in browser: the host has no other engine yet (contracts BrowserEngine is set nowhere in crates/ but tests).
  const machineName = useLocalMachineName();
  const hidden = usePreviewSessionStack((state) => threadId ? state.hidden[threadId] ?? EMPTY : EMPTY);
  const dismiss = usePreviewSessionStack((state) => state.dismiss);
  const [localExpanded, setLocalExpanded] = useState<string | null>(null);
  const storedExpanded = usePreviewSessionStack((state) => threadId ? state.expanded[threadId] ?? null : null);
  const setStoredExpanded = usePreviewSessionStack((state) => state.expand);
  const expanded = threadId ? storedExpanded : localExpanded;
  const setExpanded = (id: string | null) => { if (threadId) setStoredExpanded(threadId, id); else setLocalExpanded(id); };
  const [localPinned, setLocalPinned] = useState<ReadonlyMap<string, PreviewCard>>(new Map());
  const storedPinned = usePreviewSessionStack((state) => (threadId ? state.pinned[threadId] ?? EMPTY_PINNED : EMPTY_PINNED));
  const toggleStoredPin = usePreviewSessionStack((state) => state.togglePin);
  const syncStoredPinned = usePreviewSessionStack((state) => state.syncPinned);
  const hasActiveDesktop = !stopped && (desktopActive ?? cards.some((item) => item.kind === "desktop" && item.status !== "stopped"));
  useEffect(() => {
    if (!expanded || dockedHidden) return;
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      if (!hasActiveDesktop) {
        event.preventDefault();
        event.stopPropagation();
      }
      setExpanded(null);
    };
    window.addEventListener("keydown", onEscape, true);
    return () => window.removeEventListener("keydown", onEscape, true);
  }, [dockedHidden, expanded, hasActiveDesktop, threadId, setStoredExpanded]);
  useEffect(() => {
    if (threadId) {
      syncStoredPinned(threadId, cards);
      return;
    }
    setLocalPinned((old) => {
      let changed = false;
      const next = new Map(old);
      for (const card of cards) if (old.has(card.id) && JSON.stringify(old.get(card.id)) !== JSON.stringify(card)) { next.set(card.id, card); changed = true; }
      return changed ? next : old;
    });
  }, [cards, threadId, syncStoredPinned]);
  const pinnedValues: readonly PreviewCard[] = threadId ? Object.values(storedPinned) : [...localPinned.values()];
  const isCardPinned = (id: string) => (threadId ? id in storedPinned : localPinned.has(id));
  const onTogglePin = (card: PreviewCard) => {
    if (threadId) {
      toggleStoredPin(threadId, card);
    } else {
      setLocalPinned((old) => {
        const next = new Map(old);
        if (next.has(card.id)) next.delete(card.id);
        else next.set(card.id, card);
        return next;
      });
    }
  };
  const visible = [
    ...cards.filter((card) => !hidden.includes(card.id)),
    ...pinnedValues
      .filter((card) => (!threadId || card.threadId === threadId) && !hidden.includes(card.id) && !cards.some((active) => active.id === card.id))
      .map((card) => ({ ...card, status: "stopped" as const })),
  ];
  if (!visible.length) return null;
  return <aside aria-label={t("previewSessions.title")} {...{ [AGENT_CARDS_SCROLL_ATTRIBUTE]: "" }} className="pointer-events-auto flex min-h-0 flex-col items-end gap-2 overflow-y-auto">
    {visible.map((card) => {
      const target = card.kind === "unresolved" ? t("previewSessions.unresolvedTarget") : card.target;
      const large = expanded === card.id;
      const isPinned = isCardPinned(card.id);
      const desktopStopped = stopped && card.kind === "desktop";
      const status = desktopStopped ? "paused" : card.status;
      const activeDesktopForThread = cards.filter(
        (other) => other.kind === "desktop" && other.threadId === card.threadId && other.status !== "stopped",
      ).length;
      // pointer-events-auto: over a hosted webview the controls sit in a layer that lets the pointer through.
      const buttonClass = "pointer-events-auto absolute flex size-7 items-center justify-center rounded-lg bg-black/65 text-white shadow-sm outline-none hover:bg-black/85 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600";
      const controls = () => <>
        {card.status !== "stopped" && <button className={`${buttonClass} right-2 top-2`} type="button" aria-label={t("previewSessions.stop")} onClick={() => onStop(card)}><SquareIcon className="size-3.5 fill-current" /></button>}
        {desktopStopped ? <button className={`${buttonClass} bottom-2 left-2`} type="button" aria-label={t("previewSessions.resume")} onClick={onResume}>↩</button> : card.kind === "desktop" && card.status !== "stopped" ? <button className={`${buttonClass} bottom-2 left-2`} type="button" aria-label={t("handoff.action.takeOver")} onClick={() => onTakeOver(card)}><MousePointerClickIcon className="size-3.5" /></button> : null}
        <button className={`${buttonClass} bottom-2 right-2`} type="button" aria-label={t(large ? "previewSessions.collapse" : "previewSessions.expand")} aria-expanded={large} onClick={() => setExpanded(large ? null : card.id)}>{large ? <MinimizeIcon className="size-3.5" /> : <MaximizeIcon className="size-3.5" />}</button>
      </>;
      return <article key={card.id} tabIndex={-1} data-expanded={large} data-size={large ? "large" : "card"} data-stack-interactive="" aria-label={`${target}: ${t(`previewSessions.${status}`)}`} onKeyDown={(event) => {
        if (event.key !== "Escape" || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
        if (large) {
          if (!hasActiveDesktop) {
            event.preventDefault();
            event.stopPropagation();
          }
          setExpanded(null);
          return;
        }
        // Host-wide desktop emergency stop always takes priority over per-card browser Escape.
        if (card.kind === "browser" && card.status !== "stopped" && !hasActiveDesktop) {
          event.preventDefault();
          event.stopPropagation();
          onStop(card);
        }
      }} className="group/card pointer-events-auto shrink-0 overflow-hidden rounded-2xl border bg-popover/95 p-3 text-popover-foreground shadow-lg backdrop-blur-sm" style={{ width: large ? "min(480px, 75vw)" : 240 }}>
        <div className="relative flex h-[46px] items-center gap-2.5 px-0.5 pb-2.5">
          <span aria-hidden="true" data-card-app-icon={card.kind} className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">
            <CardHeaderIcon card={card} />
          </span>
          <span className="flex min-w-0 flex-1 flex-col"><span className="truncate font-medium text-sm leading-5">{target}</span><span className="truncate text-muted-foreground text-xs leading-4">{card.thread} · {t(desktopStopped ? "previewSessions.inControl" : `previewSessions.${status}`)}</span></span>
          <span role="img" data-status-tone={status} aria-label={t(`previewSessions.${status}`)} className={`size-2 shrink-0 rounded-full ${STATUS_TONE[status]}`} />
          <button type="button" className="rounded focus-visible:outline focus-visible:outline-2" aria-label={t(isPinned ? "previewSessions.unpin" : "previewSessions.pin")} aria-pressed={isPinned} onClick={() => onTogglePin(card)}><PinIcon className="size-4" /></button>
          {threadId && <button type="button" className="rounded focus-visible:outline focus-visible:outline-2" aria-label={t("previewSessions.close")} onClick={() => dismiss(threadId, card.id)}><XIcon className="size-4" /></button>}
        </div>
        {card.handoffReason ? <p data-handoff-reason="" className="mb-2 truncate rounded-md bg-amber-500/10 px-2 py-1 text-xs text-amber-700 dark:text-amber-300">{card.handoffReason}</p> : null}
        <div className={`relative aspect-[16/10] overflow-hidden rounded-xl bg-muted/70 ring-1 ring-inset ring-border ${large ? "p-4" : "p-2"}`}>
          <CardPicture card={card} stopped={stopped || card.status === "stopped"} large={large} controls={controls} agentCursor={card.kind === "desktop" && card.threadId !== undefined} allowUnscopedCursor={activeDesktopForThread <= 1} />
        </div>
        {card.kind === "browser" && <div className="mt-2 flex min-w-0"><BrowserEnginePill engine="builtin" device={machineName} /></div>}
        {card.kind === "browser" && card.status !== "stopped" && <p className="mt-2 text-xs text-muted-foreground">{t("previewSessions.browserStopHint")}</p>}
      </article>;
    })}
  </aside>;
}

const EMPTY: readonly string[] = [];
const EMPTY_PINNED: Readonly<Record<string, PreviewCard>> = {};

export function PreviewSessionStack({ threadId }: { readonly onOpenThread: (threadId: string) => void; readonly threadId?: string }) {
  const { cards, desktopActive: hostDesktopActive, stopped, client } = useComputerUseSessions();
  const ref = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const panelOpen = useRightPanelStore((state) => ref ? selectThreadRightPanelState(state.byThreadKey, ref).isOpen : false);
  const shown = usePreviewSessionStack((state) => isPreviewStackShown(state, threadId));
  const allowNarrow = usePreviewSessionStack((state) => (threadId ? state.shown[threadId] === true : false));
  const takeOver = (card: PreviewCard) => {
    if (!client || card.kind !== "desktop") return;
    const threadView = card.threadId ? client.getSnapshot().state.threads[card.threadId] : undefined;
    const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
    if (card.threadId && openHandoff && typeof client.command === "function") {
      void Promise.resolve(
        client.command({ type: "handoff_take_over", threadId: card.threadId, requestId: openHandoff.requestId }),
      ).catch(() => {});
      return;
    }
    void Promise.resolve(client.stopComputerUse("Taken over by you")).catch(() => {});
  };
  const stopCard = (card: PreviewCard) => {
    if (!client || !card.threadId) return;
    void Promise.resolve(client.command({ type: "stop_thread", threadId: card.threadId })).catch(() => {});
  };
  const resumeDesktop = () => {
    if (!client) return;
    void Promise.resolve(client.resumeComputerUse()).catch(() => {});
  };
  const desktopActive = hostDesktopActive ?? (!stopped && cards.some((card) => card.kind === "desktop" && card.status !== "stopped"));
  const selectedCards = threadId ? cards.filter((card) => card.threadId === threadId) : cards;
  const dockedHidden = panelOpen || !shown;
  return <PreviewSessionStackSurface anchorKey={threadId} dockedHidden={dockedHidden} allowNarrow={allowNarrow}><PreviewSessionCards threadId={threadId} cards={selectedCards} desktopActive={desktopActive} dockedHidden={dockedHidden} stopped={stopped} onStop={stopCard} onTakeOver={takeOver} onResume={resumeDesktop} /></PreviewSessionStackSurface>;
}
