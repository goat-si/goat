// Adapted from GOAT 1 PreviewSessionStack / AgentScreenCard @ aff016ec4486.
import { type ReactElement, type ReactNode, useContext, useEffect, useState } from "react";
import {
  ExternalLinkIcon,
  GlobeIcon,
  MaximizeIcon,
  MinimizeIcon,
  MonitorIcon,
  MousePointerClickIcon,
  PinIcon,
  RotateCcwIcon,
  SmartphoneIcon,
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
import type { ScreenCellImageRef } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { deriveThread } from "../../../../host/store.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";
import { Placeholder, PreviewSessionPicture } from "./PreviewSessionPicture.tsx";
import { useGoat2HostedBrowserTab } from "../browser/Goat2BrowserHost.tsx";
import {
  clearDesktopExplicitHumanTakeover,
  explicitTakeoverTabIdsForThread,
  noteExplicitBrowserTakeover,
  setDesktopExplicitHumanTakeover,
  useExplicitTakeoverTabs,
  useThreadHold,
} from "../browser/personHold.ts";
import { AGENT_CARDS_SCROLL_ATTRIBUTE, NativeBrowserPicture } from "./NativeBrowserPicture.tsx";
import { useDocumentVisible } from "./livePictureSource.ts";
import { BrowserEnginePill } from "../browser/BrowserEnginePill.tsx";
import { useLocalMachineName } from "../browser/localMachineName.ts";
import { devicePhysicalResume, useDeviceState } from "../../state/device.ts";
import {
  DEVICE_CARD_EXPANDED_WIDTH,
  DEVICE_CARD_WIDTH_PX,
  DeviceCardShield,
  DeviceSessionInfoButton,
  deviceSessionsToPreviewCards,
} from "./DevicePreviewCard.tsx";

export interface PreviewCard {
  readonly id: string;
  readonly threadId?: string | undefined;
  readonly target: string;
  readonly thread: string;
  readonly status: "working" | "waiting" | "paused" | "stopped";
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
  if (card.kind === "device") return <SmartphoneIcon className="size-4" />;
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
          <MonitorIcon aria-hidden="true" className="size-3.5 shrink-0" />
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

function commandFailureMessage(res: unknown, fallback: string): string {
  if (!res || typeof res !== "object") return fallback;
  const record = res as {
    readonly error?: { readonly message?: string; readonly reason?: string; readonly code?: string };
    readonly message?: string;
    readonly code?: string;
  };
  return record.error?.message ?? record.error?.reason ?? record.error?.code ?? record.message ?? record.code ?? fallback;
}

function runtimeTabIdForCard(card: PreviewCard): string | null {
  if (!card.tabId) return null;
  if (card.tabId.startsWith("[")) return card.tabId;
  if (!card.threadId) return null;
  return JSON.stringify([GOAT2_ENVIRONMENT_ID, card.threadId, null, card.tabId]);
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
 * is a passive view and never shows a page a person drives, including when expanded. Unlike v1 :253-259, the
 * desktop's human-input events have no window identity, so an expanded card cannot identify the person's window.
 * The mask does not depend on the tab being drawn here or the session running (v1 masks on the owner alone): a browser
 * card whose tab this window does not host (a screen_run card with only a screenshot, a hibernated or closed tab) has
 * unknown ownership, so it fails closed while a person holds any browser tab of its thread (personHold.ts).
 * A window that could not know who held what (personHold.ts) says so in the mask.
 */
function CardPicture({ card, stopped, large, controls, agentCursor, allowUnscopedCursor, onDeviceShieldClick }: { readonly card: PreviewCard; readonly stopped: boolean; readonly large: boolean; readonly controls: (layer: { readonly overWebview: boolean }) => ReactNode; readonly agentCursor: boolean; readonly allowUnscopedCursor: boolean; readonly onDeviceShieldClick?: (() => void) | undefined }) {
  const t = useWebT();
  const browser = card.kind === "browser";
  const hosted = useGoat2HostedBrowserTab(browser ? card.threadId : undefined, browser ? card.tabId : undefined);
  const threadHold = useThreadHold(browser ? card.threadId : undefined);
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
          agentCursor={agentCursor}
          allowUnscopedCursor={allowUnscopedCursor}
          interactiveLiveView={large}
        />
      </TimelineThreadContext.Provider>
    </div>
  );
  const mask = !browser ? null : hosted ? (hosted.overlay?.controller === "human" ? "person" : hosted.hold) : card.threadId === undefined ? "unknown" : threadHold;
  if (mask) {
    return <><div data-browser-card-mask={mask} className="flex size-full items-center justify-center overflow-hidden"><Placeholder icon={mask === "person" ? "person" : "lock"} text={t(mask === "person" ? "previewSessions.personInControl" : "previewSessions.ownershipUnknown")} /></div>{controls({ overWebview: false })}</>;
  }
  if (hosted && card.status !== "stopped") {
    return <NativeBrowserPicture hosted={hosted} live={visible} layoutVersion={`${layoutVersion}|${large ? "large" : "card"}`} controls={controls} fallback={browserFallback} />;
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

export function PreviewSessionCards({ cards, stopped, desktopActive, dockedHidden = false, onStop, onTakeOver, onResume, threadId }: CardsProps) {
  const t = useWebT();
  const machineName = useLocalMachineName();
  const explicitTakeovers = useExplicitTakeoverTabs();
  const hidden = usePreviewSessionStack((state) => threadId ? state.hidden[threadId] ?? EMPTY : EMPTY);
  const dismiss = usePreviewSessionStack((state) => state.dismiss);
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
        const runtimeTabId = card.kind === "browser" ? runtimeTabIdForCard(card) : null;
        const browserTakenOver =
          card.kind === "browser" &&
          card.status !== "stopped" &&
          runtimeTabId !== null &&
          Boolean(explicitTakeovers[runtimeTabId]);
        const desktopStopped = stopped && card.kind === "desktop";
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
              <BrowserEnginePill
                engine="builtin"
                device={machineName}
                variant="card"
                thread={card.thread}
                onOpenChange={(open) => setOpenInfoCardId((prev) => (open ? card.id : prev === card.id ? null : prev))}
                className="absolute top-2 left-2"
              />
            ) : card.kind === "desktop" ? (
              <DesktopSessionInfoButton
                device={machineName}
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
            {card.status !== "stopped" ? (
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
            data-stack-interactive=""
            aria-label={`${target}: ${t(`previewSessions.${status}`)}`}
            onKeyDown={(event) => {
              if (event.key !== "Escape" || event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
              if (large) {
                if (!hasActiveDesktop) {
                  event.preventDefault();
                  event.stopPropagation();
                }
                setExpanded(null);
                return;
              }
              // Host-wide desktop emergency stop always takes priority over per-card browser/device Escape.
              if ((card.kind === "browser" || card.kind === "device") && card.status !== "stopped" && !hasActiveDesktop) {
                event.preventDefault();
                event.stopPropagation();
                onStop(card);
              }
            }}
            className="group/card pointer-events-auto shrink-0 overflow-hidden rounded-xl border bg-popover/95 p-0 text-popover-foreground shadow-md backdrop-blur-sm"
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
                    onClick={() => dismiss(threadId, card.id)}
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
                stopped={stopped || card.status === "stopped"}
                large={large}
                controls={controls}
                agentCursor={card.kind === "desktop" && card.threadId !== undefined}
                allowUnscopedCursor={activeDesktopForThread <= 1}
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
  const { state: deviceState } = useDeviceState(GOAT2_ENVIRONMENT_ID);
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
  const reportResumeError = (error: unknown) => reportActionError(t("previewSessions.resume"), error);
  const takeOver = (card: PreviewCard) => {
    if (card.kind === "browser") {
      // BR-PAUSE-02: Mark explicit human takeover immediately in both local hold state and main-process
      // Input.ts so ONLY explicit Hand back / Resume returns agent control; never swallow takeover failures.
      const runtimeTabId = runtimeTabIdForCard(card);
      if (card.threadId && runtimeTabId) {
        noteExplicitBrowserTakeover(card.threadId, runtimeTabId, true);
      }
      if (runtimeTabId) {
        void setDesktopExplicitHumanTakeover(runtimeTabId, true, reportTakeOverError);
      }
      if (client && card.threadId) {
        const threadView = client.getSnapshot().state.threads[card.threadId];
        const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
        if (openHandoff && typeof client.command === "function") {
          void Promise.resolve(
            client.command({ type: "handoff_take_over", threadId: card.threadId, requestId: openHandoff.requestId }),
          ).then(
            (res) => {
              if (res && typeof res === "object" && "ok" in res && res.ok === false) {
                reportTakeOverError(commandFailureMessage(res, "Failed to take over browser handoff."));
              }
            },
            reportTakeOverError,
          );
        }
      }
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
    void Promise.resolve(client.stopComputerUse("Taken over by you")).catch(reportTakeOverError);
  };
  const stopCard = (card: PreviewCard) => {
    if (!client || !card.threadId) return;
    void Promise.resolve(client.command({ type: "stop_thread", threadId: card.threadId })).catch(() => {});
  };
  const resumeSession = (card?: PreviewCard) => {
    if (card?.kind === "browser") {
      const runtimeTabId = runtimeTabIdForCard(card);
      if (runtimeTabId) {
        noteExplicitBrowserTakeover(card.threadId ?? "", runtimeTabId, false);
        void clearDesktopExplicitHumanTakeover(runtimeTabId, reportResumeError);
      }
      if (client && card.threadId) {
        const threadView = client.getSnapshot().state.threads[card.threadId];
        const openHandoff = deriveThread(threadView).openRequests.find((req) => req.kind === "handoff");
        if (openHandoff && typeof client.command === "function") {
          void Promise.resolve(
            client.command({ type: "resolve_request", threadId: card.threadId, requestId: openHandoff.requestId, outcome: "accept" }),
          ).then(
            (res) => {
              if (res && typeof res === "object" && "ok" in res && res.ok === false) {
                reportResumeError(commandFailureMessage(res, "Failed to hand back browser control."));
              }
            },
            reportResumeError,
          );
        }
      }
      return;
    }
    if (card?.kind === "device") {
      if (card.devicePhysical && card.deviceId) {
        void Promise.resolve(
          devicePhysicalResume({ udid: card.deviceId }, GOAT2_ENVIRONMENT_ID),
        ).catch(reportResumeError);
      }
      return;
    }
    const targetThreadId = card?.threadId ?? threadId;
    if (targetThreadId) {
      for (const tabId of explicitTakeoverTabIdsForThread(targetThreadId)) {
        noteExplicitBrowserTakeover(targetThreadId, tabId, false);
        void clearDesktopExplicitHumanTakeover(tabId, reportResumeError);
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
