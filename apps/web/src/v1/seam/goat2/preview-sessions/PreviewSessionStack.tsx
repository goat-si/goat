// Adapted from GOAT 1 PreviewSessionStack / AgentScreenCard @ aff016ec4486.
import { type ReactElement, type ReactNode, useContext, useEffect, useRef, useState } from "react";
import {
  BrowserUseIcon,
  ComputerUseIcon,
  PhoneUseIcon,
} from "../../../../components/icons/SurfaceUseIcons.tsx";
import {
  ExternalLinkIcon,
  MaximizeIcon,
  MinimizeIcon,
  MousePointerClickIcon,
  PinIcon,
  RotateCcwIcon,
  SquareIcon,
  XIcon,
} from "../../../components/solar/index.tsx";
import { Popover, PopoverPopup, PopoverTrigger } from "../../../components/ui/popover";
import { toastManager } from "../../../components/ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore.ts";
import { useAssetUrlState } from "../../assets/assetUrls.ts";
import { buildNativeAppIconRef } from "../../assets/NativeAppLogo.tsx";
import { AgentStackLayoutContext, PreviewSessionStackSurface } from "./PreviewSessionStackSurface.tsx";
import { isPreviewStackShown, usePreviewSessionStack } from "./previewSessionStackStore.ts";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { BrowserEngine, EngineChoice, MachineRef, PreviewFrameNoPicture, ScreenCellImageRef } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { deriveThread } from "../../../../host/store.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";
import { Placeholder, PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import { useGoat2HostedBrowserTab } from "../browser/Goat2BrowserHost.tsx";
import { useEscapeLayer } from "../cua/useEscapeLayer.ts";
import {
  clearDesktopExplicitHumanTakeover,
  explicitTakeoverTabIdsForThread,
  noteExplicitBrowserTakeover,
  useExplicitTakeoverTabs,
} from "../browser/personHold.ts";
import { AGENT_CARDS_SCROLL_ATTRIBUTE, NativeBrowserPicture } from "./NativeBrowserPicture.tsx";
import { useDocumentVisible } from "./livePictureSource.ts";
import { BrowserEnginePill } from "../browser/BrowserEnginePill.tsx";
import { ThreadBrowserEnginePill } from "../browser/ThreadBrowserEnginePill.tsx";
import { useLocalMachineName } from "../browser/localMachineName.ts";
import {
  deviceAndroidResume,
  devicePause,
  devicePhysicalPause,
  devicePhysicalResume,
  deviceResume,
  useDeviceState,
} from "../../state/device.ts";
import {
  DEVICE_CARD_EXPANDED_WIDTH,
  DEVICE_CARD_WIDTH_PX,
  DeviceCardShield,
  DeviceSessionInfoButton,
  deviceSessionsToPreviewCards,
} from "./DevicePreviewCard.tsx";
import {
  commandFailureMessage,
  isBrowserCardTakenOver,
  isRealRuntimeTabId,
  resumeBrowserCard,
  resumeDeviceTarget,
  stopBrowserCard,
  stopDesktopComputerUse,
  stopDeviceTarget,
} from "./surfaceStopControls.ts";
import { holdDesktopThread, releaseDesktopThread, useDesktopHolds } from "./desktopHolds.ts";

export interface PreviewCard {
  readonly id: string;
  readonly threadId?: string | undefined;
  readonly target: string;
  readonly thread: string;
  readonly status: "working" | "waiting" | "paused" | "stopped";
  readonly keepLive?: boolean;
  readonly kind: "desktop" | "browser" | "device" | "unresolved";
  readonly image?: string;
  readonly imageRef?: ScreenCellImageRef;
  readonly bundleId?: string;
  readonly tabId?: string;
  /** Device session identity for portrait phone cards (`kind === "device"`). */
  readonly deviceId?: string;
  readonly deviceHostId?: string;
  readonly devicePlatform?: "ios" | "android";
  readonly devicePhysical?: boolean;
  /** The run whose screen_run call shows this target; an app card draws only that run's cursor. */
  readonly runId?: string;
  /** What the agent said it needs from a person while waiting on a handoff request. */
  readonly handoffReason?: string;
  /** The machine of a thread on another machine: it captures the picture, and Stop and Take over act there. */
  readonly machine?: MachineRef | undefined;
  /** Browser cards: the engine the latest screen_run cell on this tab used (screen_cell / ScreenRunResult.engine). */
  readonly engine?: BrowserEngine | undefined;
  /** Browser cards: the host's full engine choice for that cell, when the log kept the result. */
  readonly engineChoice?: EngineChoice | undefined;
}

export function resumePhysicalDevice(
  card: PreviewCard,
  resume: typeof devicePhysicalResume,
  refresh: () => void,
  resumeAndroid?: typeof deviceAndroidResume,
  resumeOther?: typeof deviceResume,
) {
  return resumeDeviceTarget(
    {
      deviceId: card.deviceId,
      hostId: card.deviceHostId,
      platform: card.devicePlatform,
      physical: card.devicePhysical,
    },
    {
      resumePhysicalIos: resume,
      refresh,
      ...(resumeAndroid ? { resumePhysicalAndroid: resumeAndroid } : {}),
      ...(resumeOther ? { resumeDevice: resumeOther } : {}),
    },
  );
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
  if (card.kind === "browser") return <BrowserUseIcon className="size-4" />;
  if (card.kind === "device") return <PhoneUseIcon className="size-4" />;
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
  return <ComputerUseIcon className="size-4" />;
}

/** A dialog, menu or listbox owns Escape before the card behind it: the one the key comes from, or any open popup. */
const ESCAPE_OWNER_SELECTOR = '[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]';
const OPEN_POPUP_SELECTOR = ':is([role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"])[data-open]';

function isInsideEscapeOwner(target: EventTarget | null): boolean {
  if (target instanceof Element && target.closest(ESCAPE_OWNER_SELECTOR) !== null) return true;
  return typeof document !== "undefined" && document.querySelector(OPEN_POPUP_SELECTOR) !== null;
}

function CardTooltip({
  label,
  children,
}: {
  readonly label: string;
  readonly children: ReactElement;
}) {
  const [open, setOpen] = useState(false);
  return (
    <Tooltip
      open={open}
      onOpenChange={(next, details) => {
        if (details.reason === "escape-key") {
          details.cancel();
          details.allowPropagation();
          setOpen(false);
          return;
        }
        setOpen(next);
      }}
    >
      <TooltipTrigger render={children} />
      <TooltipPopup side="top">{label}</TooltipPopup>
    </Tooltip>
  );
}

function DesktopSessionInfoButton({
  device,
  thread,
  isRemote = false,
  onOpenChange,
}: {
  readonly device: string | null;
  readonly thread: string;
  readonly isRemote?: boolean | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
}) {
  const t = useWebT();
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [tooltipOpen, setTooltipOpen] = useState(false);
  const desktopLabel = t("cua.target.desktop");
  const scopeLabel = isRemote ? t("browser.enginePill.remote") : t("providers.detail.thisMac");
  const accessibleLabel = device
    ? t("browser.enginePill.onDevice", { engine: desktopLabel, device })
    : desktopLabel;
  const tooltipText = device
    ? accessibleLabel
    : t("browser.enginePill.onDevice", { engine: desktopLabel, device: scopeLabel });

  const handleOpenChange = (open: boolean) => {
    setPopoverOpen(open);
    if (open) setTooltipOpen(false);
    onOpenChange?.(open);
  };

  return (
    <Popover open={popoverOpen} onOpenChange={handleOpenChange}>
      <Tooltip
        open={popoverOpen ? false : tooltipOpen}
        onOpenChange={(next, details) => {
          if (details.reason === "escape-key") {
            details.cancel();
            details.allowPropagation();
            setTooltipOpen(false);
            return;
          }
          setTooltipOpen(next);
        }}
      >
        <TooltipTrigger
          render={
            <PopoverTrigger
              render={
                <button
                  type="button"
                  data-card-session-info="desktop"
                  aria-label={accessibleLabel}
                  onClick={(event) => event.stopPropagation()}
                  className="pointer-events-auto absolute top-2 left-2 flex size-6 shrink-0 items-center justify-center rounded-full bg-black/70 text-white/95 shadow-sm ring-1 ring-inset ring-white/15 backdrop-blur-md transition-colors outline-none hover:bg-black/85 hover:text-white focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
                />
              }
            />
          }
        >
          <ComputerUseIcon aria-hidden="true" className="size-3.5 shrink-0" />
          {isRemote ? (
            <span
              aria-hidden="true"
              data-browser-engine-remote-dot=""
              className="absolute -right-0.5 -bottom-0.5 size-2 rounded-full bg-sky-400 ring-1 ring-black/70"
            />
          ) : null}
        </TooltipTrigger>
        <TooltipPopup side="top">{tooltipText}</TooltipPopup>
      </Tooltip>
      <PopoverPopup side="bottom" align="start" padding="none" className="w-60 p-3">
        <div data-card-session-popover="desktop" className="space-y-2 text-xs">
          <div className="flex items-center justify-between gap-2">
            <span className="truncate font-semibold text-foreground">{desktopLabel}</span>
            <span className="shrink-0 text-muted-foreground">{scopeLabel}</span>
          </div>
          <div className="space-y-1 text-muted-foreground">
            {device ? (
              <div className="truncate">
                {t("fleet.table.colMachine")}
                {": "}
                <span className="text-foreground">{device}</span>
              </div>
            ) : null}
            <div className="truncate">
              {t("composer.thread")}
              {": "}
              <span className="text-foreground">{thread}</span>
            </div>
          </div>
        </div>
      </PopoverPopup>
    </Popover>
  );
}

interface CardsProps {
  readonly cards: readonly PreviewCard[];
  readonly stopped: boolean;
  readonly desktopActive?: boolean | undefined;
  readonly dockedHidden?: boolean | undefined;
  readonly onStop: (card: PreviewCard) => void;
  readonly onTakeOver: (card: PreviewCard) => void;
  readonly onResume: (card?: PreviewCard) => void;
  readonly threadId?: string | undefined;
}

/**
 * A card's picture. A browser tab this window hosts shows its own webview over the picture (GOAT 1 AgentScreenCard.tsx
 * :550-563 @916b5ccc1b2); when a hosted browser tab cannot be shown, its fallback is a globe, not an unverified screenshot. A card
 * remains visible regardless of who controls the page; private capture events still mask pixels.
 */
/** Grace period before an unpinned stopped desktop card whose app/window closed auto-dismisses (UI-P2). */
export const WINDOW_GONE_AUTO_DISMISS_MS = 1_500;

function CardPicture({ card, stopped, hidden = false, large, controls, agentCursor, allowUnscopedCursor, isPinned, appClosed, onUnavailableReason, onDeviceShieldClick }: { readonly card: PreviewCard; readonly stopped: boolean; readonly hidden?: boolean | undefined; readonly large: boolean; readonly controls: (layer: { readonly overWebview: boolean }) => ReactNode; readonly agentCursor: boolean; readonly allowUnscopedCursor: boolean; readonly isPinned?: boolean | undefined; readonly appClosed?: boolean | undefined; readonly onUnavailableReason?: ((cardId: string, reason: PreviewFrameNoPicture | undefined) => void) | undefined; readonly onDeviceShieldClick?: (() => void) | undefined }) {
  const t = useWebT();
  const browser = card.kind === "browser";
  const hosted = useGoat2HostedBrowserTab(browser ? card.threadId : undefined, browser ? card.tabId : undefined);
  const visible = useDocumentVisible();
  const layoutVersion = useContext(AgentStackLayoutContext);
  const browserFallback = (
    <div className="flex size-full items-center justify-center overflow-hidden text-muted-foreground">
      <Placeholder icon="globe" text={stopped || card.status === "stopped" ? undefined : t("previewSessions.noPreview")} dimmed={stopped || card.status === "stopped"} />
    </div>
  );
  const picture = (
    <div className="flex size-full items-center justify-center overflow-hidden text-muted-foreground">
      <TimelineThreadContext.Provider value={card.threadId ?? null}>
        <PreviewSessionPicture
          card={card}
          stopped={stopped}
          hidden={hidden}
          agentCursor={agentCursor}
          allowUnscopedCursor={allowUnscopedCursor}
          interactiveLiveView={large}
          isPinned={isPinned === true}
          appClosed={appClosed === true}
          onUnavailableReason={onUnavailableReason}
        />
      </TimelineThreadContext.Provider>
    </div>
  );
  if (hosted && (card.status !== "stopped" || card.keepLive === true)) {
    return <NativeBrowserPicture hosted={hosted} live={visible && !hidden} layoutVersion={`${layoutVersion}|${large ? "large" : "card"}`} controls={controls} fallback={browserFallback} />;
  }
  if (card.kind === "device" && onDeviceShieldClick) {
    return <>{picture}<DeviceCardShield onShieldClick={onDeviceShieldClick} />{controls({ overWebview: false })}</>;
  }
  return <>{picture}{controls({ overWebview: false })}</>;
}

const FROSTED_BASE =
  "pointer-events-auto absolute flex items-center justify-center rounded-full bg-black/70 text-white/95 shadow-sm ring-1 ring-inset ring-white/15 backdrop-blur-md transition-colors outline-none hover:bg-black/85 hover:text-white focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600";
const FROSTED_CIRCLE = `${FROSTED_BASE} size-6`;
const FROSTED_PILL = `${FROSTED_BASE} h-6 gap-1 px-2 text-xs leading-none`;

export function PreviewSessionCards({ cards, stopped, dockedHidden = false, onStop, onTakeOver, onResume, threadId }: CardsProps) {
  const desktopHolds = useDesktopHolds((state) => state.held);
  const t = useWebT();
  const machineName = useLocalMachineName();
  const explicitTakeovers = useExplicitTakeoverTabs();
  const hidden = usePreviewSessionStack((state) => threadId ? state.hidden[threadId] ?? EMPTY : EMPTY);
  const [localHidden, setLocalHidden] = useState<readonly string[]>(EMPTY);
  const [unavailableReasons, setUnavailableReasons] = useState<Readonly<Record<string, PreviewFrameNoPicture>>>({});
  const [closedAppCards, setClosedAppCards] = useState<Readonly<Record<string, true>>>({});
  const dismissTimersRef = useRef<Map<string, number>>(new Map());
  const dismiss = usePreviewSessionStack((state) => state.dismiss);
  const dismissCard = (cardId: string) => {
    if (threadId) {
      dismiss(threadId, cardId);
    } else {
      setLocalHidden((prev) => (prev.includes(cardId) ? prev : [...prev, cardId]));
    }
  };
  const handleUnavailableReason = (
    cardId: string,
    reason: PreviewFrameNoPicture | undefined,
    hasLiveFrame = false,
  ) => {
    setUnavailableReasons((prev) => {
      if (reason === undefined) {
        if (!(cardId in prev)) return prev;
        const next = { ...prev };
        delete next[cardId];
        return next;
      }
      if (prev[cardId] === reason) return prev;
      return { ...prev, [cardId]: reason };
    });
    if (reason === "windowGone") {
      setClosedAppCards((prev) => (prev[cardId] ? prev : { ...prev, [cardId]: true }));
    } else if (hasLiveFrame) {
      setClosedAppCards((prev) => {
        if (!prev[cardId]) return prev;
        const next = { ...prev };
        delete next[cardId];
        return next;
      });
    }
  };
  const [localExpanded, setLocalExpanded] = useState<string | null>(null);
  const [openInfoCardId, setOpenInfoCardId] = useState<string | null>(null);
  const storedExpanded = usePreviewSessionStack((state) => threadId ? state.expanded[threadId] ?? null : null);
  const setStoredExpanded = usePreviewSessionStack((state) => state.expand);
  const expanded = threadId ? storedExpanded : localExpanded;
  const setExpanded = (id: string | null) => { if (threadId) setStoredExpanded(threadId, id); else setLocalExpanded(id); };
  const [localPinned, setLocalPinned] = useState<ReadonlyMap<string, PreviewCard>>(new Map());
  const storedPinned = usePreviewSessionStack((state) => (threadId ? state.pinned[threadId] ?? EMPTY_PINNED : EMPTY_PINNED));
  const toggleStoredPin = usePreviewSessionStack((state) => state.togglePin);
  const syncStoredPinned = usePreviewSessionStack((state) => state.syncPinned);
  // Bare Escape collapses the expanded card without stopping automation, as the overlay-panel layer of the Escape
  // coordinator: a popover, dialog or menu above the card (its own session-info popover included) answers first.
  useEscapeLayer({
    tier: "overlayPanel",
    enabled: expanded !== null && !dockedHidden,
    claims: (event) =>
      !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey && openInfoCardId === null && !isInsideEscapeOwner(event.target),
    onEscape: () => setExpanded(null),
  });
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
  const isHiddenCard = (id: string) => hidden.includes(id) || localHidden.includes(id);
  const visible = [
    ...cards.filter((card) => !isHiddenCard(card.id)),
    ...pinnedValues
      .filter((card) => (!threadId || card.threadId === threadId) && !isHiddenCard(card.id) && !cards.some((active) => active.id === card.id))
      .map((card) => ({ ...card, status: "stopped" as const, keepLive: false })),
  ];
  const autoDismissIds = visible
    .filter((card) => {
      if (card.kind !== "desktop" || isCardPinned(card.id) || stopped || card.status !== "stopped") return false;
      const reason = unavailableReasons[card.id];
      return reason === "windowGone" || reason === "stopped";
    })
    .map((card) => card.id);
  const autoDismissKey = autoDismissIds.join("\0");
  // oxlint-disable-next-line goat/react-effect-budget -- schedules 1.5s fade auto-dismiss timers for unpinned stopped desktop cards after windowGone (UI-P2)
  useEffect(() => {
    const active = new Set(autoDismissKey ? autoDismissKey.split("\0") : []);
    const timers = dismissTimersRef.current;
    for (const [id, handle] of timers) {
      if (!active.has(id)) {
        window.clearTimeout(handle);
        timers.delete(id);
      }
    }
    for (const id of active) {
      if (timers.has(id)) continue;
      const handle = window.setTimeout(() => {
        timers.delete(id);
        if (threadId) {
          dismiss(threadId, id);
        } else {
          setLocalHidden((prev) => (prev.includes(id) ? prev : [...prev, id]));
        }
      }, WINDOW_GONE_AUTO_DISMISS_MS);
      timers.set(id, handle);
    }
  }, [autoDismissKey, dismiss, threadId]);
  // oxlint-disable-next-line goat/react-effect-budget -- clears pending auto-dismiss timers on unmount
  useEffect(() => () => {
    for (const handle of dismissTimersRef.current.values()) {
      window.clearTimeout(handle);
    }
    dismissTimersRef.current.clear();
  }, []);
  if (!visible.length) return null;
  return (
    <aside
      aria-label={t("previewSessions.title")}
      {...{ [AGENT_CARDS_SCROLL_ATTRIBUTE]: "" }}
      className="pointer-events-auto flex min-h-0 flex-col items-end gap-2 overflow-y-auto"
    >
      {visible.map((card) => {
        const target = card.kind === "unresolved" ? t("previewSessions.unresolvedTarget") : card.target;
        const isDevice = card.kind === "device";
        const large = expanded === card.id;
        const isPinned = isCardPinned(card.id);
        const isAutoDismissing = autoDismissIds.includes(card.id);
        const browserTakenOver =
          card.kind === "browser" &&
          card.status !== "stopped" &&
          isBrowserCardTakenOver(card, explicitTakeovers);
        // This host's emergency stop pauses only its own desktop, never a card of another machine. A person's
        // explicit Take over holds the app (SOFT_PAUSE) and reads the same: in your control, Resume hands back.
        const desktopStopped =
          card.kind === "desktop" && !card.machine && (stopped || Boolean(card.threadId && desktopHolds[card.threadId]));
        const devicePaused = isDevice && card.status === "paused";
        const status = desktopStopped || browserTakenOver || devicePaused ? "paused" : card.status;
        const statusLabel = t(desktopStopped || browserTakenOver ? "previewSessions.inControl" : `previewSessions.${status}`);
        const infoOpen = openInfoCardId === card.id;
        const activeDesktopForThread = cards.filter(
          (other) => other.kind === "desktop" && other.threadId === card.threadId && other.status !== "stopped",
        ).length;
        const showResume = desktopStopped || browserTakenOver || devicePaused;
        const showOpenDevice = isDevice && !showResume && card.status !== "stopped";
        const showTakeOver =
          !showResume && card.status !== "stopped" && (card.kind === "desktop" || card.kind === "browser");
        const controls = () => (
          <div
            data-card-hover-controls=""
            className={`pointer-events-none absolute inset-0 transition-opacity duration-150 ${
              infoOpen
                ? "opacity-100"
                : "opacity-0 group-hover/card:opacity-100 group-focus-within/card:opacity-100"
            }`}
          >
            <div
              aria-hidden="true"
              className="pointer-events-none absolute inset-x-0 top-0 h-11 bg-gradient-to-b from-black/30 to-transparent"
            />
            <div
              aria-hidden="true"
              className="pointer-events-none absolute inset-x-0 bottom-0 h-12 bg-gradient-to-t from-black/35 to-transparent"
            />
            {card.kind === "browser" ? (
              // The engine this tab's latest cell recorded; without one, the thread's latest (host-reported).
              card.engine ? (
                <BrowserEnginePill
                  engine={card.engine}
                  choice={card.engineChoice ?? null}
                  device={card.machine ? card.machine.name.trim() || card.machine.nodeId : machineName}
                  isRemote={Boolean(card.machine)}
                  variant="card"
                  thread={card.thread}
                  onOpenChange={(open) => setOpenInfoCardId((prev) => (open ? card.id : prev === card.id ? null : prev))}
                  className="absolute top-2 left-2"
                />
              ) : (
                <ThreadBrowserEnginePill
                  threadId={card.threadId}
                  device={card.machine ? card.machine.name.trim() || card.machine.nodeId : machineName}
                  isRemote={Boolean(card.machine)}
                  variant="card"
                  thread={card.thread}
                  onOpenChange={(open) => setOpenInfoCardId((prev) => (open ? card.id : prev === card.id ? null : prev))}
                  className="absolute top-2 left-2"
                />
              )
            ) : card.kind === "desktop" ? (
              <DesktopSessionInfoButton
                device={card.machine ? card.machine.name.trim() || card.machine.nodeId : machineName}
                isRemote={Boolean(card.machine)}
                thread={card.thread}
                onOpenChange={(open) => setOpenInfoCardId((prev) => (open ? card.id : prev === card.id ? null : prev))}
              />
            ) : isDevice ? (
              <DeviceSessionInfoButton
                platform={card.devicePlatform}
                physical={card.devicePhysical}
                device={machineName}
                isRemote={card.deviceHostId !== undefined && card.deviceHostId !== "local"}
                thread={card.thread}
                onOpenChange={(open) => setOpenInfoCardId((prev) => (open ? card.id : prev === card.id ? null : prev))}
              />
            ) : null}
            {status !== "stopped" && status !== "paused" ? (
              <CardTooltip label={t("previewSessions.stopEsc")}>
                <button
                  className={`${FROSTED_CIRCLE} top-2 right-2 hover:bg-red-600/90`}
                  type="button"
                  aria-label={t("previewSessions.stop")}
                  onClick={() => onStop(card)}
                >
                  <SquareIcon className="size-2.5 fill-current" />
                </button>
              </CardTooltip>
            ) : null}
            {showResume ? (
              <button
                className={`${FROSTED_PILL} bottom-2 left-2`}
                type="button"
                aria-label={t("previewSessions.resume")}
                onClick={() => onResume(card)}
              >
                <RotateCcwIcon aria-hidden="true" className="size-3 shrink-0" />
                <span>{t("previewSessions.resume")}</span>
              </button>
            ) : showOpenDevice ? (
              <button
                className={`${FROSTED_PILL} bottom-2 left-2`}
                type="button"
                aria-label={t("previewSessions.openDevice")}
                onClick={() => onTakeOver(card)}
              >
                <ExternalLinkIcon aria-hidden="true" className="size-3 shrink-0" />
                <span>{t("previewSessions.openDevice")}</span>
              </button>
            ) : showTakeOver ? (
              <button
                className={`${FROSTED_PILL} bottom-2 left-2`}
                type="button"
                aria-label={t("handoff.action.takeOver")}
                onClick={() => onTakeOver(card)}
              >
                <MousePointerClickIcon aria-hidden="true" className="size-3 shrink-0" />
                <span>{t("handoff.action.takeOver")}</span>
              </button>
            ) : null}
            <CardTooltip label={t(large ? "previewSessions.collapse" : "previewSessions.expand")}>
              <button
                className={`${FROSTED_CIRCLE} right-2 bottom-2`}
                type="button"
                aria-label={t(large ? "previewSessions.collapse" : "previewSessions.expand")}
                aria-expanded={large}
                onClick={() => setExpanded(large ? null : card.id)}
              >
                {large ? <MinimizeIcon className="size-3" /> : <MaximizeIcon className="size-3" />}
              </button>
            </CardTooltip>
          </div>
        );
        return (
          <article
            key={card.id}
            tabIndex={-1}
            data-card-kind={card.kind}
            data-card-orientation={isDevice ? "portrait" : "landscape"}
            data-expanded={large}
            data-size={large ? "large" : "card"}
            data-auto-dismissing={isAutoDismissing ? "true" : undefined}
            data-stack-interactive=""
            aria-label={`${target}: ${t(`previewSessions.${status}`)}`}
            className={`group/card pointer-events-auto shrink-0 overflow-hidden rounded-xl border bg-popover/95 p-0 text-popover-foreground shadow-md backdrop-blur-sm transition-opacity duration-300 motion-reduce:transition-none ${isAutoDismissing ? "opacity-60" : ""}`}
            style={{
              width: isDevice
                ? large
                  ? DEVICE_CARD_EXPANDED_WIDTH
                  : DEVICE_CARD_WIDTH_PX
                : large
                  ? "min(480px, 75vw)"
                  : 240,
            }}
          >
            <div className="relative flex h-[30px] items-center gap-1.5 border-b border-border/70 px-2.5">
              <span
                aria-hidden="true"
                data-card-app-icon={card.kind}
                className="flex size-4 shrink-0 items-center justify-center text-muted-foreground"
              >
                <CardHeaderIcon card={card} />
              </span>
              <CardTooltip label={`${target} · ${card.thread}`}>
                <span
                  data-card-target=""
                  className="min-w-0 flex-1 truncate font-medium text-xs leading-none"
                >
                  {target}
                </span>
              </CardTooltip>
              <span className="sr-only">{`${card.thread} · ${statusLabel}`}</span>
              <span
                role="img"
                data-status-tone={status}
                aria-label={statusLabel}
                className={`size-1.5 shrink-0 rounded-full ${STATUS_TONE[status]}`}
              />
              <CardTooltip label={t(isPinned ? "previewSessions.unpin" : "previewSessions.pin")}>
                <button
                  type="button"
                  className={`flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2 ${isPinned ? "bg-accent text-foreground" : ""}`}
                  aria-label={t(isPinned ? "previewSessions.unpin" : "previewSessions.pin")}
                  aria-pressed={isPinned}
                  onClick={() => onTogglePin(card)}
                >
                  <PinIcon className="size-3.5" />
                </button>
              </CardTooltip>
              {threadId ? (
                <CardTooltip label={t("previewSessions.close")}>
                  <button
                    type="button"
                    className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline focus-visible:outline-2"
                    aria-label={t("previewSessions.close")}
                    onClick={() => dismissCard(card.id)}
                  >
                    <XIcon className="size-3.5" />
                  </button>
                </CardTooltip>
              ) : null}
            </div>
            {card.handoffReason ? (
              <p
                data-handoff-reason=""
                className="truncate border-b border-amber-500/20 bg-amber-500/10 px-2.5 py-1 text-xs text-amber-700 dark:text-amber-300"
              >
                {card.handoffReason}
              </p>
            ) : null}
            <div
              className={`relative w-full overflow-hidden bg-muted/50 ${
                isDevice ? "aspect-[9/16]" : "aspect-[16/10]"
              }`}
            >
              <CardPicture
                card={card}
                stopped={stopped && !card.machine}
                hidden={dockedHidden}
                large={large}
                controls={controls}
                agentCursor={card.kind === "desktop" && card.threadId !== undefined}
                allowUnscopedCursor={activeDesktopForThread <= 1}
                isPinned={isPinned}
                appClosed={Boolean(closedAppCards[card.id])}
                onUnavailableReason={handleUnavailableReason}
                onDeviceShieldClick={isDevice ? () => onTakeOver(card) : undefined}
              />
            </div>
          </article>
        );
      })}
    </aside>
  );
}

const EMPTY: readonly string[] = [];
const EMPTY_PINNED: Readonly<Record<string, PreviewCard>> = {};

export function PreviewSessionStack({ threadId }: { readonly onOpenThread: (threadId: string) => void; readonly threadId?: string }) {
  const t = useWebT();
  const { cards, desktopActive: hostDesktopActive, stopped, client } = useComputerUseSessions();
  const { state: deviceState, refresh: refreshDevices } = useDeviceState(GOAT2_ENVIRONMENT_ID);
  const ref = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const panelOpen = useRightPanelStore((state) => ref ? selectThreadRightPanelState(state.byThreadKey, ref).isOpen : false);
  const shown = usePreviewSessionStack((state) => isPreviewStackShown(state, threadId));
  const allowNarrow = usePreviewSessionStack((state) => (threadId ? state.shown[threadId] === true : false));
  const reportActionError = (title: string, error: unknown) => {
    const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
    toastManager.add({
      type: "error",
      title,
      description: detail,
    });
  };
  const reportTakeOverError = (error: unknown) => reportActionError(t("handoff.action.takeOver"), error);
  const reportStopError = (error: unknown) => reportActionError(t("previewSessions.stop"), error);
  const reportResumeError = (error: unknown) => reportActionError(t("previewSessions.resume"), error);
  const takeOver = (card: PreviewCard) => {
    if (card.kind === "browser") {
      // BR-PAUSE-02: Mark explicit human takeover immediately in both local hold state and main-process
      // Input.ts so ONLY explicit Hand back / Resume returns agent control; never swallow takeover failures.
      stopBrowserCard(card, client, reportTakeOverError);
      if (card.threadId) {
        const cardRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.threadId));
        if (card.tabId) {
          useRightPanelStore.getState().openBrowser(cardRef, card.tabId);
        } else {
          const panel = selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, cardRef);
          const firstBrowser = panel.surfaces.find((surface) => surface.kind === "preview");
          if (firstBrowser) {
            useRightPanelStore.getState().activateSurface(cardRef, firstBrowser.id);
          } else {
            useRightPanelStore.getState().openBrowser(cardRef, null);
          }
        }
      }
      return;
    }
    if (card.kind === "device") {
      const targetThreadId = card.threadId || threadId;
      if (targetThreadId && card.deviceId) {
        const cardRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(targetThreadId));
        useRightPanelStore.getState().openDevice(cardRef, {
          hostId: card.deviceHostId ?? "local",
          deviceId: card.deviceId,
          platform: card.devicePlatform ?? "ios",
          name: card.target,
        });
      }
      return;
    }
    if (!client || card.kind !== "desktop") return;
    const threadView = card.threadId ? client.getSnapshot().state.threads[card.threadId] : undefined;
    const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
    if (card.threadId && openHandoff && typeof client.command === "function") {
      void Promise.resolve(
        client.command({ type: "handoff_take_over", threadId: card.threadId, requestId: openHandoff.requestId }),
      ).then(
        (res) => {
          if (res && typeof res === "object" && "ok" in res && res.ok === false) {
            reportTakeOverError(commandFailureMessage(res, "Failed to take over desktop handoff."));
          }
        },
        reportTakeOverError,
      );
      return;
    }
    // An explicit Take over keeps the run alive (SOFT_PAUSE): the person holds this app until Resume hands it back.
    if (!card.machine && card.threadId && holdDesktopThread(card.threadId, client, reportTakeOverError)) return;
    stopDesktopComputerUse(client, "Taken over by you", reportTakeOverError, card.machine);
  };
  const stopCard = (card: PreviewCard) => {
    if (card.kind === "desktop") {
      stopDesktopComputerUse(client, "Stopped by user", reportStopError, card.machine);
      return;
    }
    if (card.kind === "browser") {
      stopBrowserCard(card, client, reportStopError);
      return;
    }
    if (card.kind === "device") {
      try {
        const pending = stopDeviceTarget(
          {
            deviceId: card.deviceId,
            hostId: card.deviceHostId,
            platform: card.devicePlatform,
            physical: card.devicePhysical,
          },
          { pausePhysicalIos: devicePhysicalPause, pauseDevice: devicePause },
        );
        if (pending) {
          void Promise.resolve(pending).then((res) => {
            if (res && typeof res === "object" && "ok" in res && res.ok === false) {
              reportStopError(commandFailureMessage(res, "Failed to pause device."));
            }
          }, reportStopError);
        }
      } catch (error) {
        reportStopError(error);
      }
      return;
    }
    if (!client || !card.threadId || typeof client.command !== "function") return;
    void Promise.resolve(client.command({ type: "stop_thread", threadId: card.threadId })).catch(reportStopError);
  };
  const resumeSession = (card?: PreviewCard) => {
    if (card?.kind === "browser") {
      resumeBrowserCard(card, client, reportResumeError);
      return;
    }
    if (card?.kind === "device") {
      try {
        const pending = resumePhysicalDevice(
          card,
          devicePhysicalResume,
          refreshDevices,
          deviceAndroidResume,
          deviceResume,
        );
        if (pending) {
          void Promise.resolve(pending).then((res) => {
            if (res && typeof res === "object" && "ok" in res && res.ok === false) {
              reportResumeError(commandFailureMessage(res, "Failed to resume device."));
            }
          }, reportResumeError);
        }
      } catch (error) {
        reportResumeError(error);
      }
      return;
    }
    const targetThreadId = card?.threadId ?? threadId;
    if (card?.kind === "desktop" && !card.machine && targetThreadId && useDesktopHolds.getState().held[targetThreadId]) {
      releaseDesktopThread(targetThreadId, client, reportResumeError);
      // An emergency stop that came on top of the hold still needs its own resume below.
      if (!stopped) return;
    }
    if (targetThreadId) {
      for (const tabId of explicitTakeoverTabIdsForThread(targetThreadId)) {
        noteExplicitBrowserTakeover(targetThreadId, tabId, false);
        if (isRealRuntimeTabId(tabId)) {
          void clearDesktopExplicitHumanTakeover(tabId, reportResumeError);
        }
      }
    }
    if (!client) return;
    void Promise.resolve(client.resumeComputerUse()).catch(reportResumeError);
  };
  const deviceCards = deviceSessionsToPreviewCards({
    state: deviceState,
    threadTitleById: (id) => client?.getSnapshot().state.cards[id]?.title ?? t("inbox.untitledThread"),
  });
  const combinedCards = [
    ...cards,
    ...deviceCards.filter((dc) => !cards.some((existing) => existing.id === dc.id)),
  ];
  const desktopActive = hostDesktopActive ?? (!stopped && combinedCards.some((card) => card.kind === "desktop" && card.status !== "stopped"));
  const selectedCards = threadId ? combinedCards.filter((card) => card.threadId === threadId) : combinedCards;
  const dockedHidden = panelOpen || !shown;
  return <PreviewSessionStackSurface anchorKey={threadId} dockedHidden={dockedHidden} allowNarrow={allowNarrow}><PreviewSessionCards threadId={threadId} cards={selectedCards} desktopActive={desktopActive} dockedHidden={dockedHidden} stopped={stopped} onStop={stopCard} onTakeOver={takeOver} onResume={resumeSession} /></PreviewSessionStackSurface>;
}
