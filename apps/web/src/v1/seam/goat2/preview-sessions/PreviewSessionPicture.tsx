// Adapted from GOAT 1 PreviewSessionThumbnail.tsx:49-97,171-296 @916b5ccc1b2.
import { type ReactNode, useEffect, useState } from "react";
import type { AssetResource } from "@goat/contracts";
import {
  PREVIEW_FRAME_BROWSER_MAX_WIDTH,
  PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS,
  PREVIEW_FRAME_STALE_MS,
  type PreviewFrameEvent,
  type PreviewFrameNoPicture,
  type PreviewFrameSurface,
} from "@goat2/contracts-rs";
import { GlobeIcon, LockIcon, MonitorIcon, MousePointerClickIcon } from "../../../components/solar/index.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { useOptionalHostClient } from "../../../../host/HostProvider.tsx";
import { useAssetUrls } from "../../assets/assetUrls.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import { AppPictureAgentCursor } from "./AppPictureAgentCursor.tsx";
import {
  clearPreviewCardDisconnected,
  clearPreviewCardPrivate,
  markPreviewCardDisconnected,
  markPreviewCardPrivate,
  useDocumentVisible,
  useHostConnectionEpoch,
  useLiveDesktopFrame,
  wasPreviewCardDisconnected,
  wasPreviewCardPrivate,
} from "./livePictureSource.ts";
import {
  LiveViewControlBar,
  LiveViewInteractiveSurface,
  useWebLiveViewControl,
} from "./LiveViewInteractiveOverlay.tsx";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

const DEFAULT_ASPECT = 16 / 10;

type LiveFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

type CardPictureMemory = {
  readonly cardId: string;
  readonly lastLive: { readonly src: string; readonly aspect: number } | null;
  readonly hadPrivate: boolean;
  readonly disconnectEpoch: number;
};

const REASON_KEY: Record<Exclude<PreviewFrameNoPicture, "private">, `previewSessions.reason.${Exclude<PreviewFrameNoPicture, "private">}`> = {
  screenRecordingNotGranted: "previewSessions.reason.screenRecordingNotGranted",
  appNotApproved: "previewSessions.reason.appNotApproved",
  windowGone: "previewSessions.reason.windowGone",
  windowUnknown: "previewSessions.reason.windowUnknown",
  paused: "previewSessions.reason.paused",
  stopped: "previewSessions.reason.stopped",
  unsupported: "previewSessions.reason.unsupported",
  captureFailed: "previewSessions.reason.captureFailed",
};

function useFrameStale(frame: LiveFrame | null): boolean {
  const [staleFrame, setStaleFrame] = useState<LiveFrame | null>(null);
  const alreadyStale = frame !== null && (frame.ageMs ?? 0) > PREVIEW_FRAME_STALE_MS;
  // oxlint-disable-next-line goat/react-effect-budget -- a frame that is not followed by another is only noticed by a timer
  useEffect(() => {
    if (frame === null || alreadyStale) return;
    const timer = window.setTimeout(() => setStaleFrame(frame), PREVIEW_FRAME_STALE_MS);
    return () => window.clearTimeout(timer);
  }, [frame, alreadyStale]);
  return frame !== null && (alreadyStale || staleFrame === frame);
}

/** A screen floating in its card's well at its own aspect; `lifted` false leaves only the box, for a screen not drawn yet. */
export function FittedScreen({ aspect, lifted = true, children }: { readonly aspect: number; readonly lifted?: boolean; readonly children: ReactNode }) {
  return (
    <div className="flex size-full items-center justify-center [container-type:size]">
      <div
        data-fitted-screen="true"
        className={`relative shrink-0 overflow-hidden rounded-lg ${lifted ? "shadow-sm ring-1 ring-black/10 dark:ring-white/10" : ""}`}
        style={{
          aspectRatio: aspect,
          width: `min(100cqw, ${aspect} * 100cqh)`,
        }}
      >
        {children}
      </div>
    </div>
  );
}

const PLACEHOLDER_ICON = {
  lock: LockIcon,
  monitor: MonitorIcon,
  globe: GlobeIcon,
  person: MousePointerClickIcon,
} as const;

export function Placeholder({ icon, text, dimmed }: { readonly icon: keyof typeof PLACEHOLDER_ICON; readonly text?: string | undefined; readonly dimmed?: boolean }) {
  const Icon = PLACEHOLDER_ICON[icon];
  return (
    <div className={`flex size-full flex-col items-center justify-center gap-1.5 px-3 text-center text-muted-foreground text-xs ${dimmed ? "opacity-50" : ""}`}>
      <Icon className="size-4" />
      {text ? <span>{text}</span> : null}
    </div>
  );
}

/**
 * `agentCursor`: draw the card's run's app cursor over the live picture (v1 PreviewSessionThumbnail.tsx:262-268). The
 * host's app cursor names a window, not the card's app, so the stack asks for it only on a thread's one live app card;
 * a card without its run draws none.
 */
export function PreviewSessionPicture({
  card,
  stopped = false,
  agentCursor = false,
  allowLive = true,
  interactive = false,
  hasActiveDesktop = false,
}: {
  readonly card: PreviewCard;
  readonly stopped?: boolean;
  readonly agentCursor?: boolean;
  readonly allowLive?: boolean;
  readonly interactive?: boolean;
  readonly hasActiveDesktop?: boolean;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const visible = useDocumentVisible();
  const isStopped = stopped || card.status === "stopped";
  const surface: PreviewFrameSurface = card.kind === "browser" ? "browser" : "desktop";
  const streamableKind = card.kind === "desktop" || card.kind === "browser";
  const watching = streamableKind && allowLive && Boolean(card.threadId) && visible && !isStopped;
  const liveTarget = streamableKind && card.threadId
    ? {
        cardId: card.id,
        threadId: card.threadId,
        ...(card.machine ? { machine: card.machine } : {}),
        surface,
        ...(card.tabId ? { tabId: card.tabId } : {}),
        ...(card.bundleId ? { bundleId: card.bundleId } : {}),
        target: card.target,
      }
    : null;
  const liveOptions =
    card.kind === "browser"
      ? { maxWidth: PREVIEW_FRAME_BROWSER_MAX_WIDTH, frameIntervalMs: PREVIEW_FRAME_BROWSER_MIN_INTERVAL_MS }
      : undefined;
  const event = useLiveDesktopFrame(client, liveTarget, watching, liveOptions);

  const connectionEpoch = useHostConnectionEpoch(client);
  const colon = connectionEpoch.indexOf(":");
  const connected = connectionEpoch.slice(0, colon) === "1";
  const disconnectEpoch = Number(connectionEpoch.slice(colon + 1));

  const [memory, setMemory] = useState<CardPictureMemory | null>(null);
  const liveFrame = event?.type === "frame" ? event : null;
  const liveSrc = liveFrame ? sanitizeMediaUrl(`data:${liveFrame.mime};base64,${liveFrame.data}`) : null;
  const currentLive = liveFrame && liveSrc
    ? {
        src: liveSrc,
        aspect: liveFrame.width > 0 && liveFrame.height > 0 ? liveFrame.width / liveFrame.height : DEFAULT_ASPECT,
      }
    : null;
  const reason = event?.type === "unavailable" ? event.reason : undefined;

  const sameCardMemory = memory?.cardId === card.id ? memory : null;
  // A stream that failed for this card (its machine's link lost, livePictureSource onDisconnect)
  // counts as a disconnect until a fresh frame: retained pixels are dropped, never shown on stop.
  const disconnected = !connected
    || (sameCardMemory !== null && sameCardMemory.disconnectEpoch !== disconnectEpoch)
    || (currentLive === null && wasPreviewCardDisconnected(card.id));
  const liveNow = disconnected ? null : currentLive;
  if (reason === "private") {
    markPreviewCardPrivate(card.id);
  } else if (disconnected && (sameCardMemory?.lastLive !== null || currentLive !== null)) {
    markPreviewCardDisconnected(card.id);
  } else if (liveNow !== null) {
    clearPreviewCardPrivate(card.id);
    clearPreviewCardDisconnected(card.id);
  }
  // Clear retained JPEGs on document hide, live-off, WS disconnect/teardown, or Private lock so
  // pre-hide or pre-disconnect pixels never resurrect when a card stops or reconnects before a fresh frame.
  const nextLastLive = !visible || !allowLive || reason === "private" || disconnected
    ? null
    : (liveNow ?? sameCardMemory?.lastLive ?? null);
  const nextHadPrivate = liveNow !== null
    ? false
    : reason === "private"
      ? true
      : (sameCardMemory?.hadPrivate || wasPreviewCardPrivate(card.id));
  const nextDisconnected = liveNow !== null
    ? false
    : disconnected || wasPreviewCardDisconnected(card.id);
  const nextMemory: CardPictureMemory | null =
    nextLastLive !== null || nextHadPrivate || disconnectEpoch > 0
      ? { cardId: card.id, lastLive: nextLastLive, hadPrivate: nextHadPrivate, disconnectEpoch }
      : null;
  if (
    nextMemory?.cardId !== memory?.cardId ||
    nextMemory?.lastLive?.src !== memory?.lastLive?.src ||
    nextMemory?.lastLive?.aspect !== memory?.lastLive?.aspect ||
    nextMemory?.hadPrivate !== memory?.hadPrivate ||
    nextMemory?.disconnectEpoch !== memory?.disconnectEpoch
  ) {
    setMemory(nextMemory);
  }

  const stale = useFrameStale(watching && liveNow ? liveFrame : null);
  const interactiveActive = Boolean(
    interactive &&
      watching &&
      liveNow !== null &&
      reason !== "private" &&
      !isStopped &&
      connected &&
      card.threadId,
  );
  const liveControl = useWebLiveViewControl({
    client,
    threadId: card.threadId ?? "",
    machine: card.machine,
    surface,
    tabId: card.tabId,
    active: interactiveActive,
    hasActiveDesktop,
    disconnectEpoch,
    frameViewportWidth: liveFrame?.viewportWidth,
    frameViewportHeight: liveFrame?.viewportHeight,
    fallbackViewportWidth: liveFrame?.width ?? 1280,
    fallbackViewportHeight: liveFrame?.height ?? 800,
  });

  const resources: AssetResource[] = card.imageRef
    ? [{ _tag: "attachment", attachmentId: card.imageRef.attachmentId, fileName: "screen.png", mimeType: card.imageRef.mimeType } as AssetResource]
    : [];
  const [assetUrl] = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);
  const fallbackSrc = sanitizeMediaUrl(card.image ?? assetUrl);

  // A private screen (secure text field or private browsing) hides every picture immediately.
  if (reason === "private") {
    return <Placeholder icon="lock" text={t("previewSessions.private")} />;
  }

  const shownLive = liveNow ?? (isStopped ? nextLastLive : null);
  if (shownLive) {
    const imageNode = (
      <img
        src={shownLive.src}
        alt={card.target}
        data-live-frame="true"
        className={`size-full object-contain ${isStopped ? "opacity-50 grayscale" : ""}`}
      />
    );
    const screenNode = (
      <FittedScreen aspect={shownLive.aspect}>
        {interactiveActive ? (
          <LiveViewInteractiveSurface control={liveControl}>
            {imageNode}
          </LiveViewInteractiveSurface>
        ) : (
          imageNode
        )}
        {agentCursor && liveNow !== null && !isStopped && !liveControl.controlling && card.kind === "desktop" && card.threadId && card.runId ? (
          <AppPictureAgentCursor threadId={card.threadId} runId={card.runId} />
        ) : null}
      </FittedScreen>
    );
    if (interactiveActive) {
      return (
        <div className="flex size-full flex-col gap-1">
          <LiveViewControlBar control={liveControl} canOperate={interactiveActive} />
          <div className="relative min-h-0 flex-1">
            {screenNode}
            {stale ? (
              <span
                data-live-frame-stale="true"
                className="pointer-events-none absolute top-1.5 right-1.5 rounded bg-background/85 px-2 py-0.5 text-muted-foreground text-xs"
              >
                {t("previewSessions.notUpdating")}
              </span>
            ) : null}
          </div>
        </div>
      );
    }
    return (
      <div className="relative size-full">
        {screenNode}
        {stale ? (
          <span
            data-live-frame-stale="true"
            className="pointer-events-none absolute top-1.5 right-1.5 rounded bg-background/85 px-2 py-0.5 text-muted-foreground text-xs"
          >
            {t("previewSessions.notUpdating")}
          </span>
        ) : null}
      </div>
    );
  }

  // Actionable live-capture refusals replace the placeholder with v1's exact explanation.
  if (reason !== undefined && reason !== "unsupported" && reason !== "windowUnknown") {
    return <Placeholder icon={card.kind === "browser" ? "globe" : "monitor"} text={isStopped ? undefined : t(REASON_KEY[reason])} dimmed={isStopped} />;
  }

  // Once a card has been private or its live WebSocket tore down, never fall back to a stale
  // screen-cell image until a fresh non-private live frame arrives. Browser cards never fall back
  // to an unverified static screenshot (CardPicture rule).
  if (card.kind !== "browser" && !nextHadPrivate && !nextDisconnected && fallbackSrc) {
    return <img src={fallbackSrc} alt={card.target} className="h-full w-full object-contain" />;
  }

  if (reason !== undefined) {
    return <Placeholder icon={card.kind === "browser" ? "globe" : "monitor"} text={isStopped ? undefined : t(REASON_KEY[reason])} dimmed={isStopped} />;
  }

  if (nextHadPrivate) {
    return <Placeholder icon="lock" text={t("previewSessions.private")} dimmed={isStopped} />;
  }

  return <Placeholder icon={card.kind === "browser" ? "globe" : "monitor"} text={isStopped ? undefined : t("previewSessions.noPreview")} dimmed={isStopped} />;
}
