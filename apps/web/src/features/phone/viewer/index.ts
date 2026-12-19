// The phone viewer: GOAT 1's three.js device viewer (v1 packages/client-runtime/src/device @ 916b5ccc1b2, web only), which
// Part 13 P13-2 moved here from apps/web/src/runtime-overrides/client-runtime/device. Code outside this folder imports it
// through this barrel. The two viewers, and three.js with them, load through loadPhoneViewer and loadDuoViewer, so the
// chunks that import the barrel get only the light modules below.
export { resolveDeviceModelId, type DeviceAccessorySource, type DeviceModelSource } from "./model.ts";
export { createPhoneInteraction, phoneWheelNavigation } from "./phoneInteraction.ts";
export { captureDeviceScreenshot, DeviceScreenshotError } from "./screenshot.ts";
export { resolveDeviceShape, type DeviceShapeProfile } from "./shapeProfile.ts";
export type { PhoneViewer, ProjectedScreenRect } from "./phoneViewer.ts";
export type { DuoViewer } from "./duoViewer.ts";

export const loadPhoneViewer = () => import("./phoneViewer.ts");
export const loadDuoViewer = () => import("./duoViewer.ts");
