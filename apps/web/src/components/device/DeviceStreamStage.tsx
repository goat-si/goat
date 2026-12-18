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
import { DeviceAndroidFoldControls } from "./DeviceAndroidFoldControls";
import { DeviceDuoControls } from "./DeviceDuoControls";
import { DeviceDuoViewport } from "./DeviceDuoViewport";
import { DevicePhoneViewport } from "./DevicePhoneViewport";
import { deviceModel } from "./deviceModels";
import type { DeviceAxElement } from "./deviceHubApi";
import { deviceScreenKey, type DeviceStreamSession } from "./deviceStreamSession";
import type { DeviceViewControls } from "./DeviceStreamView";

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

export function DeviceStreamFlatSurface(props: {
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
  const { mjpegUrl, showFlatBezel, flatScreenRadius, flatBezelPadding, frame } = props;
  return (
    <div
      data-device-bezel={showFlatBezel ? props.profileId : undefined}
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
        data-device-secure={props.secureScreen ? "" : undefined}
        className={cn(
          "relative select-none",
          showFlatBezel && "overflow-hidden bg-black",
          props.showPhone && "invisible pointer-events-none",
        )}
        style={{
          width: frame.width,
          height: frame.height,
          ...(showFlatBezel ? { borderRadius: flatScreenRadius } : {}),
        }}
        onPointerDown={props.onPointerDown}
        onWheel={props.onWheel}
        onPointerMove={props.onPointerMove}
        onPointerUp={props.onPointerUp}
        onPointerCancel={props.onPointerCancel}
        onLostPointerCapture={props.onLostPointerCapture}
      >
        <div
          ref={props.mountCanvas}
          data-device-media=""
          className={cn("absolute top-0 left-0", mjpegUrl && "hidden")}
          style={props.mediaStyle}
        />
        {props.activeVisible && props.hasAccess && mjpegUrl ? (
          <img
            key={props.mjpegGeneration}
            ref={props.attachMjpegImage}
            alt=""
            draggable={false}
            onLoad={(event) => {
              const img = event.currentTarget;
              if (img.naturalWidth > 0 && img.naturalHeight > 0) {
                props.onMjpegNaturalSize(mjpegUrl, img.naturalWidth, img.naturalHeight);
              }
            }}
            className="absolute top-0 left-0 object-contain"
            style={props.mediaStyle}
          />
        ) : null}
        <DeviceAxOverlay elements={props.axElements} />
        {props.showAgentCursorOverlay && !props.showPhone && props.threadId ? (
          <PhoneLiveMirrorCursor
            threadId={props.threadId}
            deviceId={props.deviceId}
            humanInput={Boolean(props.humanInput)}
            fit={props.mjpegFrame ? "contain" : "fill"}
            frameWidth={props.mjpegFrame?.width ?? 0}
            frameHeight={props.mjpegFrame?.height ?? 0}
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
  readonly platform: DevicePlatform;
  readonly deviceName: string;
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
          model={deviceModel(props.platform, props.deviceName)}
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
