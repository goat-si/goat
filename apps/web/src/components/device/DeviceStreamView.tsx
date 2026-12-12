// Adapted from v1 apps/web/src/components/device/DeviceStreamView.tsx @ 916b5ccc1b2:
// Includes Duo and Android fold controls, tablet models, and visibility reclamation.
import type { DevicePlatform, EnvironmentId } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import * as Option from "effect/Option";
import { AsyncResult, Atom } from "effect/reactivity";
import { useCallback, useEffect, useId, useRef, useState, type ReactNode } from "react";

import { cn } from "~/lib/utils";
import { Button } from "~/components/ui/button";
import { devicePhysicalStopAllStreams, renewDeviceHubAccess, useDeviceHubAccess } from "~/state/device";
import { useWebT } from "~/device/webI18n";
import { resolveDeviceShape } from "~/runtime-overrides/client-runtime/device/shapeProfile.ts";
import { deviceKeyboard, deviceModel } from "./deviceModels";
import { fitDeviceFrame } from "./deviceFrameLayout";
import { DevicePhoneViewport, preloadPhoneViewer } from "./DevicePhoneViewport";
import { DeviceDuoViewport } from "./DeviceDuoViewport";
import { DeviceDuoControls } from "./DeviceDuoControls";
import { DeviceAndroidFoldControls } from "./DeviceAndroidFoldControls";
import { useDocumentVisible } from "./useDocumentVisible";
import { useElementVisible } from "~/components/device/useElementVisible";
import { useEscapeLayer } from "~/cua/useEscapeLayer";
import { DeviceLoadingView } from "./DeviceLoadingView";
import type { DeviceAxElement } from "./deviceHubApi";
import { androidFoldViewAtom, deviceAxElementsAtom } from "./deviceHubAtoms";
import {
  deviceStreamSessionAtom,
  deviceScreenKey,
  type DeviceStreamSession,
  IDLE_DEVICE_STREAM_STATE,
} from "./deviceStreamSession";
import type { DeviceHardwareButton, DeviceScreenSize } from "~/runtime-overrides/client-runtime/device/stream.ts";
import { observeResize } from "~/lib/observeResize";

const NO_SESSION_ATOM = Atom.make<DeviceStreamSession | null>(null).pipe(
  Atom.withLabel("device-stream:none"),
);
const NO_AX_ELEMENTS: ReadonlyArray<DeviceAxElement> = [];
const NO_AX_ATOM = Atom.make(AsyncResult.initial<ReadonlyArray<DeviceAxElement>, never>()).pipe(
  Atom.withLabel("device-ax-elements:none"),
);
const CONTROLS_RAIL_WIDTH = 56;

function screenAspect(platform: DevicePlatform, screen: DeviceScreenSize | null, isTablet: boolean): number {
  if (!screen) return isTablet ? 3 / 4 : platform === "ios" ? 9 / 19.5 : 9 / 20;
  // Android and landscape-native iOS frames arrive already oriented.
  if (platform === "android" || screen.width > screen.height) return screen.width / screen.height;
  const landscape =
    screen.orientation === "landscape_left" || screen.orientation === "landscape_right";
  const w = landscape
    ? Math.max(screen.width, screen.height)
    : Math.min(screen.width, screen.height);
  const h = landscape
    ? Math.min(screen.width, screen.height)
    : Math.max(screen.width, screen.height);
  return w / h;
}

// Portrait-native iOS frames need rotation; landscape-native and Android frames are already oriented.
function screenRotation(platform: DevicePlatform, screen: DeviceScreenSize | null): number {
  if (platform !== "ios" || !screen || screen.width > screen.height) return 0;
  switch (screen.orientation) {
    case "landscape_left":
      return 90;
    case "landscape_right":
      return -90;
    case "portrait_upside_down":
      return 180;
    default:
      return 0;
  }
}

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
  const mountedRef = useRef(true);
  const activeDeviceKeyRef = useRef(`${props.hostId}:${props.deviceId}`);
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
  const streamError = session?.state.streamError;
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
    !secureScreen &&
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
  const mediaStyle: React.CSSProperties = sideways
    ? {
        width: frame.height,
        height: frame.width,
        left: (frame.width - frame.height) / 2,
        top: (frame.height - frame.width) / 2,
        transform: `rotate(${rotation}deg)`,
      }
    : {
        width: frame.width,
        height: frame.height,
        ...(rotation ? { transform: `rotate(${rotation}deg)` } : {}),
      };

  const axResult = useAtomValue(
    props.axOverlay && access && activeVisible
      ? deviceAxElementsAtom({ access, platform: props.platform, deviceId: props.deviceId })
      : NO_AX_ATOM,
  );
  const axElements = Option.getOrElse(AsyncResult.value(axResult), () => NO_AX_ELEMENTS);

  const activePointer = useRef<{ id: number; x: number; y: number } | null>(null);
  const imeInputRef = useRef<HTMLTextAreaElement | null>(null);
  const composingRef = useRef(false);
  // An Escape during a composition drops it: the commit the blur causes must not type into the device.
  const discardCompositionRef = useRef(false);
  const wheelGestureRef = useRef<{
    curX: number;
    curY: number;
    timer: ReturnType<typeof setTimeout> | null;
  } | null>(null);
  const endWheelGesture = () => {
    const gesture = wheelGestureRef.current;
    if (!gesture) return;
    wheelGestureRef.current = null;
    if (gesture.timer !== null) clearTimeout(gesture.timer);
    client?.sendTouch("end", gesture.curX, gesture.curY);
  };
  useEffect(() => {
    if (!client || !inputState.connected) return;
    return () => {
      const pointer = activePointer.current;
      activePointer.current = null;
      if (pointer) client.sendTouch("cancel", pointer.x, pointer.y);
      const gesture = wheelGestureRef.current;
      if (gesture) {
        wheelGestureRef.current = null;
        if (gesture.timer !== null) clearTimeout(gesture.timer);
        client.sendTouch("cancel", gesture.curX, gesture.curY);
      }
    };
  }, [client, inputState.connected]);
  const normalizedPoint = (event: React.PointerEvent<HTMLElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return { x: 0.5, y: 0.5 };
    const x = (event.clientX - rect.left) / rect.width;
    const y = (event.clientY - rect.top) / rect.height;
    return { x: Math.min(1, Math.max(0, x)), y: Math.min(1, Math.max(0, y)) };
  };

  const handleScreenWheel = (event: React.WheelEvent<HTMLElement>) => {
    if (!client || !inputState.connected || activePointer.current !== null) return;
    if (event.ctrlKey || event.metaKey) return;
    const rect = event.currentTarget.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const scaleX = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.width : 1;
    const scaleY = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.height : 1;
    const dx = -(event.deltaX * scaleX) / rect.width;
    const dy = -(event.deltaY * scaleY) / rect.height;
    if (Math.abs(dx) < 0.0005 && Math.abs(dy) < 0.0005) return;
    event.preventDefault();
    const clamp = (value: number, min: number, max: number) => Math.min(max, Math.max(min, value));
    const anchorX = clamp((event.clientX - rect.left) / rect.width, 0.1, 0.9);
    const anchorY = clamp((event.clientY - rect.top) / rect.height, 0.1, 0.9);
    const stepX = clamp(dx, -0.35, 0.35);
    const stepY = clamp(dy, -0.35, 0.35);
    let gesture = wheelGestureRef.current;
    if (
      gesture &&
      (gesture.curX + stepX <= 0.02 ||
        gesture.curX + stepX >= 0.98 ||
        gesture.curY + stepY <= 0.02 ||
        gesture.curY + stepY >= 0.98)
    ) {
      endWheelGesture();
      gesture = null;
    }
    if (!gesture) {
      gesture = { curX: anchorX, curY: anchorY, timer: null };
      wheelGestureRef.current = gesture;
      client.sendTouch("begin", anchorX, anchorY);
    }
    const nextX = clamp(gesture.curX + stepX, 0.02, 0.98);
    const nextY = clamp(gesture.curY + stepY, 0.02, 0.98);
    client.sendTouch("move", nextX, nextY);
    if (gesture.timer !== null) clearTimeout(gesture.timer);
    // A fresh gesture object in the ref, not a mutation: React Compiler cannot compile a write to the ref's value.
    wheelGestureRef.current = { curX: nextX, curY: nextY, timer: setTimeout(endWheelGesture, 120) };
  };

  const isImeKeyEvent = (event: React.KeyboardEvent) =>
    composingRef.current ||
    event.nativeEvent.isComposing ||
    event.nativeEvent.keyCode === 229 ||
    event.key === "Process";

  // Checked before the IME guard (PD-204): while composing, some browsers report Escape as key "Process" with
  // keyCode 229, so the physical key code counts too.
  const isBareEscape = (event: React.KeyboardEvent) =>
    (event.key === "Escape" || event.code === "Escape") &&
    !event.metaKey &&
    !event.ctrlKey &&
    !event.altKey &&
    !event.shiftKey;

  const yieldControlCapture = () => {
    const pointer = activePointer.current;
    activePointer.current = null;
    if (pointer) client?.sendTouch("cancel", pointer.x, pointer.y);
    const gesture = wheelGestureRef.current;
    if (gesture) {
      wheelGestureRef.current = null;
      if (gesture.timer !== null) clearTimeout(gesture.timer);
      client?.sendTouch("cancel", gesture.curX, gesture.curY);
    }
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

  const endPointer = (event: React.PointerEvent<HTMLElement>) => {
    const pointer = activePointer.current;
    if (pointer?.id !== event.pointerId) return;
    activePointer.current = null;
    const { x, y } = normalizedPoint(event);
    client?.sendTouch("end", x, y);
  };

  const cancelPointer = (event: React.PointerEvent<HTMLElement>) => {
    const pointer = activePointer.current;
    if (pointer?.id !== event.pointerId) return;
    activePointer.current = null;
    const { x, y } = event.type === "lostpointercapture" ? pointer : normalizedPoint(event);
    client?.sendTouch("cancel", x, y);
  };

  const phoneUnavailableReason = isDuo && !screen?.supportsHingeAngle
    ? "iPhone Duo 3D requires newer device support. Update GOAT on this machine."
    : phoneUnavailable
    ? "3D is unavailable on this browser"
    : mjpegUrl
      ? "3D requires the H.264 stream"
      : props.axOverlay
        ? "Turn off accessibility frames to use 3D"
        : null;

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
  const flatScreenRadius = showFlatBezel
    ? Math.round(Math.min(frame.width, frame.height) * (profile.id.includes("tablet") ? 0.04 : 0.115))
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
        <DeviceControlsSlot
          renderControls={props.renderControls}
          view={{
            phone: !!showPhone,
            streaming: status === "streaming",
            phoneUnavailableReason,
            foldingControls: props.platform === "android" && access ? (
              <DeviceAndroidFoldControls key={`${props.hostId}:${props.deviceId}`} access={access}
                deviceId={props.deviceId} visible={activeVisible} enabled={status === "streaming"}
                screenWidth={screen?.width} screenHeight={screen?.height}
                deviceKey={deviceScreenKey(props.environmentId, props.hostId, props.deviceId)}
                renewAccess={() => renewDeviceHubAccess(props.environmentId, props.hostId)} />
            ) : showPhone && isDuo && screen?.supportsHingeAngle ? (
              <DeviceDuoControls screen={screen} state={duoControl} enabled={inputState.connected}
                onCommand={(command) => { cancelPhoneInput(); client?.controlDuo(command); }} />
            ) : null,
            keyboard:
              showPhone && keyboardSource
                ? {
                    attached: keyboardAttached,
                    toggle: () => {
                      cancelPhoneInput();
                      if (!keyboardAttached && screen?.orientation !== "landscape_right")
                        client?.setOrientation("landscape_right");
                      setKeyboardAttached(!keyboardAttached);
                    },
                  }
                : null,
            showPhone: () => setPresentation("phone"),
            showFlat: () => setPresentation("flat"),
            handle: client
              ? {
                  pressButton: client.pressButton,
                  rotate: client.rotate,
                  inputConnected: inputState.connected,
                }
              : null,
          }}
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
            ? props.physical
              ? "iOS Device screen"
              : "iOS Simulator screen"
            : props.physical
              ? "Android Device screen"
              : "Android Emulator screen"
        }
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget) return;
          if (isBareEscape(event)) {
            event.preventDefault();
            yieldControlCapture();
            return;
          }
          if (isImeKeyEvent(event)) return;
          if (event.metaKey && !["r", "R"].includes(event.key)) return;
          // Let browser paste chords fire the paste event.
          if (
            (event.ctrlKey && (event.key === "v" || event.key === "V")) ||
            (event.shiftKey && event.key === "Insert")
          ) {
            return;
          }
          event.preventDefault();
          client?.sendKey(event.nativeEvent, "down");
        }}
        onPaste={(event) => {
          if (event.target !== event.currentTarget) return;
          event.preventDefault();
          const text = event.clipboardData.getData("text/plain");
          if (text) client?.sendText(text);
        }}
        onKeyUp={(event) => {
          if (event.target !== event.currentTarget) return;
          if (isBareEscape(event)) return;
          if (isImeKeyEvent(event)) return;
          client?.sendKey(event.nativeEvent, "up");
        }}
      >
        <textarea
          ref={imeInputRef}
          data-device-ime=""
          aria-label="Device text input"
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
          onCompositionEnd={(event) => {
            composingRef.current = false;
            const committed = event.data || event.currentTarget.value;
            event.currentTarget.value = "";
            if (discardCompositionRef.current) {
              discardCompositionRef.current = false;
              return;
            }
            if (committed) client?.sendText(committed);
          }}
          onInput={(event) => {
            const nativeEvent = event.nativeEvent as InputEvent;
            if (composingRef.current || nativeEvent.isComposing) return;
            const value = event.currentTarget.value;
            event.currentTarget.value = "";
            if (discardCompositionRef.current) return;
            if (value) client?.sendText(value);
          }}
          onPaste={(event) => {
            event.preventDefault();
            event.stopPropagation();
            const text = event.clipboardData.getData("text/plain");
            event.currentTarget.value = "";
            if (text) client?.sendText(text);
          }}
          onKeyDown={(event) => {
            if (isBareEscape(event)) {
              event.preventDefault();
              yieldControlCapture();
              return;
            }
            if (isImeKeyEvent(event)) return;
            if (event.metaKey && !["r", "R"].includes(event.key)) return;
            if (
              (event.ctrlKey && (event.key === "v" || event.key === "V")) ||
              (event.shiftKey && event.key === "Insert")
            ) {
              return;
            }
            if (
              event.key.length === 1 &&
              !event.ctrlKey &&
              !event.metaKey &&
              !event.altKey &&
              event.key.charCodeAt(0) > 0x7f
            ) {
              return;
            }
            event.preventDefault();
            client?.sendKey(event.nativeEvent, "down");
          }}
          onKeyUp={(event) => {
            if (isBareEscape(event)) return;
            if (isImeKeyEvent(event)) return;
            client?.sendKey(event.nativeEvent, "up");
          }}
        />
        <div
          data-device-bezel={showFlatBezel ? profile.id : undefined}
          className={cn(
            showFlatBezel &&
              "bg-zinc-900 shadow-2xl ring-1 ring-white/15 dark:bg-zinc-800 dark:ring-white/20",
          )}
          style={
            showFlatBezel
              ? {
                  padding: flatBezelPadding,
                  borderRadius: flatScreenRadius + flatBezelPadding,
                }
              : undefined
          }
        >
        <div
          data-device-screen=""
          data-device-secure={secureScreen ? "" : undefined}
          className={cn(
            "relative select-none",
            showFlatBezel && "overflow-hidden bg-black",
            showPhone && "invisible pointer-events-none",
          )}
          style={{
            width: frame.width,
            height: frame.height,
            ...(showFlatBezel ? { borderRadius: flatScreenRadius } : {}),
          }}
          onPointerDown={(event) => {
            if (event.button !== 0 || !inputState.connected || activePointer.current !== null)
              return;
            endWheelGesture();
            event.currentTarget.setPointerCapture(event.pointerId);
            const ime = imeInputRef.current;
            if (ime) ime.focus({ preventScroll: true });
            else (event.currentTarget.closest('[role="application"]') as HTMLElement | null)?.focus();
            const { x, y } = normalizedPoint(event);
            activePointer.current = { id: event.pointerId, x, y };
            client?.sendTouch("begin", x, y);
          }}
          onWheel={handleScreenWheel}
          onPointerMove={(event) => {
            if (activePointer.current?.id !== event.pointerId) return;
            const { x, y } = normalizedPoint(event);
            activePointer.current = { id: event.pointerId, x, y };
            client?.sendTouch("move", x, y);
          }}
          onPointerUp={endPointer}
          onPointerCancel={cancelPointer}
          onLostPointerCapture={cancelPointer}
        >
          <div
            ref={mountCanvas}
            data-device-media=""
            className={cn("absolute top-0 left-0", mjpegUrl && "hidden", secureScreen && "invisible")}
            style={mediaStyle}
          />
          {activeVisible && access && mjpegUrl && !secureScreen ? (
            <img
              key={mjpegGeneration}
              ref={attachMjpegImage}
              alt=""
              draggable={false}
              className="absolute top-0 left-0 object-contain"
              style={mediaStyle}
            />
          ) : null}
          {axElements.length > 0 ? (
            <div className="pointer-events-none absolute inset-0" aria-hidden>
              {axElements.map((element) => (
                <div
                  key={element.id}
                  className="absolute border border-info/80 bg-info/10"
                  style={{
                    left: `${element.x * 100}%`,
                    top: `${element.y * 100}%`,
                    width: `${element.width * 100}%`,
                    height: `${element.height * 100}%`,
                  }}
                >
                  {element.label ? (
                    <span className="absolute -top-3.5 left-0 max-w-full truncate rounded-sm bg-info px-1 text-3xs leading-3.5 text-white">
                      {element.label}
                    </span>
                  ) : null}
                </div>
              ))}
            </div>
          ) : null}
        </div>
        </div>
        <div className={cn("absolute inset-y-0 left-0 right-0", (!showPhone || !session) && "pointer-events-none", props.renderControls && "right-14")}>
        {session && showPhone && isDuo && model ? (
          <DeviceDuoViewport onFrameListener={session.setFrameListener}
            onControlRejectedListener={session.setControlRejectedListener} model={model}
            hingePreview={duoControl.requested?.control === "angle" ? duoControl.requested.value : null}
            source={session.canvas} client={session.stream} onInputCancel={onInputCancel}
            onResetReady={onResetReady} screen={screen} onUnavailable={session.markPhoneUnavailable} />
        ) : session && showPhone ? (
          <DevicePhoneViewport
            profile={profile}
            model={deviceModel(props.platform, props.deviceName ?? "")}
            accessory={keyboardAttached ? keyboardSource : null}
            source={session.canvas}
            onFrameListener={session.setFrameListener}
            onDirectFrameSink={session.setDirectFrameSink}
            client={session.stream}
            onInputCancel={onInputCancel}
            onResetReady={onResetReady}
            screen={screen}
            foldAngle={foldAngle}
            onUnavailable={session.markPhoneUnavailable}
          />
        ) : null}
        </div>
        {props.allowPhoneView && !props.renderControls && status === "streaming" ? (
          <div className="absolute top-3 left-3 flex gap-1 rounded-lg border border-border/50 bg-background/90 p-1 shadow-sm">
            <Button
              variant={showPhone ? "secondary" : "ghost"}
              size="xs"
              aria-pressed={!!showPhone}
              disabled={!!phoneUnavailableReason}
              title={phoneUnavailableReason ?? "Show 3D phone"}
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
              Flat
            </Button>
          </div>
        ) : null}
        {status === "streaming" && !inputState.connected ? (
          <div className="pointer-events-none absolute inset-x-0 bottom-0 flex justify-center p-2">
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground">
              Input disconnected{inputState.detail ? ` (${inputState.detail})` : ""}, reconnecting…
            </span>
          </div>
        ) : null}
        {inputState.detail === "control_disabled" ? (
          <div className="pointer-events-none absolute inset-x-0 bottom-0 flex justify-center p-2">
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground [html:lang(ko)_&]:break-keep">{t("deviceUi.controlDisabled")}</span>
          </div>
        ) : null}
        {secureScreen ? (
          <div
            data-device-secure-banner=""
            role="status"
            className="pointer-events-none absolute inset-0 flex items-center justify-center p-4"
          >
            <span className="max-w-64 rounded-md bg-background/85 px-2 py-1 text-center text-xs text-muted-foreground">
              {t("deviceUi.secureScreenHidden")}
            </span>
          </div>
        ) : null}
        {retainingCanvasFrame ? (
          // Shown only once the device has been silent for two seconds.
          <div className="pointer-events-none absolute inset-x-0 bottom-0 flex justify-center p-2 transition-opacity delay-2000 duration-0 starting:opacity-0">
            <span className="rounded-md bg-background/85 px-2 py-1 text-xs text-muted-foreground">
              Waiting for device video…
            </span>
          </div>
        ) : null}
        {status !== "streaming" && !retainingCanvasFrame ? (
          <div className="absolute inset-0">
            <DeviceLoadingView
              name={props.deviceName ?? "Device"}
              description={props.deviceDescription ?? ""}
              stage="stream"
              message={status === "error" ? (streamError ? `${t(streamError.code === "sensor_conflict_9022" ? "deviceUi.sensorBusy" : "deviceUi.streamError")} (${streamError.code}: ${streamError.message})` : (detail ?? "Stream failed.")) : (detail?.trim() ? detail : "Connecting video…")}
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
                  {streamError?.code === "sensor_conflict_9022" ? t("deviceUi.resetStream") : "Reconnect"}
                </Button>
              ) : null}
              {resetFailed ? <p role="alert" className="text-xs text-muted-foreground [html:lang(ko)_&]:break-keep">{t("deviceUi.resetStreamFailed")}</p> : null}
            </DeviceLoadingView>
          </div>
        ) : null}
      </div>
    </div>
  );
}

function DeviceControlsSlot(props: {
  renderControls: (view: DeviceViewControls) => ReactNode;
  view: Omit<DeviceViewControls, "resetView">;
  onResetView: () => void;
}) {
  return props.renderControls({ ...props.view, resetView: props.onResetView });
}
