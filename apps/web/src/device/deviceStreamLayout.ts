import type { DevicePlatform } from "@goat2/contracts";
import type { CSSProperties } from "react";
import type { DeviceScreenSize } from "~/device/stream.ts";
import "../i18n/groups/surfaceView.ts";
import { webT, type useWebT } from "../i18n/index.ts";

type WebT = ReturnType<typeof useWebT>;

export function screenAspect(platform: DevicePlatform, screen: DeviceScreenSize | null, isTablet: boolean): number {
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
export function screenRotation(platform: DevicePlatform, screen: DeviceScreenSize | null): number {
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

export function resolveDeviceMediaStyle(
  frame: { readonly width: number; readonly height: number },
  rotation: number,
): CSSProperties {
  const sideways = rotation === 90 || rotation === -90;
  if (sideways) {
    return {
      width: frame.height,
      height: frame.width,
      left: (frame.width - frame.height) / 2,
      top: (frame.height - frame.width) / 2,
      transform: `rotate(${rotation}deg)`,
    };
  }
  return {
    width: frame.width,
    height: frame.height,
    ...(rotation ? { transform: `rotate(${rotation}deg)` } : {}),
  };
}

export function resolvePhoneUnavailableReason(options: {
  readonly isDuo: boolean;
  readonly supportsHingeAngle: boolean | undefined;
  readonly phoneUnavailable: boolean;
  readonly mjpegUrl: string | null;
  readonly axOverlay: boolean;
}, t: WebT = webT): string | null {
  if (options.isDuo && !options.supportsHingeAngle) {
    return t("surfaceView.duo3dUpdate");
  }
  if (options.phoneUnavailable) return t("surfaceView.unavailable3d");
  if (options.mjpegUrl) return t("surfaceView.needsH264");
  if (options.axOverlay) return t("surfaceView.turnOffFrames");
  return null;
}

export function clampUnit(value: number, min = 0, max = 1): number {
  return Math.min(max, Math.max(min, value));
}

export function normalizedPointerPoint(
  rect: Pick<DOMRectReadOnly, "left" | "top" | "width" | "height">,
  clientX: number,
  clientY: number,
): { readonly x: number; readonly y: number } {
  if (rect.width <= 0 || rect.height <= 0) return { x: 0.5, y: 0.5 };
  return {
    x: clampUnit((clientX - rect.left) / rect.width),
    y: clampUnit((clientY - rect.top) / rect.height),
  };
}

export function computeWheelTouchStep(
  rect: Pick<DOMRectReadOnly, "left" | "top" | "width" | "height">,
  event: {
    readonly clientX: number;
    readonly clientY: number;
    readonly deltaMode: number;
    readonly deltaX: number;
    readonly deltaY: number;
  },
): {
  readonly anchorX: number;
  readonly anchorY: number;
  readonly stepX: number;
  readonly stepY: number;
} | null {
  if (rect.width <= 0 || rect.height <= 0) return null;
  const scaleX = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.width : 1;
  const scaleY = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.height : 1;
  const dx = -(event.deltaX * scaleX) / rect.width;
  const dy = -(event.deltaY * scaleY) / rect.height;
  if (Math.abs(dx) < 0.0005 && Math.abs(dy) < 0.0005) return null;
  return {
    anchorX: clampUnit((event.clientX - rect.left) / rect.width, 0.1, 0.9),
    anchorY: clampUnit((event.clientY - rect.top) / rect.height, 0.1, 0.9),
    stepX: clampUnit(dx, -0.35, 0.35),
    stepY: clampUnit(dy, -0.35, 0.35),
  };
}
