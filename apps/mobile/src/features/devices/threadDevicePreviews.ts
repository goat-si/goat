import type { DevicePlatform, DeviceServiceState, ThreadId } from "@goat2/contracts";

export type DevicePreviewKind =
  | "ios-physical"
  | "ios-simulator"
  | "android-physical"
  | "android-emulator";

export interface DevicePreviewCapabilities {
  readonly canRotate: boolean;
  readonly canShutdown: boolean;
  readonly canBack: boolean;
  readonly supportsHubWebView: boolean;
  readonly isPhysicalIos: boolean;
}

export function devicePreviewKind(
  platform: DevicePlatform,
  physical: boolean,
): DevicePreviewKind {
  if (platform === "ios") {
    return physical ? "ios-physical" : "ios-simulator";
  }
  return physical ? "android-physical" : "android-emulator";
}

export function devicePreviewCapabilities(kind: DevicePreviewKind): DevicePreviewCapabilities {
  switch (kind) {
    case "ios-simulator":
      return {
        canRotate: true,
        canShutdown: true,
        canBack: false,
        supportsHubWebView: true,
        isPhysicalIos: false,
      };
    case "ios-physical":
      return {
        canRotate: false,
        canShutdown: false,
        canBack: false,
        supportsHubWebView: false,
        isPhysicalIos: true,
      };
    case "android-emulator":
      return {
        canRotate: false,
        canShutdown: true,
        canBack: true,
        supportsHubWebView: true,
        isPhysicalIos: false,
      };
    case "android-physical":
      return {
        canRotate: false,
        canShutdown: false,
        canBack: true,
        supportsHubWebView: true,
        isPhysicalIos: false,
      };
  }
}

function defaultDeviceName(kind: DevicePreviewKind): string {
  switch (kind) {
    case "ios-physical":
      return "iPhone";
    case "ios-simulator":
      return "iOS Simulator";
    case "android-physical":
      return "Android Device";
    case "android-emulator":
      return "Android Emulator";
  }
}

/** Host identity is part of the selection because Android serials repeat across hosts. */
export function threadDevicePreviews(state: DeviceServiceState | null, threadId: ThreadId) {
  return (state?.sessions ?? [])
    .filter((session) => session.threadId === threadId)
    .map((session) => {
      const device = state?.devices.find(
        (candidate) => candidate.hostId === session.hostId && candidate.id === session.deviceId,
      );
      const host = state?.hosts.find((candidate) => candidate.id === session.hostId);
      const physical = device?.physical === true;
      const kind = devicePreviewKind(session.platform, physical);
      const capabilities = {
        ...devicePreviewCapabilities(kind),
        ...(device === undefined ? { canShutdown: false } : {}),
      };
      return {
        key: JSON.stringify([session.hostId, session.deviceId]),
        session,
        physical,
        kind,
        capabilities,
        name: device?.name?.trim() ? device.name : defaultDeviceName(kind),
        description: [device?.version, host?.label].filter(Boolean).join(" · "),
      };
    });
}

export type ThreadDevicePreview = ReturnType<typeof threadDevicePreviews>[number];

export function selectedThreadDevicePreview(
  previews: ReadonlyArray<ThreadDevicePreview>,
  selectedKey: string | null,
) {
  return previews.find((preview) => preview.key === selectedKey) ?? previews[0] ?? null;
}
