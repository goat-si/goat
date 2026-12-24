import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { presentCanvasRgbaSnapshot, type DeviceFrameSink } from "~/device/frame.ts";
import {
  loadPhoneViewer,
  type createPhoneInteraction,
  type DeviceAccessorySource,
  type DeviceModelSource,
  type DeviceShapeProfile,
  type PhoneViewer,
  type ProjectedScreenRect,
} from "~/features/phone";
import type { DeviceScreenSize, DeviceStreamClient } from "~/device/stream.ts";
import { mountDeviceViewer } from "./mountDeviceViewer";
import "../../i18n/groups/surfaceView.ts";
import { useWebT } from "../../i18n/index.ts";

const sourceCanvasKeys = new WeakMap<HTMLCanvasElement, number>();
let nextSourceCanvasKey = 1;
function canvasKeyForSource(source: HTMLCanvasElement): number {
  let key = sourceCanvasKeys.get(source);
  if (key === undefined) {
    key = nextSourceCanvasKey++;
    sourceCanvasKeys.set(source, key);
  }
  return key;
}
export function preloadPhoneViewer(model: DeviceModelSource | null = null) {
  void loadPhoneViewer().then(({ preloadDeviceModel }) => preloadDeviceModel(model)).catch(() => {});
}

interface DevicePhoneViewportProps {
  readonly profile: DeviceShapeProfile;
  readonly model: DeviceModelSource | null;
  readonly accessory: DeviceAccessorySource | null;
  readonly source: HTMLCanvasElement;
  readonly onFrameListener: (listener: (() => void) | null) => void;
  readonly onDirectFrameSink?: (sink: DeviceFrameSink | null) => void;
  readonly onResetReady: (reset: (() => void) | null) => void;
  readonly onInputCancel: (cancel: (() => void) | null) => void;
  readonly client: DeviceStreamClient;
  readonly screen: DeviceScreenSize | null;
  readonly foldAngle: number | null;
  readonly onScreenRect?: (rect: ProjectedScreenRect | null) => void;
  readonly onUnavailable: () => void;
}

export function DevicePhoneViewport(props: DevicePhoneViewportProps) {
  // Keying by source canvas gives each stream session a fresh WebGL canvas and synchronously
  // bound session callbacks (preventing WEBGL_lose_context reuse or stale-session teardown).
  return <DevicePhoneViewportCanvas key={canvasKeyForSource(props.source)} {...props} />;
}

function DevicePhoneViewportCanvas(props: DevicePhoneViewportProps) {
  const t = useWebT();
  const viewerRef = useRef<PhoneViewer | null>(null);
  const interactionRef = useRef<ReturnType<typeof createPhoneInteraction> | null>(null);
  const screenRef = useRef(props.screen);
  const foldAngleRef = useRef(props.foldAngle);
  const profileRef = useRef(props.profile);
  const modelRef = useRef(props.model);
  const accessoryRef = useRef(props.accessory);
  const { source } = props;
  const clientRef = useRef(props.client);
  const onFrameListenerRef = useRef(props.onFrameListener);
  const onDirectFrameSinkRef = useRef(props.onDirectFrameSink);
  const onInputCancelRef = useRef(props.onInputCancel);
  const onResetReadyRef = useRef(props.onResetReady);
  const onScreenRectRef = useRef(props.onScreenRect);
  const onUnavailableRef = useRef(props.onUnavailable);

  useLayoutEffect(() => {
    clientRef.current = props.client;
    onFrameListenerRef.current = props.onFrameListener;
    onDirectFrameSinkRef.current = props.onDirectFrameSink;
    onInputCancelRef.current = props.onInputCancel;
    onResetReadyRef.current = props.onResetReady;
    onScreenRectRef.current = props.onScreenRect;
    onUnavailableRef.current = props.onUnavailable;
  }, [
    props.client,
    props.onFrameListener,
    props.onDirectFrameSink,
    props.onInputCancel,
    props.onResetReady,
    props.onScreenRect,
    props.onUnavailable,
  ]);

  useEffect(() => {
    foldAngleRef.current = props.foldAngle;
    viewerRef.current?.setFoldAngle(props.foldAngle);
  }, [props.foldAngle]);

  useEffect(() => {
    screenRef.current = props.screen;
    profileRef.current = props.profile;
    modelRef.current = props.model;
    accessoryRef.current = props.accessory;
    interactionRef.current?.cancel();
    viewerRef.current?.setModel(props.model);
    viewerRef.current?.setAccessory(props.accessory);
    viewerRef.current?.setScreen(props.screen, props.profile);
  }, [props.screen, props.profile, props.model, props.accessory]);

  // The 3D viewer lives as long as its canvas; later prop changes are pushed into it above.
  const mountViewer = useCallback(
    (canvas: HTMLCanvasElement | null) => {
      const host = canvas?.parentElement;
      if (!canvas || !host) return;
      const unmount = mountDeviceViewer(canvas, host, {
        load: () =>
          loadPhoneViewer().then(
            ({ createPhoneViewer }) =>
              () =>
                createPhoneViewer({
                  canvas,
                  source,
                  onUnavailable: () => onUnavailableRef.current(),
                  onScreenRect: (rect) => onScreenRectRef.current?.(rect),
                  onModelError: (cause) => console.warn("Device 3D asset could not load", cause),
                  profile: profileRef.current,
                  model: modelRef.current,
                  accessory: accessoryRef.current,
                  foldAngle: foldAngleRef.current,
                  presentRgbaSnapshot: presentCanvasRgbaSnapshot,
                }),
          ),
        touch: (phase, point) => clientRef.current.sendTouch(phase, point.x, point.y),
        viewerRef,
        interactionRef,
        onInputCancel: (cancel) => onInputCancelRef.current(cancel),
        onResetReady: (reset) => onResetReadyRef.current(reset),
        onFrameListener: (listener) => onFrameListenerRef.current(listener),
        onDirectFrameSink: (sink) => onDirectFrameSinkRef.current?.(sink),
        onUnavailable: () => onUnavailableRef.current(),
        ready: ({ viewer }) => {
          viewer.setScreen(screenRef.current);
          return {
            frame: viewer.frameUpdated,
            directFrame: { present: viewer.presentFrame },
          };
        },
      });
      return () => {
        onScreenRectRef.current?.(null);
        unmount();
      };
    },
    [source],
  );

  const point = (event: React.PointerEvent<HTMLCanvasElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    return {
      x: (event.clientX - rect.left) / rect.width,
      y: (event.clientY - rect.top) / rect.height,
    };
  };
  return (
    <div className="absolute inset-0">
      <div className="absolute inset-0">
        <div
          aria-hidden
          className="pointer-events-none absolute bottom-[6%] left-1/2 h-5 w-2/5 -translate-x-1/2 rounded-full bg-foreground/10 blur-xl"
        />
        <canvas
          ref={mountViewer}
          aria-label={t("surfaceView.phoneViewport")}
          className="size-full touch-none"
          onPointerDown={(event) => {
            if (event.button !== 0) return;
            if (!interactionRef.current?.begin(event.pointerId, point(event), event.altKey)) return;
            event.preventDefault();
            event.currentTarget.setPointerCapture(event.pointerId);
            (event.currentTarget.closest('[role="application"]') as HTMLElement | null)?.focus();
          }}
          onPointerMove={(event) => interactionRef.current?.move(event.pointerId, point(event))}
          onPointerUp={(event) => {
            interactionRef.current?.move(event.pointerId, point(event));
            interactionRef.current?.end(event.pointerId);
          }}
          onPointerCancel={(event) => interactionRef.current?.cancel(event.pointerId)}
          onLostPointerCapture={(event) => interactionRef.current?.cancel(event.pointerId)}
        />
      </div>
    </div>
  );
}
