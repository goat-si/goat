// Adapted from v1 apps/web/src/components/device/deviceModels.ts @ 916b5ccc1b2:
// Stage 1 ships only local iPhone 3D models (iphone-18-pro.glb & iphone-18-pro-max.glb);
// iPad Pro, Magic Keyboard, and iPhone Duo models stay excluded until later stages.
import {
  resolveDeviceModelId,
  type DeviceAccessorySource,
  type DeviceModelSource,
} from "@goat/client-runtime/device/model";
import type { DevicePlatform } from "@goat/contracts";
import iphone18Pro from "./models/iphone-18-pro.glb?url";
import iphone18ProMax from "./models/iphone-18-pro-max.glb?url";
import modelSourcesManifest from "./models/sources.json?url&no-inline";

/** Emitted into `dist/assets/` beside the `.glb` models so Apple's provenance/license manifest ships with the build. */
export const DEVICE_MODEL_SOURCES_URL: string = modelSourcesManifest;

const models: Partial<Record<DeviceModelSource["id"], DeviceModelSource>> = {
  "iphone-18-pro": { id: "iphone-18-pro", url: iphone18Pro },
  "iphone-18-pro-max": { id: "iphone-18-pro-max", url: iphone18ProMax },
};

export function deviceModel(platform: DevicePlatform, name: string): DeviceModelSource | null {
  const id = resolveDeviceModelId(platform, name);
  return id ? (models[id] ?? null) : null;
}

export function deviceKeyboard(
  _platform: DevicePlatform,
  _name: string,
): DeviceAccessorySource | null {
  return null;
}
