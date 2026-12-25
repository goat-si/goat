// Adapted from v1 apps/web/src/components/device/DeviceStreamView.tsx @ 916b5ccc1b2:
// Includes Duo and Android fold controls, tablet models, and visibility reclamation.
import type { DevicePlatform, EnvironmentId } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";

import { cn } from "~/lib/utils";
import { Button } from "~/components/ui/button";
import { devicePhysicalStopAllStreams, useDeviceHubAccess } from "~/state/device";
import { useWebT } from "~/device/webI18n";
import { resolveDeviceShape } from "~/features/phone";
import { deviceKeyboard, deviceModel } from "./deviceModels";
import { fitDeviceFrame } from "./deviceFrameLayout";
import {
  resolveDeviceMediaStyle,
  resolvePhoneUnavailableReason,
  screenAspect,
  screenRotation,
} from "~/device/deviceStreamLayout";
import {
  cancelWheelGesture,
  dispatchScreenPointerDown,
  dispatchScreenPointerFinish,
  dispatchScreenPointerMove,
  dispatchScreenWheel,
  handleHostSurfaceKeyDown,
  handleHostSurfaceKeyUp,
  handleImeCompositionEnd,
  handleImeInput,
  handleImeKeyDown,
  handleImePaste,
  isBareEscape,
  isImeKeyEvent,
  nextMjpegNaturalSize,
  nextPhoneScreenRectState,
  type ActivePointerState,
  type KeyedScreenRect,
  type MjpegNaturalSize,
  type WheelGestureState,
} from "~/device/deviceStreamInput";
import {
  DeviceStreamControlsAdapter,
  DeviceStreamFlatSurface,
  DeviceStreamPhoneStage,
} from "~/device/DeviceStreamStage";
import { preloadPhoneViewer } from "./DevicePhoneViewport";
import { useDocumentVisible } from "./useDocumentVisible";
import { useElementVisible } from "~/components/device/useElementVisible";
import { useEscapeLayer } from "~/cua/useEscapeLayer";
import { DeviceCurtainView } from "~/device/DeviceCurtainView";
import { DeviceLoadingView } from "./DeviceLoadingView";
import type { DeviceAxElement } from "./deviceHubApi";
import { androidFoldViewAtom, deviceAxElementsAtom } from "./deviceHubAtoms";
import {
  deviceStreamSessionAtom,
  deviceScreenKey,
  type DeviceStreamSession,
  IDLE_DEVICE_STREAM_STATE,
} from "./deviceStreamSession";
import type { DeviceHardwareButton, DeviceScreenSize } from "~/device/stream.ts";
import { observeResize } from "~/lib/observeResize";
import "../../i18n/groups/surfaceView.ts";

const NO_SESSION_ATOM = Atom.make<DeviceStreamSession | null>(null).pipe(
  Atom.withLabel("device-stream:none"),
);
const NO_AX_ELEMENTS: ReadonlyArray<DeviceAxElement> = [];
const NO_AX_ATOM = Atom.make(AsyncResult.initial<ReadonlyArray<DeviceAxElement>, never>()).pipe(
  Atom.withLabel("device-ax-elements:none"),
);
const CONTROLS_RAIL_WIDTH = 56;

export interface DeviceViewControls {
  readonly phone: boolean;
  readonly streaming: boolean;
  readonly phoneUnavailableReason: string | null;
  readonly showPhone: () => void;
  readonly showFlat: () => void;
  readonly resetView: () => void;
  readonly foldingControls?: ReactNode;
  readonly keyboard: { readonly attached: boolean; readonly toggle: () => void } | null;
  readonly handle: DeviceStreamHandle | null;
}

export interface DeviceStreamHandle {
  readonly pressButton: (button: DeviceHardwareButton) => void;
  readonly rotate: () => void;
  readonly inputConnected: boolean;
}

export type DeviceStreamViewProps = {
  readonly environmentId: EnvironmentId;
  /** Thread store key for live agent cursor mirroring (`phone:<deviceId>`). */
  readonly threadId?: string | undefined;
  /** True while human control/pause dims the agent cursor overlay. */
  readonly humanInput?: boolean | undefined;
  readonly platform: DevicePlatform;
  readonly deviceId: string;
  readonly deviceName?: string;
  readonly deviceDescription?: string;
  readonly physical?: boolean;
  readonly visible: boolean;
  readonly hostId: string;
  readonly allowPhoneView?: boolean;
  readonly renderControls?: (view: DeviceViewControls) => ReactNode;
  readonly axOverlay?: boolean;
  /** Lets a parent read this view's own stream state, such as its screen size. */
  readonly viewId?: string;
  /** Called when pressing Escape yields/releases live device control capture (`PD-204`). */
  readonly onYieldControl?: () => void;
  /** False where an outer surface owns Escape on this view: Stage Mode stops the agent with it (Part 15 P15-4). */
  readonly escapeLayer?: boolean;
};

export function DeviceStreamView(props: DeviceStreamViewProps) {
  const t = useWebT();
  const [resettingStream, setResettingStream] = useState(false);
  const [resetFailed, setResetFailed] = useState(false);
  const [mjpegNatural, setMjpegNatural] = useState<MjpegNaturalSize | null>(null);
  const [phoneScreenRectState, setPhoneScreenRectState] = useState<KeyedScreenRect | null>(null);
  const mountedRef = useRef(true);
  const currentDeviceKey = `${props.hostId}:${props.deviceId}`;
  const activeDeviceKeyRef = useRef(currentDeviceKey);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  useEffect(() => {
    activeDeviceKeyRef.current = `${props.hostId}:${props.deviceId}`;
    setResetFailed(false);
    setResettingStream(false);
  }, [props.hostId, props.deviceId]);
  const model = deviceModel(props.platform, props.deviceName ?? "");
  const isDuo = model?.id === "iphone-duo";
  const [presentation, setPresentation] = useState<"phone" | "flat">(() => props.allowPhoneView ? "phone" : "flat");
  const [keyboardAttached, setKeyboardAttached] = useState(false);
  const cancelPhoneInputRef = useRef<(() => void) | null>(null);
  const cancelPhoneInput = () => cancelPhoneInputRef.current?.();
  const resetViewRef = useRef<(() => void) | null>(null);
  const onResetReady = useCallback((reset: (() => void) | null) => {
    resetViewRef.current = reset;
  }, []);
  const onInputCancel = useCallback((cancel: (() => void) | null) => {
    cancelPhoneInputRef.current = cancel;
  }, []);
  const access = useDeviceHubAccess(props.environmentId, props.hostId);
  const documentVisible = useDocumentVisible();
  // A preview in a collapsed or covered panel stops streaming (0 fps) until it is on screen again.
  const [elementVisible, observeVisibility] = useElementVisible();
  const activeVisible = props.visible && documentVisible && elementVisible;
  const ownViewId = useId();
  const viewId = props.viewId ?? ownViewId;
  const session = useAtomValue(
    access && activeVisible
      ? deviceStreamSessionAtom({
          environmentId: props.environmentId,
          hostId: props.hostId,
          platform: props.platform,
          deviceId: props.deviceId,
          ...(props.physical ? { physical: true } : {}),
          access,
          viewId,
        })
      : NO_SESSION_ATOM,
  );
  const client = session?.stream ?? null;
  const canvas = session?.canvas ?? null;
  const { status, detail, hasFrame, screen, mjpegUrl, mjpegGeneration, duoControl } =
    session?.state ?? IDLE_DEVICE_STREAM_STATE;
  const inputState = session?.state.input ?? IDLE_DEVICE_STREAM_STATE.input;
  // M13: the session cleared the canvas when the refusal arrived; the view hides every picture of it meanwhile.
  const secureScreen = session?.state.secureScreen === true;
  const snapshotFallback = session?.state.snapshotFallback === true;
  const streamError = session?.state.streamError;
  const curtain = session?.state.curtain ?? null;
  const phoneUnavailable = session?.state.phoneUnavailable ?? false;
  const foldAngle = useAtomValue(androidFoldViewAtom(deviceScreenKey(props.environmentId, props.hostId, props.deviceId))).angle;
  const attachMjpegImage = useCallback(
    (image: HTMLImageElement | null) => {
      if (!client || !image) return;
      client.setMjpegImage(image);
      return () => client.setMjpegImage(null);
    },
    [client],
  );
  const mountCanvas = useCallback(
    (node: HTMLDivElement | null) => {
      if (!node || !canvas) return;
      node.append(canvas);
      return () => canvas.remove();
    },
    [canvas],
  );

  useEffect(() => {
    if (props.allowPhoneView && activeVisible && presentation === "phone" && !isDuo)
      preloadPhoneViewer(deviceModel(props.platform, props.deviceName ?? ""));
  }, [props.allowPhoneView, activeVisible, props.platform, props.deviceName, presentation, isDuo]);

  const fallbackProfile = resolveDeviceShape({
    platform: props.platform,
    name: props.deviceName ?? "",
    portraitAspect: 9 / 19.5,
  });
  const aspect = screenAspect(props.platform, screen, fallbackProfile.id === "ios-tablet");

  const retainingFrame =
    status === "connecting" && hasFrame && inputState.connected && screen !== null;
  // MJPEG draws into an <img> that goes blank while it reconnects, so only a canvas is kept.
  const retainingCanvasFrame = retainingFrame && !mjpegUrl;
  const showPhone =
    props.allowPhoneView &&
    (status === "streaming" || retainingFrame) &&
    activeVisible &&
    presentation === "phone" &&
    !phoneUnavailable &&
    !mjpegUrl &&
    !props.axOverlay &&
    (!isDuo || screen?.supportsHingeAngle === true);
  const controlsInset = props.renderControls && !showPhone ? CONTROLS_RAIL_WIDTH : 0;

  // Fit the frame in both dimensions; pinned CSS height plus a width clamp distorts aspect-ratio.
  const [host, setHost] = useState({ width: 0, height: 0 });
  const hostContainerRef = useRef<HTMLDivElement | null>(null);
  const hostRef = useCallback((element: HTMLDivElement | null) => {
    hostContainerRef.current = element;
    if (!element) return;
    const update = () => {
      const rect = element.getBoundingClientRect();
      setHost((current) =>
        current.width === rect.width && current.height === rect.height
          ? current
          : { width: rect.width, height: rect.height },
      );
    };
    update();
    const stopResize = observeResize(element, update);
    const stopVisibility = observeVisibility(element);
    return () => {
      stopResize();
      stopVisibility();
    };
  }, [observeVisibility]);
  const frame = fitDeviceFrame(aspect, host.width, host.height, controlsInset, props.allowPhoneView ? 16 : 0);

  const rotation = screenRotation(props.platform, screen);
  const sideways = rotation === 90 || rotation === -90;
  const mediaStyle = resolveDeviceMediaStyle(frame, rotation);
  const mjpegFrame =
    mjpegUrl && mjpegNatural && mjpegNatural.url === mjpegUrl
      ? sideways
        ? { width: mjpegNatural.height, height: mjpegNatural.width }
        : { width: mjpegNatural.width, height: mjpegNatural.height }
      : null;
  const phoneScreenRect =
    phoneScreenRectState && phoneScreenRectState.key === currentDeviceKey
      ? phoneScreenRectState.rect
      : null;
  const showAgentCursorOverlay =
    Boolean(props.threadId) &&
    activeVisible &&
    !secureScreen &&
    (status === "streaming" || retainingCanvasFrame);

  const axResult = useAtomValue(
    props.axOverlay && access && activeVisible
      ? deviceAxElementsAtom({ access, platform: props.platform, deviceId: props.deviceId })
      : NO_AX_ATOM,
  );
  const axElements = Option.getOrElse(AsyncResult.value(axResult), () => NO_AX_ELEMENTS);

  const activePointer = useRef<ActivePointerState | null>(null);
  const imeInputRef = useRef<HTMLTextAreaElement | null>(null);
  const composingRef = useRef(false);
  // An Escape during a composition drops it: the commit the blur causes must not type into the device.
  const discardCompositionRef = useRef(false);
  const wheelGestureRef = useRef<WheelGestureState | null>(null);
  useEffect(() => {
    if (!client || !inputState.connected) return;
    return () => {
      const pointer = activePointer.current;
      activePointer.current = null;
      if (pointer) client.sendTouch("cancel", pointer.x, pointer.y);
      cancelWheelGesture(wheelGestureRef, client, "cancel");
    };
  }, [client, inputState.connected]);

  const yieldControlCapture = () => {
    const pointer = activePointer.current;
    activePointer.current = null;
    if (pointer) client?.sendTouch("cancel", pointer.x, pointer.y);
    cancelWheelGesture(wheelGestureRef, client, "cancel");
    cancelPhoneInput();
    if (composingRef.current) discardCompositionRef.current = true;
    composingRef.current = false;
    if (imeInputRef.current) imeInputRef.current.value = "";
    imeInputRef.current?.blur();
    hostContainerRef.current?.blur();
    props.onYieldControl?.();
  };

  // Escape on the focused preview (or its IME field, even mid-composition) belongs to this layer of
  // the Escape coordinator: it yields keyboard capture and goes no further, so the same key never
  // also closes the panel or stops the turn behind the preview.
  useEscapeLayer({
    tier: "liveDeviceControl",
    enabled: props.escapeLayer !== false,
    duringComposition: true,
    claims: (event) =>
      (event.target === hostContainerRef.current || event.target === imeInputRef.current) &&
      !event.metaKey &&
      !event.ctrlKey &&
      !event.altKey &&
      !event.shiftKey,
    onEscape: () => yieldControlCapture(),
  });

  const phoneUnavailableReason = resolvePhoneUnavailableReason({
    isDuo,
    supportsHingeAngle: screen?.supportsHingeAngle,
    phoneUnavailable,
    mjpegUrl,
    axOverlay: Boolean(props.axOverlay),
  }, t);

  const keyboardSource = deviceKeyboard(props.platform, props.deviceName ?? "");
  const resetView = () => {
    const orientation = keyboardAttached ? "landscape_right" : "portrait";
    if (!isDuo && screen?.orientation !== orientation) client?.setOrientation(orientation);
    resetViewRef.current?.();
  };
  const profile = resolveDeviceShape({
    platform: props.platform,
    name: props.deviceName ?? "",
    portraitAspect: Math.min(aspect, 1 / aspect),
  });
  const showFlatBezel = props.allowPhoneView && !showPhone && frame.width > 0 && frame.height > 0;
  const screenRadiusRatio = profile.id.includes("tablet") ? 0.04 : 0.115;
  const flatScreenRadius = showFlatBezel
    ? Math.round(Math.min(frame.width, frame.height) * screenRadiusRatio)
    : 0;
  const phoneCursorRadius = phoneScreenRect
    ? Math.round(Math.min(phoneScreenRect.width, phoneScreenRect.height) * screenRadiusRatio)
    : 0;
  const flatBezelPadding = showFlatBezel ? 6 : 0;

  return (
    <div
      data-glass-layer={props.allowPhoneView ? true : undefined}
      className={cn(
        "relative flex size-full min-h-0 min-w-0",
        props.allowPhoneView ? "bg-background" : "bg-black/90",
      )}
    >
      {props.renderControls ? (
        <DeviceStreamControlsAdapter
          renderControls={props.renderControls}
          environmentId={props.environmentId}
          hostId={props.hostId}
          deviceId={props.deviceId}
          platform={props.platform}
          access={access}
          activeVisible={activeVisible}
          status={status}
          screen={screen}
          showPhone={Boolean(showPhone)}
          isDuo={isDuo}
          duoControl={duoControl}
          inputConnected={inputState.connected}
          phoneUnavailableReason={phoneUnavailableReason}
          keyboardSource={keyboardSource}
          keyboardAttached={keyboardAttached}
          client={client}
          onCancelPhoneInput={cancelPhoneInput}
          onToggleKeyboard={() => {
            cancelPhoneInput();
            if (!keyboardAttached && screen?.orientation !== "landscape_right")
              client?.setOrientation("landscape_right");
            setKeyboardAttached(!keyboardAttached);
          }}
          onShowPhone={() => setPresentation("phone")}
          onShowFlat={() => setPresentation("flat")}
          onResetView={resetView}
        />
      ) : null}
      <div
        ref={hostRef}
        className={cn(
          "relative flex min-h-0 min-w-0 flex-1 items-center justify-center overflow-hidden outline-none",
          // Overlay the stream; focus (including pointer-driven focus) marks keyboard capture.
          "after:pointer-events-none after:absolute after:inset-0 after:z-10 focus-within:after:ring-2 focus-within:after:ring-inset focus-within:after:ring-ring",
          controlsInset && "pr-14",
        )}
        tabIndex={0}
        role="application"
        aria-label={
          props.platform === "ios"
            ? props.physical ? t("surfaceView.screenIosDevice") : t("surfaceView.screenIosSimulator")
            : props.physical ? t("surfaceView.screenAndroidDevice") : t("surfaceView.screenAndroidEmulator")
        }
        onKeyDown={(event) => handleHostSurfaceKeyDown(event, composingRef.current, client, yieldControlCapture)}
        onPaste={(event) => {
          if (event.target !== event.currentTarget) return;
          event.preventDefault();
          const text = event.clipboardData.getData("text/plain");
          if (text) client?.sendText(text);
        }}
        onKeyUp={(event) => handleHostSurfaceKeyUp(event, composingRef.current, client)}
      >
        <textarea
          ref={imeInputRef}
          data-device-ime=""
          aria-label={t("surfaceView.deviceTextInput")}
          tabIndex={-1}
          autoCapitalize="off"
          autoCorrect="off"
          autoComplete="off"
          spellCheck={false}
          className="pointer-events-none absolute top-0 left-0 size-px opacity-0"
          onCompositionStart={() => {
            composingRef.current = true;
            discardCompositionRef.current = false;
          }}
          onCompositionEnd={(event) => handleImeCompositionEnd(event, composingRef, discardCompositionRef, client)}
          onInput={(event) => handleImeInput(event, composingRef, discardCompositionRef, client)}
          onPaste={(event) => handleImePaste(event, client)}
          onKeyDown={(event) => handleImeKeyDown(event, composingRef.current, client, yieldControlCapture)}
          onKeyUp={(event) => {
            if (isBareEscape(event) || isImeKeyEvent(event, composingRef.current)) return;
            client?.sendKey(event.nativeEvent, "up");
          }}
        />
        <DeviceStreamFlatSurface
          showFlatBezel={Boolean(showFlatBezel)}
          profileId={profile.id}
          flatBezelPadding={flatBezelPadding}
          flatScreenRadius={flatScreenRadius}
          showPhone={Boolean(showPhone)}
          secureScreen={secureScreen}
          frame={frame}
          mediaStyle={mediaStyle}
          mountCanvas={mountCanvas}
          activeVisible={activeVisible}
          hasAccess={Boolean(access)}
          mjpegUrl={mjpegUrl}
          mjpegGeneration={mjpegGeneration}
          attachMjpegImage={attachMjpegImage}
          onMjpegNaturalSize={(url, width, height) =>
            setMjpegNatural((current) => nextMjpegNaturalSize(current, url, width, height))
          }
          axElements={axElements}
          showAgentCursorOverlay={showAgentCursorOverlay}
          threadId={props.threadId}
          deviceId={props.deviceId}
          humanInput={props.humanInput}
          mjpegFrame={mjpegFrame}
          onPointerDown={(event) =>
            dispatchScreenPointerDown(event, client, inputState.connected, activePointer, wheelGestureRef, imeInputRef)
          }
          onWheel={(event) =>
            dispatchScreenWheel(event, client, inputState.connected, activePointer, wheelGestureRef)
          }
          onPointerMove={(event) => dispatchScreenPointerMove(event, client, activePointer)}
          onPointerUp={(event) => dispatchScreenPointerFinish(event, client, activePointer, "end")}
          onPointerCancel={(event) => dispatchScreenPointerFinish(event, client, activePointer, "cancel")}
          onLostPointerCapture={(event) => dispatchScreenPointerFinish(event, client, activePointer, "cancel")}
        />
        <DeviceStreamPhoneStage
          session={session}
          showPhone={Boolean(showPhone)}
          hasCustomControls={Boolean(props.renderControls)}
          isDuo={isDuo}
          model={model}
          deviceId={props.deviceId}
          profile={profile}
          accessory={keyboardAttached ? keyboardSource : null}
          screen={screen}
          foldAngle={foldAngle}
          hingePreview={duoControl.requested?.control === "angle" ? duoControl.requested.value : null}
          onInputCancel={onInputCancel}
          onResetReady={onResetReady}
          onScreenRect={(rect) =>
            setPhoneScreenRectState((current) => nextPhoneScreenRectState(current, currentDeviceKey, rect))
          }
          showAgentCursorOverlay={showAgentCursorOverlay}
          threadId={props.threadId}
          humanInput={props.humanInput}
          phoneScreenRect={phoneScreenRect}
          phoneCursorRadius={phoneCursorRadius}
        />
        {props.allowPhoneView && !props.renderControls && status === "streaming" ? (
          <div className="absolute top-3 left-3 z-40 flex gap-1 rounded-lg border border-border/50 bg-background/90 p-1 shadow-sm">
            <Button
              variant={showPhone ? "secondary" : "ghost"}
              size="xs"
              aria-pressed={!!showPhone}
              disabled={!!phoneUnavailableReason}
              title={phoneUnavailableReason ?? t("surfaceView.show3dPhone")}
              onClick={() => setPresentation("phone")}
            >
              3D
            </Button>
            <Button
              variant={!showPhone ? "secondary" : "ghost"}
              size="xs"
              aria-pressed={!showPhone}
              onClick={() => setPresentation("flat")}
            >
              {t("surfaceView.flat")}
            </Button>
          </div>
        ) : null}
        {status === "streaming" && !inputState.connected ? (
          <div className="pointer-events-none absolute inset-x-0 bottom-0 z-40 flex justify-center p-2">
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground">
              {inputState.detail
                ? t("surfaceView.inputReconnectingDetail", { detail: inputState.detail })
                : t("surfaceView.inputReconnecting")}
            </span>
          </div>
        ) : null}
        {inputState.detail === "control_disabled" ? (
          <div className="pointer-events-none absolute inset-x-0 bottom-0 z-40 flex justify-center p-2">
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground [&:lang(ko)]:break-keep">{t("deviceUi.controlDisabled")}</span>
          </div>
        ) : null}
        {snapshotFallback && status === "streaming" && !secureScreen ? (
          <div
            data-device-snapshot-fallback=""
            role="status"
            className="pointer-events-none absolute right-0 top-0 z-40 p-2"
          >
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground">
              {t("deviceUi.snapshotMode")}
              {session?.retryLiveVideo ? (
                <Button
                  size="xs"
                  variant="ghost"
                  className="pointer-events-auto ms-1 text-xs"
                  onClick={session.retryLiveVideo}
                >
                  {t("deviceUi.tryLiveVideo")}
                </Button>
              ) : null}
            </span>
          </div>
        ) : null}
        {secureScreen ? (
          <div
            data-device-secure-banner=""
            role="status"
            className="pointer-events-none absolute right-0 top-0 z-40 p-2"
          >
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground">
              {t("deviceUi.secureScreenStatus")}
            </span>
          </div>
        ) : null}
        {retainingCanvasFrame ? (
          // Shown only once the device has been silent for two seconds.
          <div className="pointer-events-none absolute inset-x-0 bottom-0 z-40 flex justify-center p-2 transition-opacity delay-2000 duration-0 starting:opacity-0">
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground">
              {t("surfaceView.waitingVideo")}
            </span>
          </div>
        ) : null}
        {status !== "streaming" && !retainingCanvasFrame ? (
          <div className="absolute inset-0 z-40">
            {curtain ? <DeviceCurtainView curtain={curtain} /> : <DeviceLoadingView
              name={props.deviceName ?? t("previewSessions.deviceTarget")}
              description={props.deviceDescription ?? ""}
              stage="stream"
              message={status === "error" ? (streamError ? `${t(streamError.code === "sensor_conflict_9022" ? "deviceUi.sensorBusy" : "deviceUi.streamError")} (${streamError.code}: ${streamError.message})` : (detail ?? t("surfaceView.streamFailed"))) : (detail?.trim() ? detail : t("surfaceView.connectingVideo"))}
              error={status === "error"}
            >
              {status === "error" ? (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={resettingStream}
                  onClick={() => {
                    if (streamError?.code !== "sensor_conflict_9022") { session?.reconnect(); return; }
                    const targetKey = `${props.hostId}:${props.deviceId}`;
                    const targetSession = session;
                    setResettingStream(true); setResetFailed(false);
                    void devicePhysicalStopAllStreams({udid: props.deviceId}, props.environmentId)
                      .then(() => {
                        if (mountedRef.current && activeDeviceKeyRef.current === targetKey) {
                          targetSession?.reconnect();
                        }
                      })
                      .catch(() => {
                        if (mountedRef.current && activeDeviceKeyRef.current === targetKey) {
                          setResetFailed(true);
                        }
                      })
                      .finally(() => {
                        if (mountedRef.current && activeDeviceKeyRef.current === targetKey) {
                          setResettingStream(false);
                        }
                      });
                  }}
                >
                  {streamError?.code === "sensor_conflict_9022" ? t("deviceUi.resetStream") : t("surfaceView.reconnect")}
                </Button>
              ) : null}
              {resetFailed ? <p role="alert" className="text-xs text-muted-foreground [&:lang(ko)]:break-keep">{t("deviceUi.resetStreamFailed")}</p> : null}
            </DeviceLoadingView>}
          </div>
        ) : null}
      </div>
    </div>
  );
}
