// Shared browser live-picture helpers for PreviewSessionPicture and livePictureSource:
// stable subKey derivation, transient-skip retention, double-buffered PresentedFrame mounting,
// and priorId frame memory retention.
import type { LiveViewControlState, PreviewFrameEvent, PreviewFrameNoPicture, PreviewFrameSurface } from "@goat2/contracts-rs";
import type { PresentedFrame } from "../browser/browserFramePainter.ts";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";

const DEFAULT_ASPECT = 16 / 10;

export type LivePictureEvent = PreviewFrameEvent | PresentedFrame | null;
export type LiveDesktopFrame = Extract<PreviewFrameEvent, { type: "frame" }>;

export interface RetainedLivePicture {
  readonly src: string;
  readonly aspect: number;
}

export interface PictureMemoryLike {
  readonly cardId: string;
  readonly lastLive: RetainedLivePicture | null;
  readonly hadPrivate: boolean;
  readonly disconnectEpoch: number;
}

function isTransientPreviewNoPicture(reason: PreviewFrameNoPicture): boolean {
  return reason === "captureFailed" || reason === "windowUnknown";
}

export function createUnavailableHandler<U extends { readonly reason: PreviewFrameNoPicture }>(
  isActive: () => boolean,
  painter: { readonly hasFrame: () => boolean; readonly markInterrupted: () => void } | null,
  clear: (event: U) => void,
): (event: U) => void {
  return (event) => {
    if (!isActive() || handleBrowserPainterUnavailable(painter, event.reason)) return;
    clear(event);
  };
}

export function handleBrowserPainterUnavailable(
  painter: { readonly hasFrame: () => boolean; readonly markInterrupted: () => void } | null,
  reason: PreviewFrameNoPicture,
): boolean {
  if (!painter || !isTransientPreviewNoPicture(reason) || !painter.hasFrame()) return false;
  if (reason === "captureFailed") painter.markInterrupted();
  return true;
}

export function browserSubKeyTarget(
  surface: PreviewFrameSurface | undefined,
  cardId: string | undefined,
  tabId: string | undefined,
  target: string | undefined,
): { readonly keyCardId: string | undefined; readonly desktopLabel: string | undefined } {
  return {
    keyCardId: surface === "browser" && tabId ? undefined : cardId,
    desktopLabel: surface === "browser" ? undefined : target,
  };
}

export function matchCardPictureMemory<T extends PictureMemoryLike>(
  memory: T | null,
  cardId: string,
  priorId: string | undefined,
): T | null {
  if (memory === null) return null;
  return memory.cardId === cardId || (priorId !== undefined && memory.cardId === priorId) ? memory : null;
}

export function extractLivePictureState(event: LivePictureEvent): {
  readonly presentedFrame: PresentedFrame | null;
  readonly liveFrame: LiveDesktopFrame | null;
  readonly presentedAspect: number;
  readonly currentLive: RetainedLivePicture | null;
  readonly reason: PreviewFrameNoPicture | undefined;
} {
  const presentedFrame = event !== null && event.type === "frame" && "mount" in event ? event : null;
  const liveFrame = event !== null && event.type === "frame" && !("mount" in event) ? event : null;
  const presentedAspect =
    presentedFrame && presentedFrame.width > 0 && presentedFrame.height > 0
      ? presentedFrame.width / presentedFrame.height
      : DEFAULT_ASPECT;
  const liveSrc = liveFrame ? sanitizeMediaUrl(`data:${liveFrame.mime};base64,${liveFrame.data}`) : null;
  const presentedRawSrc = presentedFrame?.getSrc();
  const presentedRetainableSrc =
    presentedRawSrc && presentedRawSrc.startsWith("data:") ? sanitizeMediaUrl(presentedRawSrc) : null;
  const currentLive =
    liveFrame && liveSrc
      ? {
          src: liveSrc,
          aspect: liveFrame.width > 0 && liveFrame.height > 0 ? liveFrame.width / liveFrame.height : DEFAULT_ASPECT,
        }
      : presentedFrame && presentedRetainableSrc
        ? { src: presentedRetainableSrc, aspect: presentedAspect }
        : null;
  const reason = event?.type === "unavailable" ? event.reason : undefined;
  return { presentedFrame, liveFrame, presentedAspect, currentLive, reason };
}

export function shouldClearRetainedPicture(
  surface: PreviewFrameSurface | null,
  canWatch: boolean,
  reportedStopped: boolean,
  disconnected: boolean,
  reason: PreviewFrameNoPicture | undefined,
): boolean {
  if (!canWatch || reportedStopped || disconnected) return true;
  if (reason === "private" || reason === "screenRecordingNotGranted" || reason === "appNotApproved") return true;
  return (
    surface === "browser" &&
    (reason === "windowGone" || reason === "paused" || reason === "stopped" || reason === "unsupported")
  );
}

export function resolveLiveViewportSize(
  liveControl: LiveViewControlState | null,
  presented: PresentedFrame | null,
  liveFrame: LiveDesktopFrame | null,
): { readonly viewportWidth: number; readonly viewportHeight: number } {
  const pv = presented?.getViewport();
  return {
    viewportWidth: liveControl?.viewportWidth ?? pv?.width ?? presented?.width ?? liveFrame?.viewportWidth ?? liveFrame?.width ?? 1280,
    viewportHeight: liveControl?.viewportHeight ?? pv?.height ?? presented?.height ?? liveFrame?.viewportHeight ?? liveFrame?.height ?? 800,
  };
}

export function LivePictureCanvas({
  presented,
  shownLive,
  alt,
  control,
  imgClassName,
}: {
  readonly presented: PresentedFrame | null;
  readonly shownLive: RetainedLivePicture | null;
  readonly alt: string;
  readonly control: LiveViewControlState | null;
  readonly imgClassName: string;
}) {
  if (presented) {
    return (
      <div
        ref={(node) => {
          presented.mount(node, alt, control, { imgClassName });
        }}
        className="size-full"
      />
    );
  }
  if (!shownLive) return null;
  return <img src={shownLive.src} alt={alt} data-live-frame="true" draggable={false} className={imgClassName} />;
}
