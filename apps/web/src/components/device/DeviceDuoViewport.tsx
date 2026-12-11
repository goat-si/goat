import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import type { DuoViewer } from "~/runtime-overrides/client-runtime/device/duoViewer.ts";
import type { DeviceModelSource } from "~/runtime-overrides/client-runtime/device/model.ts";
import type { createPhoneInteraction } from "~/runtime-overrides/client-runtime/device/phoneInteraction.ts";
import { createCanvasFrameSink } from "~/runtime-overrides/client-runtime/device/frame.ts";
import type { DeviceScreenSize, DeviceStreamClient } from "~/runtime-overrides/client-runtime/device/stream.ts";
import { createDuoPinch } from "@goat2/client-runtime/device/duo-control";
import { mountDeviceViewer } from "./mountDeviceViewer";

const loadDuoViewer = () => import("~/runtime-overrides/client-runtime/device/duoViewer.ts");
const duoSourceCanvasKeys = new WeakMap<HTMLCanvasElement, number>();
let nextDuoSourceCanvasKey = 1;
function duoCanvasKeyForSource(source: HTMLCanvasElement): number {
  let key = duoSourceCanvasKeys.get(source);
  if (key === undefined) {
    key = nextDuoSourceCanvasKey++;
    duoSourceCanvasKeys.set(source, key);
  }
  return key;
}

interface DeviceDuoViewportProps {
  readonly model: DeviceModelSource;
  readonly source: HTMLCanvasElement;
  readonly onFrameListener: (listener: (() => void) | null) => void;
  readonly onResetReady: (reset: (() => void) | null) => void;
  readonly onInputCancel: (cancel: (() => void) | null) => void;
  readonly client: DeviceStreamClient;
  readonly screen: DeviceScreenSize | null;
  readonly hingePreview: number | null;
  readonly onControlRejectedListener: (listener: (() => void) | null) => void;
  readonly onUnavailable: () => void;
}

export function DeviceDuoViewport(props: DeviceDuoViewportProps) {
  return <DeviceDuoViewportCanvas key={duoCanvasKeyForSource(props.source)} {...props} />;
}

function DeviceDuoViewportCanvas(props: DeviceDuoViewportProps) {
  const viewerRef = useRef<
    (DuoViewer & { readonly sources: Record<1 | 3, HTMLCanvasElement> }) | null
  >(null);
  const interactionRef = useRef<ReturnType<typeof createPhoneInteraction> | null>(null);
  const pinchRef = useRef<ReturnType<typeof createDuoPinch> | null>(null);
  const screenRef = useRef(props.screen);
  const modelRef = useRef(props.model);
  const previewRef = useRef(props.hingePreview);
  const { source } = props;
  const clientRef = useRef(props.client);
  const onInputCancelRef = useRef(props.onInputCancel);
  const onControlRejectedListenerRef = useRef(props.onControlRejectedListener);
  const onResetReadyRef = useRef(props.onResetReady);
  const onUnavailableRef = useRef(props.onUnavailable);
  const onFrameListenerRef = useRef(props.onFrameListener);

  useLayoutEffect(() => {
    clientRef.current = props.client;
    onInputCancelRef.current = props.onInputCancel;
    onControlRejectedListenerRef.current = props.onControlRejectedListener;
    onResetReadyRef.current = props.onResetReady;
    onUnavailableRef.current = props.onUnavailable;
    onFrameListenerRef.current = props.onFrameListener;
  }, [
    props.client,
    props.onInputCancel,
    props.onControlRejectedListener,
    props.onResetReady,
    props.onUnavailable,
    props.onFrameListener,
  ]);

  useEffect(() => {
    screenRef.current = props.screen;
    modelRef.current = props.model;
    interactionRef.current?.end();
    viewerRef.current?.setScreen(props.screen);
  }, [props.screen, props.model]);

  useEffect(() => {
    previewRef.current = props.hingePreview;
    if (!pinchRef.current?.active) viewerRef.current?.setHingePreview(props.hingePreview);
  }, [props.hingePreview]);

  // The 3D viewer lives as long as its canvas; later prop changes are pushed into it above.
  const mountViewer = useCallback(
    (canvas: HTMLCanvasElement | null) => {
      const host = canvas?.parentElement;
      if (!canvas || !host) return;
      return mountDeviceViewer(canvas, host, {
        load: () =>
          loadDuoViewer().then(({ createDuoViewer }) => () => {
            const sources = {
              1: document.createElement("canvas"),
              3: document.createElement("canvas"),
            };
            const viewer = createDuoViewer({
              canvas,
              sources,
              onUnavailable: () => onUnavailableRef.current(),
              onPanelRequested: (panel) =>
                clientRef.current.controlDuo({
                  control: "physical",
                  value: panel === 1 ? "facedown" : "faceup",
                }),
              onOrientationRequested: (value) =>
                clientRef.current.controlDuo({ control: "orientation", value }),
              onModelError: (cause) => console.warn("Device 3D asset could not load", cause),
              model: modelRef.current,
            });
            return { ...viewer, sources };
          }),
        touch: (phase, point) =>
          clientRef.current.sendRawTouch(phase === "cancel" ? "end" : phase, point.x, point.y),
        viewerRef,
        interactionRef,
        onInputCancel: (cancel) => onInputCancelRef.current(cancel),
        onResetReady: (reset) => onResetReadyRef.current(reset),
        onFrameListener: (listener) => onFrameListenerRef.current(listener),
        onUnavailable: () => onUnavailableRef.current(),
        cancelInput: (viewer) => viewer.cancelInput(),
        ready: ({ viewer, cancelTrackpad }) => {
          onControlRejectedListenerRef.current(() => {
            cancelTrackpad();
            viewer.rejectOrientation();
          });
          viewer.setScreen(screenRef.current);
          viewer.setHingePreview(previewRef.current);
          const cover = createCanvasFrameSink(viewer.sources[1], () => viewer.frameUpdated(1));
          const inner = createCanvasFrameSink(viewer.sources[3], () => viewer.frameUpdated(3));
          clientRef.current.setDuoPanels({
            onScreen(next) {
              screenRef.current = next;
              interactionRef.current?.end();
              viewer.setScreen(next);
            },
            cover,
            inner,
          });
          const pinch = createDuoPinch({
            angle: () =>
              previewRef.current ??
              screenRef.current?.hingeAngle ??
              (screenRef.current?.screenId === 1 ? 0 : 180),
            contains: (x, y) => !!screenRef.current && viewer.beginHinge(x, y),
            change: (angle) => {
              viewer.setHingePreview(angle ?? previewRef.current, true);
              if (angle !== null) clientRef.current.controlDuo({ control: "angle", value: angle });
            },
          });
          pinchRef.current = pinch;
          return {
            frame: () => {
              const panel = screenRef.current?.screenId;
              if (panel === 1 || panel === 3) viewer.frameUpdated(panel, source);
            },
            pinch: {
              begin(x, y) {
                interactionRef.current?.end();
                return pinch.begin(x, y);
              },
              move: pinch.move,
              end: pinch.end,
            },
            dispose: () => {
              pinchRef.current = null;
              onControlRejectedListenerRef.current(null);
              clientRef.current.setDuoPanels(null);
              cover.dispose?.();
              inner.dispose?.();
              for (const id of [1, 3] as const) {
                viewer.sources[id].width = viewer.sources[id].height = 0;
              }
            },
          };
        },
      });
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
          aria-label="Interactive 3D iPhone Duo. Drag the screen to interact. Drag outside it or swipe with two fingers to turn. Pinch over the device to open or close its hinge."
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
          onPointerCancel={(event) => interactionRef.current?.end(event.pointerId)}
          onLostPointerCapture={(event) => interactionRef.current?.end(event.pointerId)}
        />
      </div>
    </div>
  );
}
