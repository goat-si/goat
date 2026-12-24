import { useLatestRef } from "../lib/useLatest";
// Adapted from GOAT 1 PreviewSessionThumbnail.tsx:49-97,171-296 @916b5ccc1b2.
import {
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  useEffect,
  useRef,
  useState,
} from "react";
import type { AssetResource } from "@goat2/contracts";
import {
  PREVIEW_FRAME_STALE_MS,
  type LiveViewInputEvent,
  type LiveViewMouseButton,
  type PreviewFrameEvent,
  type PreviewFrameNoPicture,
  type PreviewFrameSurface,
} from "@goat2/contracts-rs";
import { GlobeIcon, LockIcon, MonitorIcon, MousePointerClickIcon, SmartphoneIcon } from "../components/solar/index.tsx";
import { toastManager } from "../components/ui/toast";
import { useWebT, type WebTranslationKey, webT } from "../i18n/index.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { browserReloadChord } from "../ui-state/browserReloadShortcut.ts";
import { useAssetUrls } from "../assets/assetUrls.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import { AppPictureAgentCursor } from "./AppPictureAgentCursor.tsx";
import { BrowserLiveMirrorCursor, PhoneLiveMirrorCursor } from "./BrowserLiveMirrorCursor.tsx";
import { threadKey, threadKeyParts } from "../host/threadIdentity.ts";
import { RemoteBrowserImeSink } from "../browser/RemoteBrowserImeSink.tsx";
import { createLiveImeGuard, liveKeyTypesText, resetLiveImeGuard, suppressLiveImeKey } from "../browser/remoteBrowserInput.ts";
import {
  clearPreviewCardDisconnected,
  clearPreviewCardPrivate,
  clearPriorPreviewRunStop,
  markPreviewCardDisconnected,
  markPreviewCardPrivate,
  markPreviewRunStopped,
  useDocumentVisible,
  useHostConnectionEpoch,
  useLiveDesktopFrame,
  useLiveDeviceFrame,
  useLiveViewControl,
  wasPreviewCardDisconnected,
  wasPreviewCardPrivate,
  wasPreviewRunStopped,
} from "./livePictureSource.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";
import { browserLiveTabId } from "./browserLiveTabId.ts";
import { shownCardTarget } from "./shownCardTarget.ts";
import "../i18n/groups/surfaceView.ts";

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

function reasonTranslationKey(reason: Exclude<PreviewFrameNoPicture, "private">): WebTranslationKey {
  if (reason === "screenRecordingNotGranted") {
    const desktopPlatform = typeof window !== "undefined" ? window.goat2Desktop?.platform : undefined;
    if (desktopPlatform === "win32") return "previewSessions.reason.screenRecordingNotGrantedWindows";
    if (desktopPlatform === "linux") return "previewSessions.reason.screenRecordingNotGrantedLinux";
  }
  return REASON_KEY[reason];
}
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
  smartphone: SmartphoneIcon,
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

const MAX_LIVE_CLICK_COUNT = 10;
const MAX_LIVE_WHEEL_DELTA = 32_768;

function clampLiveWheelDelta(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(-MAX_LIVE_WHEEL_DELTA, Math.min(MAX_LIVE_WHEEL_DELTA, Math.round(value)));
}

function mouseButtonFromIndex(button: number): LiveViewMouseButton {
  if (button === 1) return "middle";
  if (button === 2) return "right";
  return "left";
}

function modifiersBitmask(event: {
  readonly shiftKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
}): number {
  return (
    (event.altKey ? 1 : 0) |
    (event.ctrlKey ? 2 : 0) |
    (event.metaKey ? 4 : 0) |
    (event.shiftKey ? 8 : 0)
  );
}

function scaleClientPoint(
  el: HTMLElement,
  clientX: number,
  clientY: number,
  viewportWidth: number,
  viewportHeight: number,
): { readonly x: number; readonly y: number } {
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0 || rect.height <= 0) return { x: 0, y: 0 };
  const rx = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width));
  const ry = Math.min(1, Math.max(0, (clientY - rect.top) / rect.height));
  return {
    x: Math.round(rx * viewportWidth),
    y: Math.round(ry * viewportHeight),
  };
}

/**
 * `agentCursor`: draw the card's run's app cursor over the live picture (v1 PreviewSessionThumbnail.tsx:262-268).
 * Pairs `frame.cursorState` / `frame.cursor` directly when carried on the frame, or falls back to the window-scoped
 * live cursor stream with `cursorAt < capturedAt` freshness checking so multi-card live frames work accurately.
 */
export function PreviewSessionPicture({
  card,
  stopped = false,
  hidden = false,
  agentCursor = false,
  allowUnscopedCursor = true,
  interactiveLiveView = false,
  liveControlToggle = true,
  isPinned = false,
  appClosed = false,
  onUnavailableReason,
}: {
  readonly card: PreviewCard;
  readonly stopped?: boolean;
  readonly hidden?: boolean;
  readonly agentCursor?: boolean;
  readonly allowUnscopedCursor?: boolean;
  readonly interactiveLiveView?: boolean;
  /** Show the picture's own Take control / Give back pill; Stage Mode yields and resumes from its header instead. */
  readonly liveControlToggle?: boolean;
  readonly isPinned?: boolean;
  readonly appClosed?: boolean;
  readonly onUnavailableReason?: ((cardId: string, reason: PreviewFrameNoPicture | undefined, hasLiveFrame?: boolean) => void) | undefined;
}) {
  const t = useWebT();
  const client = useOptionalHostClient();
  const visible = useDocumentVisible();
  const connectionEpoch = useHostConnectionEpoch(client);
  const colon = connectionEpoch.indexOf(":");
  const connected = connectionEpoch.slice(0, colon) === "1";
  const disconnectEpoch = Number(connectionEpoch.slice(colon + 1));
  const isStopped = stopped || card.status === "stopped";
  const surface: PreviewFrameSurface | null =
    card.kind === "desktop" ? "desktop" : card.kind === "browser" ? "browser" : null;
  const runKey = JSON.stringify([card.id, card.runId]);
  const [hostStopKey, setHostStopKey] = useState<string | null>(null);
  const hostStopped = hostStopKey === runKey || wasPreviewRunStopped(card.id, card.runId);
  const unscopedStoppedBrowser = surface === "browser" && card.status === "stopped" && !card.tabId;
  const canWatch =
    visible &&
    !hidden &&
    connected &&
    !stopped &&
    !hostStopped &&
    !unscopedStoppedBrowser &&
    (card.status !== "stopped" || card.keepLive === true);
  const watching = surface !== null && Boolean(card.threadId) && canWatch;
  const liveTabId = surface === "browser" ? browserLiveTabId(card) : undefined;
  const liveTarget = surface !== null && card.threadId
    ? {
        cardId: card.id,
        threadId: card.threadId,
        ...(card.machine ? { machine: card.machine } : {}),
        ...(surface === "browser" ? { surface } : {}),
        ...(surface === "browser" && liveTabId ? { tabId: liveTabId } : {}),
        ...(card.bundleId ? { bundleId: card.bundleId } : {}),
        target: card.target,
      }
    : null;
  const event = useLiveDesktopFrame(client, liveTarget, watching);
  const reportedStopped = event?.type === "unavailable" && event.reason === "stopped";
  if (reportedStopped && !hostStopped) {
    markPreviewRunStopped(card.id, card.runId);
    setHostStopKey(runKey);
  }
  const watchingDevice = card.kind === "device" && Boolean(card.deviceId) && canWatch;
  const deviceTarget =
    card.kind === "device" && card.deviceId
      ? {
          deviceId: card.deviceId,
          hostId: card.deviceHostId,
          platform: card.devicePlatform,
          physical: card.devicePhysical,
        }
      : null;
  const liveDeviceFrame = useLiveDeviceFrame(deviceTarget, watchingDevice);
  const [deviceMemory, setDeviceMemory] = useState<{ cardId: string; aspect: number } | null>(null);
  const [deviceClock, setDeviceClock] = useState(0);
  const liveControlTarget =
    interactiveLiveView && surface !== null && card.threadId
      ? {
          threadId: card.threadId,
          ...(card.machine ? { machine: card.machine } : {}),
          surface,
          ...(surface === "browser" && liveTabId ? { tabId: liveTabId } : {}),
        }
      : null;
  const liveControl = useLiveViewControl(client, liveControlTarget);
  const inLiveControl = Boolean(
    liveControlTarget && liveControl?.controller === "you" && liveControl.canOperate && !isStopped,
  );
  const [controlBusy, setControlBusy] = useState(false);
  // The live view's hidden IME sink and its composition state (mounted only while the person holds the surface).
  const [imeGuard] = useState(createLiveImeGuard);
  const imeInputRef = useRef<HTMLTextAreaElement | null>(null);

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
  const reportedReason: PreviewFrameNoPicture | undefined = hostStopped || reportedStopped ? "stopped" : reason;
  const hasLiveFrame = liveFrame !== null;
  const onUnavailableReasonRef = useLatestRef(onUnavailableReason);
  // oxlint-disable-next-line goat/react-effect-budget -- reports live-frame unavailable reasons (e.g. windowGone) to PreviewSessionCards for unpinned auto-dismiss
  useEffect(() => {
    onUnavailableReasonRef.current?.(card.id, reportedReason, hasLiveFrame);
    // A picture that leaves (the card's tab is drawn by its own webview now) takes its reason along.
    return () => onUnavailableReasonRef.current?.(card.id, undefined);
  }, [card.id, reportedReason, hasLiveFrame]);

  const sameCardMemory = memory?.cardId === card.id ? memory : null;
  // A stream that failed for this card (its machine's link lost, livePictureSource onDisconnect)
  // counts as a disconnect until a fresh frame: retained pixels are dropped, never shown on stop.
  const disconnected = !connected
    || (sameCardMemory !== null && sameCardMemory.disconnectEpoch !== disconnectEpoch)
    || (currentLive === null && liveDeviceFrame === null && wasPreviewCardDisconnected(card.id));
  const safeDevice = watchingDevice && !disconnected && reason !== "private" && reason !== "screenRecordingNotGranted" && reason !== "appNotApproved";
  const currentDevice = safeDevice ? liveDeviceFrame : null;
  const retainedDevice = safeDevice && deviceMemory?.cardId === card.id ? deviceMemory : null;
  const shownDevice = currentDevice;
  // oxlint-disable-next-line goat/react-effect-budget -- a retained device frame that is not followed by another is only noticed as stale by a timer
  useEffect(() => {
    if (!shownDevice) return;
    const delay = Math.max(0, shownDevice.capturedAt + PREVIEW_FRAME_STALE_MS + 1 - Date.now());
    const timer = window.setTimeout(() => setDeviceClock(Date.now()), delay);
    return () => window.clearTimeout(timer);
  }, [shownDevice?.capturedAt]);
  const liveNow = disconnected || !canWatch || reportedStopped ? null : currentLive;
  const shouldMarkPrivate = reason === "private";
  const shouldMarkDisconnected =
    !shouldMarkPrivate && disconnected && (sameCardMemory?.lastLive !== null || currentLive !== null);
  const shouldClearMarkers = !shouldMarkPrivate && !shouldMarkDisconnected && (liveNow !== null || currentDevice !== null);
  // Clear retained JPEGs on document hide, WS disconnect/teardown, or Private lock so pre-hide
  // or pre-disconnect pixels never resurrect when a card stops or reconnects before a fresh frame.
  const nextLastLive = !canWatch || reportedStopped || reason === "private" || reason === "screenRecordingNotGranted" || reason === "appNotApproved" || disconnected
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
  const hasNextMemory = nextLastLive !== null || nextHadPrivate || disconnectEpoch > 0;
  const nextLastSrc = nextLastLive?.src ?? null;
  const nextLastAspect = nextLastLive?.aspect ?? null;
  // oxlint-disable-next-line goat/react-effect-budget -- persists card privacy/disconnect markers and retained frame memory outside render for StrictMode safety
  useEffect(() => {
    clearPriorPreviewRunStop(card.id, card.runId);
    if (shouldMarkPrivate) {
      markPreviewCardPrivate(card.id);
    } else if (shouldMarkDisconnected) {
      markPreviewCardDisconnected(card.id);
    } else if (shouldClearMarkers) {
      clearPreviewCardPrivate(card.id);
      clearPreviewCardDisconnected(card.id);
    }
    if (!safeDevice) {
      setDeviceMemory((prev) => (prev === null ? prev : null));
    }
    setMemory((prev) => {
      if (!hasNextMemory) return prev === null ? prev : null;
      if (
        prev !== null &&
        prev.cardId === card.id &&
        prev.lastLive?.src === nextLastSrc &&
        prev.lastLive?.aspect === nextLastAspect &&
        prev.hadPrivate === nextHadPrivate &&
        prev.disconnectEpoch === disconnectEpoch
      ) {
        return prev;
      }
      return {
        cardId: card.id,
        lastLive:
          nextLastSrc !== null && nextLastAspect !== null
            ? { src: nextLastSrc, aspect: nextLastAspect }
            : null,
        hadPrivate: nextHadPrivate,
        disconnectEpoch,
      };
    });
  }, [
    card.id,
    card.runId,
    currentDevice,
    disconnectEpoch,
    hasNextMemory,
    nextHadPrivate,
    nextLastAspect,
    nextLastSrc,
    safeDevice,
    shouldClearMarkers,
    shouldMarkDisconnected,
    shouldMarkPrivate,
  ]);

  const stale = useFrameStale(watching && liveNow ? liveFrame : null);

  const resources: AssetResource[] = card.imageRef
    ? [{ _tag: "attachment", attachmentId: card.imageRef.attachmentId, fileName: "screen.png", mimeType: card.imageRef.mimeType } as AssetResource]
    : [];
  const [assetUrl] = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);
  const fallbackSrc = sanitizeMediaUrl(card.image ?? assetUrl);

  // A private screen (secure text field or private browsing) hides every picture immediately.
  if (reason === "private") {
    return <Placeholder icon="lock" text={t("previewSessions.private")} />;
  }
  if (hostStopped || reportedStopped) {
    return <Placeholder icon="monitor" text={t("previewSessions.reason.stopped")} />;
  }

  const shownLive = liveNow ?? nextLastLive;
  if (shownLive) {
    const viewportWidth = liveControl?.viewportWidth ?? liveFrame?.viewportWidth ?? liveFrame?.width ?? 1280;
    const viewportHeight = liveControl?.viewportHeight ?? liveFrame?.viewportHeight ?? liveFrame?.height ?? 800;
    const canToggleLiveControl = Boolean(
      interactiveLiveView &&
        !isStopped &&
        liveControlTarget &&
        client &&
        typeof client.liveViewTakeControl === "function" &&
        typeof client.liveViewReleaseControl === "function",
    );

    const reportLiveControlError = (title: string, error: unknown) => {
      const detail = error instanceof Error && error.message.trim().length > 0 ? error.message.trim() : String(error);
      toastManager.add({ type: "error", title, description: detail });
    };

    const handleTakeLiveControl = () => {
      if (!client || !liveControlTarget || controlBusy) return;
      resetLiveImeGuard(imeGuard);
      setControlBusy(true);
      void Promise.resolve(client.liveViewTakeControl(liveControlTarget))
        .then((res) => {
          if (!res.ok) {
            reportLiveControlError(
              t("previewSessions.liveView.takeControl"),
              res.error?.message ?? res.error?.reason ?? res.error?.code ?? webT("surfaceView.takeLiveFailed"),
            );
          }
        }, (error) => reportLiveControlError(t("previewSessions.liveView.takeControl"), error))
        .finally(() => setControlBusy(false));
    };

    const handleReleaseLiveControl = () => {
      if (!client || !liveControlTarget || controlBusy) return;
      resetLiveImeGuard(imeGuard);
      setControlBusy(true);
      void Promise.resolve(client.liveViewReleaseControl(liveControlTarget))
        .then((res) => {
          if (!res.ok) {
            reportLiveControlError(
              t("previewSessions.liveView.giveBack"),
              res.error?.message ?? res.error?.reason ?? res.error?.code ?? webT("surfaceView.releaseLiveFailed"),
            );
          }
        }, (error) => reportLiveControlError(t("previewSessions.liveView.giveBack"), error))
        .finally(() => setControlBusy(false));
    };

    const sendLiveInput = (inputEvent: LiveViewInputEvent) => {
      if (!inLiveControl || !client || !liveControlTarget || typeof client.liveViewInput !== "function") return;
      void Promise.resolve(client.liveViewInput({ ...liveControlTarget, event: inputEvent }))
        .then((res) => {
          if (res && !res.ok && res.error?.reason !== "overloaded") {
            reportLiveControlError(
              t("previewSessions.liveView.takeControl"),
              res.error?.message ?? res.error?.reason ?? res.error?.code ?? t("surfaceView.liveInputFailed"),
            );
          }
        }, () => undefined);
    };

    const dispatchPointer = (action: "down" | "move" | "up", pointerEvent: ReactPointerEvent<HTMLDivElement>) => {
      if (!inLiveControl) return;
      // Desktop CUA ignores hover moves; skip them so hovering never saturates the 64-slot Pen 2 queue.
      if (action === "move" && surface === "desktop" && (pointerEvent.buttons & 7) === 0) return;
      if (action === "down") {
        // The IME sink takes the keys so an OS input method (Korean, Japanese, Chinese) composes into it.
        const sink = imeInputRef.current;
        if (sink) sink.focus({ preventScroll: true });
        else pointerEvent.currentTarget.focus();
      }
      const { x, y } = scaleClientPoint(
        pointerEvent.currentTarget,
        pointerEvent.clientX,
        pointerEvent.clientY,
        viewportWidth,
        viewportHeight,
      );
      sendLiveInput({
        type: "mouse",
        action,
        x,
        y,
        button: mouseButtonFromIndex(pointerEvent.button),
        buttons: pointerEvent.buttons & 7,
        clickCount: action === "down" ? Math.min(MAX_LIVE_CLICK_COUNT, Math.max(1, pointerEvent.detail)) : 0,
        modifiers: modifiersBitmask(pointerEvent),
      });
    };

    const dispatchKey = (action: "down" | "up", keyEvent: ReactKeyboardEvent<HTMLDivElement>) => {
      if (!inLiveControl) return;
      if (suppressLiveImeKey(imeGuard, action, keyEvent, keyEvent.timeStamp)) return;
      // Let native paste fire `onPaste` so pasted text/Unicode routes via `LiveViewInputEvent::Text` (desktop and browser;
      // on the desktop also Cmd/Ctrl+Shift+V).
      if (
        (keyEvent.metaKey || keyEvent.ctrlKey) &&
        !keyEvent.altKey &&
        (surface === "desktop" || !keyEvent.shiftKey) &&
        keyEvent.key.toLowerCase() === "v"
      ) {
        return;
      }
      keyEvent.preventDefault();
      keyEvent.stopPropagation();
      // A page never gets the browser's reload chords as keys, so a browser session reloads through its reload input
      // (hard reload bypasses the cache), once per press.
      const reload = surface === "browser" ? browserReloadChord(keyEvent, navigator.platform) : null;
      if (reload !== null) {
        if (action === "down" && !keyEvent.repeat) {
          sendLiveInput({ type: "reload", ...(reload === "hard-reload" ? { ignoreCache: true } : {}) });
        }
        return;
      }
      // Cmd and Ctrl chords are shortcuts and carry no text; Option and AltGr (Ctrl+Alt) characters are typed.
      const typed = liveKeyTypesText(action, keyEvent);
      sendLiveInput({
        type: "key",
        action,
        key: keyEvent.key,
        code: keyEvent.code,
        ...(typeof keyEvent.keyCode === "number" && keyEvent.keyCode > 0 ? { keyCode: keyEvent.keyCode } : {}),
        ...(typed ? { text: keyEvent.key } : {}),
        modifiers: modifiersBitmask(keyEvent),
      });
    };

    // React 19 ref cleanup registers a non-passive wheel listener while in live control (0 useEffect hooks).
    const attachLiveWheelRef = (node: HTMLDivElement | null) => {
      if (!node || !inLiveControl) return;
      const onWheel = (wheelEvent: WheelEvent) => {
        wheelEvent.preventDefault();
        wheelEvent.stopPropagation();
        const { x, y } = scaleClientPoint(node, wheelEvent.clientX, wheelEvent.clientY, viewportWidth, viewportHeight);
        sendLiveInput({
          type: "wheel",
          x,
          y,
          deltaX: clampLiveWheelDelta(wheelEvent.deltaX),
          deltaY: clampLiveWheelDelta(wheelEvent.deltaY),
          modifiers: modifiersBitmask(wheelEvent),
        });
      };
      node.addEventListener("wheel", onWheel, { passive: false });
      return () => {
        node.removeEventListener("wheel", onWheel);
      };
    };

    return (
      <div className="relative size-full">
        <FittedScreen aspect={shownLive.aspect}>
          <div
            ref={attachLiveWheelRef}
            tabIndex={inLiveControl ? 0 : undefined}
            data-live-view-interactive={inLiveControl ? "true" : undefined}
            className={`relative size-full outline-none ${inLiveControl ? "cursor-crosshair" : ""}`}
            onPointerDown={inLiveControl ? (ev) => dispatchPointer("down", ev) : undefined}
            onPointerMove={inLiveControl ? (ev) => dispatchPointer("move", ev) : undefined}
            onPointerUp={inLiveControl ? (ev) => dispatchPointer("up", ev) : undefined}
            onFocus={
              inLiveControl
                ? (ev) => {
                    // Focus given to the surface itself (Stage after a yield, Tab) moves on into the IME sink.
                    if (ev.target === ev.currentTarget) imeInputRef.current?.focus({ preventScroll: true });
                  }
                : undefined
            }
            onContextMenu={inLiveControl ? (ev) => ev.preventDefault() : undefined}
            onPaste={
              inLiveControl
                ? (ev) => {
                    const text = ev.clipboardData.getData("text/plain");
                    if (!text) return;
                    ev.preventDefault();
                    ev.stopPropagation();
                    sendLiveInput({ type: "text", text });
                  }
                : undefined
            }
            onKeyDown={inLiveControl ? (ev) => dispatchKey("down", ev) : undefined}
            onKeyUp={inLiveControl ? (ev) => dispatchKey("up", ev) : undefined}
          >
            {inLiveControl ? (
              <RemoteBrowserImeSink
                inputRef={imeInputRef}
                imeGuard={imeGuard}
                inControl={inLiveControl}
                ariaLabel={shownCardTarget(card, t)}
                onInput={sendLiveInput}
                keys="bubble"
              />
            ) : null}
            <img
              src={shownLive.src}
              alt={shownCardTarget(card, t)}
              data-live-frame="true"
              draggable={false}
              className={`size-full select-none object-contain ${isStopped ? "opacity-50 grayscale" : ""}`}
            />
            {agentCursor &&
            liveNow !== null &&
            !isStopped &&
            card.kind === "desktop" &&
            card.threadId &&
            (card.runId || liveFrame?.cursorState || liveFrame?.cursor) ? (
              <AppPictureAgentCursor
                threadId={card.threadId}
                runId={card.runId ?? ""}
                frame={liveFrame}
                allowUnscopedFallback={allowUnscopedCursor && Boolean(card.runId)}
              />
            ) : null}
            {agentCursor &&
            liveNow !== null &&
            !isStopped &&
            card.kind === "browser" &&
            card.threadId ? (
              <BrowserLiveMirrorCursor
                threadId={
                  card.machine && !threadKeyParts(card.threadId)
                    ? threadKey(card.threadId, card.machine)
                    : card.threadId
                }
                tabId={liveTabId ?? null}
                runtimeTabId={card.runtimeTabId ?? null}
                humanInput={inLiveControl}
                fit="fill"
              />
            ) : null}
          </div>
        </FittedScreen>
        {canToggleLiveControl && liveControlToggle ? (
          <div className="pointer-events-none absolute top-2 left-10 z-10 flex items-center gap-1.5">
            {inLiveControl ? (
              <button
                type="button"
                disabled={controlBusy}
                data-live-view-release-control=""
                onClick={(ev) => {
                  ev.stopPropagation();
                  handleReleaseLiveControl();
                }}
                className="pointer-events-auto flex h-6 items-center gap-1 rounded-full border border-border bg-popover px-2.5 text-[length:max(12px,0.75rem)] font-medium text-popover-foreground shadow-sm transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-accent hover:text-foreground disabled:opacity-50"
              >
                {t("previewSessions.liveView.giveBack")}
              </button>
            ) : (
              <button
                type="button"
                disabled={controlBusy}
                data-live-view-take-control=""
                onClick={(ev) => {
                  ev.stopPropagation();
                  handleTakeLiveControl();
                }}
                className="pointer-events-auto flex h-6 items-center gap-1 rounded-full border border-border bg-popover px-2.5 text-[length:max(12px,0.75rem)] font-medium text-popover-foreground shadow-sm transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-accent hover:text-foreground disabled:opacity-50"
              >
                {t("previewSessions.liveView.takeControl")}
              </button>
            )}
          </div>
        ) : null}
        {isPinned && isStopped && (reason === "windowGone" || appClosed) ? (
          <span
            data-app-closed-badge="true"
            className="pointer-events-none absolute top-1.5 right-1.5 rounded-lg border border-border bg-popover px-2 py-0.5 text-muted-foreground text-[length:max(12px,0.75rem)]"
          >
            {t("previewSessions.reason.appClosed")}
          </span>
        ) : stale ? (
          <span
            data-live-frame-stale="true"
            className="pointer-events-none absolute top-1.5 right-1.5 rounded-lg border border-border bg-popover px-2 py-0.5 text-muted-foreground text-[length:max(12px,0.75rem)]"
          >
            {t("previewSessions.notUpdating")}
          </span>
        ) : null}
      </div>
    );
  }

  if (card.kind === "device" && shownDevice) {
    return (
      <div className="relative size-full">
        <FittedScreen aspect={retainedDevice?.aspect ?? 9 / 16}>
          <div className="relative size-full">
            <img
              src={shownDevice.src}
              alt={shownCardTarget(card, t)}
              data-live-frame="true"
              data-device-live-frame="true"
              draggable={false}
              onLoad={(event) => {
                const image = event.currentTarget;
                if (image.naturalWidth > 0 && image.naturalHeight > 0) {
                  setDeviceMemory({ cardId: card.id, aspect: image.naturalWidth / image.naturalHeight });
                }
              }}
              className={`size-full select-none object-contain ${isStopped ? "opacity-50 grayscale" : ""}`}
            />
            {agentCursor && !isStopped && !nextHadPrivate && card.threadId && card.deviceId ? (
              <PhoneLiveMirrorCursor
                threadId={
                  card.machine && !threadKeyParts(card.threadId)
                    ? threadKey(card.threadId, card.machine)
                    : card.threadId
                }
                deviceId={card.deviceId}
                humanInput={card.status === "paused"}
              />
            ) : null}
          </div>
        </FittedScreen>
        {Math.max(deviceClock, Date.now()) - shownDevice.capturedAt > PREVIEW_FRAME_STALE_MS ? (
          <span data-live-frame-stale="true" className="pointer-events-none absolute top-1.5 right-1.5 rounded-lg border border-border bg-popover px-2 py-0.5 text-muted-foreground text-[length:max(12px,0.75rem)]">{t("previewSessions.notUpdating")}</span>
        ) : null}
      </div>
    );
  }

  // Actionable live-capture refusals replace the placeholder with v1's exact explanation.
  if (reason === "windowGone" && isStopped) {
    if (!isPinned && visible && !stopped && !hostStopped && !reportedStopped && !nextHadPrivate && !nextDisconnected && fallbackSrc) {
      return (
        <img
          src={fallbackSrc}
          alt={shownCardTarget(card, t)}
          className="h-full w-full object-contain opacity-50 grayscale"
        />
      );
    }
    return <Placeholder icon="monitor" text={t("previewSessions.reason.appClosed")} dimmed={true} />;
  }

  if (reason !== undefined && reason !== "unsupported" && reason !== "windowUnknown") {
    return <Placeholder icon="monitor" text={isStopped ? undefined : t(reasonTranslationKey(reason))} dimmed={isStopped} />;
  }

  // Once private or disconnected, never fall back to a screen-cell image until a fresh live frame arrives.
  if (visible && !stopped && !unscopedStoppedBrowser && (!isStopped || card.keepLive === true) && !hostStopped && !reportedStopped && !nextHadPrivate && !nextDisconnected && fallbackSrc) {
    return (
      <img
        src={fallbackSrc}
        alt={shownCardTarget(card, t)}
        className={`h-full w-full object-contain ${isStopped ? "opacity-50 grayscale" : ""}`}
      />
    );
  }

  if (reason !== undefined) {
    return <Placeholder icon="monitor" text={isStopped ? undefined : t(reasonTranslationKey(reason))} dimmed={isStopped} />;
  }

  if (nextHadPrivate) {
    return <Placeholder icon="lock" text={t("previewSessions.private")} dimmed={isStopped} />;
  }

  if (isPinned && isStopped && appClosed && card.kind === "desktop") {
    return <Placeholder icon="monitor" text={t("previewSessions.reason.appClosed")} dimmed={true} />;
  }

  const fallbackIcon = card.kind === "browser" ? "globe" : card.kind === "device" ? "smartphone" : "monitor";
  return <Placeholder icon={fallbackIcon} text={isStopped ? undefined : t("previewSessions.noPreview")} dimmed={isStopped} />;
}
