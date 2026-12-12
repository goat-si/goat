// The screen and target shapes the device stream (apps/web/src/runtime-overrides/client-runtime/device/stream.ts, which
// re-exports them) and the phone viewer feature (apps/web/src/features/phone/viewer) share. Verbatim from v1
// packages/client-runtime/src/device/stream.ts @ 916b5ccc1b2; Part 13 P13-2 moved them out of the stream seam so the viewer
// reads them from the kit instead of the shell.
import type { DevicePlatform } from "@goat2/contracts";
import type { DuoPose } from "@goat2/client-runtime/device/duo-control";
import type { DeviceHubAccess } from "@goat2/client-runtime/device/hub-access";

export interface DeviceScreenSize {
  readonly width: number;
  readonly height: number;
  readonly orientation: "portrait" | "portrait_upside_down" | "landscape_left" | "landscape_right";
  readonly screenId?: number;
  readonly supportsHingeAngle?: boolean;
  readonly supportsPhysicalOrientation?: boolean;
  readonly hingeAngle?: number;
  readonly hingePose?: DuoPose | null;
  readonly tableMode?: boolean;
  readonly tableModeAvailable?: boolean;
}

export interface DeviceStreamTarget {
  readonly platform: DevicePlatform;
  readonly deviceId: string;
  readonly access: DeviceHubAccess;
  /** Native iOS WebViews can use MJPEG without cross-origin fetch or secure-context support. */
  readonly preferMjpeg?: boolean;
  readonly panelId?: 1 | 3;
  readonly videoOnly?: boolean;
}
