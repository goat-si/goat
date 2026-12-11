// Adapted from v1 apps/web/src/components/device/deviceModels.ts @ 916b5ccc1b2.
import {
  resolveDeviceModelId,
  type DeviceAccessorySource,
  type DeviceModelSource,
} from "~/runtime-overrides/client-runtime/device/model.ts";
import type { DevicePlatform } from "@goat2/contracts";
import iphone18Pro from "./models/iphone-18-pro.glb?url";
import iphone18ProMax from "./models/iphone-18-pro-max.glb?url";
import iphoneDuo from "./models/iphone-duo.glb?url";
import ipad from "./models/ipad-pro-13-m5.glb?url";
import ipadKeyboard from "./models/ipad-pro-13-m5-magic-keyboard.glb?url";
import modelSourcesManifest from "./models/sources.json?url&no-inline";

/** Emitted into `dist/assets/` beside the `.glb` models so Apple's provenance/license manifest ships with the build. */
export const DEVICE_MODEL_SOURCES_URL: string = modelSourcesManifest;

const models: Partial<Record<DeviceModelSource["id"], DeviceModelSource>> = {
  "iphone-18-pro": { id: "iphone-18-pro", url: iphone18Pro },
  "iphone-18-pro-max": { id: "iphone-18-pro-max", url: iphone18ProMax },
  "iphone-duo": { id: "iphone-duo", url: iphoneDuo },
  "ipad-pro-13-m5": { id: "ipad-pro-13-m5", url: ipad },
};

export function deviceModel(platform: DevicePlatform, name: string): DeviceModelSource | null {
  const id = resolveDeviceModelId(platform, name);
  return id ? (models[id] ?? null) : null;
}

export function deviceKeyboard(
  platform: DevicePlatform,
  name: string,
): DeviceAccessorySource | null {
  return resolveDeviceModelId(platform, name) === "ipad-pro-13-m5"
    ? { id: "ipad-pro-13-m5-magic-keyboard", modelId: "ipad-pro-13-m5", url: ipadKeyboard }
    : null;
}
