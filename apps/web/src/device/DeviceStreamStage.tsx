import type { DevicePlatform, EnvironmentId } from "@goat2/contracts";
import type {
  CSSProperties,
  PointerEvent as ReactPointerEvent,
  ReactNode,
  WheelEvent as ReactWheelEvent,
} from "react";
import { cn } from "~/lib/utils";
import type {
  DeviceAccessorySource,
  DeviceModelSource,
  DeviceShapeProfile,
  ProjectedScreenRect,
} from "~/features/phone";
import { PhoneLiveMirrorCursor } from "~/preview-sessions/BrowserLiveMirrorCursor.tsx";
import type { DeviceScreenSize, DeviceStreamClient, DeviceStreamStatus } from "~/device/stream.ts";
import { renewDeviceHubAccess, type useDeviceHubAccess } from "~/state/device";
import { DeviceAndroidFoldControls } from "~/components/device/DeviceAndroidFoldControls";
import { DeviceDuoControls } from "~/components/device/DeviceDuoControls";
import { DeviceDuoViewport } from "~/components/device/DeviceDuoViewport";
import { DevicePhoneViewport } from "~/components/device/DevicePhoneViewport";
import type { DeviceAxElement } from "~/components/device/deviceHubApi";
import { deviceScreenKey, type DeviceStreamSession } from "~/components/device/deviceStreamSession";
import type { DeviceViewControls } from "~/components/device/DeviceStreamView";

export function DeviceStreamControlsAdapter(props: {
  readonly renderControls: (view: DeviceViewControls) => ReactNode;
  readonly environmentId: EnvironmentId;
  readonly hostId: string;
  readonly deviceId: string;
  readonly platform: DevicePlatform;
  readonly access: ReturnType<typeof useDeviceHubAccess>;
  readonly activeVisible: boolean;
  readonly status: DeviceStreamStatus;
  readonly screen: DeviceScreenSize | null;
  readonly showPhone: boolean;
  readonly isDuo: boolean;
  readonly duoControl: DeviceStreamSession["state"]["duoControl"];
  readonly inputConnected: boolean;
  readonly phoneUnavailableReason: string | null;
  readonly keyboardSource: DeviceAccessorySource | null;
  readonly keyboardAttached: boolean;
  readonly client: DeviceStreamClient | null;
  readonly onCancelPhoneInput: () => void;
  readonly onToggleKeyboard: () => void;
  readonly onShowPhone: () => void;
  readonly onShowFlat: () => void;
  readonly onResetView: () => void;
}) {
  return props.renderControls({
    phone: props.showPhone,
    streaming: props.status === "streaming",
    phoneUnavailableReason: props.phoneUnavailableReason,
    foldingControls:
      props.platform === "android" && props.access ? (
        <DeviceAndroidFoldControls
          key={`${props.hostId}:${props.deviceId}`}
          access={props.access}
          deviceId={props.deviceId}
          visible={props.activeVisible}
          enabled={props.status === "streaming"}
          screenWidth={props.screen?.width}
          screenHeight={props.screen?.height}
          deviceKey={deviceScreenKey(props.environmentId, props.hostId, props.deviceId)}
          renewAccess={() => renewDeviceHubAccess(props.environmentId, props.hostId)}
        />
      ) : props.showPhone && props.isDuo && props.screen?.supportsHingeAngle ? (
        <DeviceDuoControls
          screen={props.screen}
          state={props.duoControl}
          enabled={props.inputConnected}
          onCommand={(command) => {
            props.onCancelPhoneInput();
            props.client?.controlDuo(command);
          }}
        />
      ) : null,
    keyboard:
      props.showPhone && props.keyboardSource
        ? { attached: props.keyboardAttached, toggle: props.onToggleKeyboard }
        : null,
    showPhone: props.onShowPhone,
    showFlat: props.onShowFlat,
    resetView: props.onResetView,
    handle: props.client
      ? {
          pressButton: props.client.pressButton,
          rotate: props.client.rotate,
          inputConnected: props.inputConnected,
        }
      : null,
  });
}

export function DeviceAxOverlay(props: { readonly elements: ReadonlyArray<DeviceAxElement> }) {
  if (props.elements.length === 0) return null;
  return (
    <div className="pointer-events-none absolute inset-0" aria-hidden>
      {props.elements.map((element) => (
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
  );
}

export function DeviceStreamFlatSurface({
  showFlatBezel,
  profileId,
  flatBezelPadding,
  flatScreenRadius,
  showPhone,
  secureScreen,
  frame,
  mediaStyle,
  mountCanvas,
  activeVisible,
  hasAccess,
  mjpegUrl,
  mjpegGeneration,
  attachMjpegImage,
  onMjpegNaturalSize,
  axElements,
  showAgentCursorOverlay,
  threadId,
  deviceId,
  humanInput,
  mjpegFrame,
  onPointerDown,
  onWheel,
  onPointerMove,
  onPointerUp,
  onPointerCancel,
  onLostPointerCapture,
}: {
  readonly showFlatBezel: boolean;
  readonly profileId: string;
  readonly flatBezelPadding: number;
  readonly flatScreenRadius: number;
  readonly showPhone: boolean;
  readonly secureScreen: boolean;
  readonly frame: { readonly width: number; readonly height: number };
  readonly mediaStyle: CSSProperties;
  readonly mountCanvas: (node: HTMLDivElement | null) => (() => void) | undefined;
  readonly activeVisible: boolean;
  readonly hasAccess: boolean;
  readonly mjpegUrl: string | null;
  readonly mjpegGeneration: number;
  readonly attachMjpegImage: (image: HTMLImageElement | null) => (() => void) | undefined;
  readonly onMjpegNaturalSize: (url: string, width: number, height: number) => void;
  readonly axElements: ReadonlyArray<DeviceAxElement>;
  readonly showAgentCursorOverlay: boolean;
  readonly threadId: string | undefined;
  readonly deviceId: string;
  readonly humanInput: boolean | undefined;
  readonly mjpegFrame: { readonly width: number; readonly height: number } | null;
  readonly onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => void;
  readonly onWheel: (event: ReactWheelEvent<HTMLDivElement>) => void;
  readonly onPointerMove: (event: ReactPointerEvent<HTMLDivElement>) => void;
  readonly onPointerUp: (event: ReactPointerEvent<HTMLDivElement>) => void;
  readonly onPointerCancel: (event: ReactPointerEvent<HTMLDivElement>) => void;
  readonly onLostPointerCapture: (event: ReactPointerEvent<HTMLDivElement>) => void;
}) {
  return (
    <div
      data-device-bezel={showFlatBezel ? profileId : undefined}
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
        onPointerDown={onPointerDown}
        onWheel={onWheel}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerCancel}
        onLostPointerCapture={onLostPointerCapture}
      >
        <div
          ref={mountCanvas}
          data-device-media=""
          className={cn("absolute top-0 left-0", mjpegUrl && "hidden")}
          style={mediaStyle}
        />
        {activeVisible && hasAccess && mjpegUrl ? (
          <img
            key={mjpegGeneration}
            ref={attachMjpegImage}
            alt=""
            draggable={false}
            onLoad={(event) => {
              const img = event.currentTarget;
              if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                onMjpegNaturalSize(mjpegUrl, img.naturalWidth, img.naturalHeight);
              }
            }}
            className="absolute top-0 left-0 object-contain"
            style={mediaStyle}
          />
        ) : null}
        <DeviceAxOverlay elements={axElements} />
        {showAgentCursorOverlay && !showPhone && threadId ? (
          <PhoneLiveMirrorCursor
            threadId={threadId}
            deviceId={deviceId}
            humanInput={Boolean(humanInput)}
            fit={mjpegFrame ? "contain" : "fill"}
            frameWidth={mjpegFrame?.width ?? 0}
            frameHeight={mjpegFrame?.height ?? 0}
          />
        ) : null}
      </div>
    </div>
  );
}

export function DeviceStreamPhoneStage(props: {
  readonly session: DeviceStreamSession | null;
  readonly showPhone: boolean;
  readonly hasCustomControls: boolean;
  readonly isDuo: boolean;
  readonly model: DeviceModelSource | null;
  readonly deviceId: string;
  readonly profile: DeviceShapeProfile;
  readonly accessory: DeviceAccessorySource | null;
  readonly screen: DeviceScreenSize | null;
  readonly foldAngle: number | null;
  readonly hingePreview: number | null;
  readonly onInputCancel: (cancel: (() => void) | null) => void;
  readonly onResetReady: (reset: (() => void) | null) => void;
  readonly onScreenRect: (rect: ProjectedScreenRect | null) => void;
  readonly showAgentCursorOverlay: boolean;
  readonly threadId: string | undefined;
  readonly humanInput: boolean | undefined;
  readonly phoneScreenRect: ProjectedScreenRect | null;
  readonly phoneCursorRadius: number;
}) {
  const { session, showPhone, isDuo, model, phoneScreenRect } = props;
  return (
    <div
      className={cn(
        "absolute inset-y-0 left-0 right-0",
        (!showPhone || !session) && "pointer-events-none",
        props.hasCustomControls && "right-14",
      )}
    >
      {session && showPhone && isDuo && model ? (
        <DeviceDuoViewport
          onFrameListener={session.setFrameListener}
          onControlRejectedListener={session.setControlRejectedListener}
          model={model}
          hingePreview={props.hingePreview}
          source={session.canvas}
          client={session.stream}
          onInputCancel={props.onInputCancel}
          onResetReady={props.onResetReady}
          screen={props.screen}
          onUnavailable={session.markPhoneUnavailable}
        />
      ) : session && showPhone ? (
        <DevicePhoneViewport
          profile={props.profile}
          model={model}
          accessory={props.accessory}
          source={session.canvas}
          onFrameListener={session.setFrameListener}
          onDirectFrameSink={session.setDirectFrameSink}
          client={session.stream}
          onInputCancel={props.onInputCancel}
          onResetReady={props.onResetReady}
          screen={props.screen}
          foldAngle={props.foldAngle}
          onScreenRect={props.onScreenRect}
          onUnavailable={session.markPhoneUnavailable}
        />
      ) : null}
      {props.showAgentCursorOverlay && showPhone && !isDuo && props.threadId && phoneScreenRect ? (
        <div
          data-device-3d-cursor-stage=""
          className="pointer-events-none absolute overflow-hidden"
          style={{
            left: phoneScreenRect.x,
            top: phoneScreenRect.y,
            width: phoneScreenRect.width,
            height: phoneScreenRect.height,
            borderRadius: props.phoneCursorRadius,
          }}
        >
          <PhoneLiveMirrorCursor
            threadId={props.threadId}
            deviceId={props.deviceId}
            humanInput={Boolean(props.humanInput)}
          />
        </div>
      ) : null}
    </div>
  );
}
