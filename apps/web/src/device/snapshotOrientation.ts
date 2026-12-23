import type { DeviceScreenSize } from "~/lib/deviceStream.types.ts";

/**
 * Turns an iOS Simulator snapshot into the space of its live video. The hub's snapshots are upright, while live frames
 * are the raw framebuffer, which stays portrait: the panel turns those by the device's orientation, and touches are
 * mapped the same way (rawPoint in stream.ts). Without this a rotated device's snapshot would be turned twice.
 */
export function snapshotInLiveSpace(
  picture: ImageBitmap,
  screen: Pick<DeviceScreenSize, "width" | "height" | "orientation"> | null,
): ImageBitmap | OffscreenCanvas {
  if (screen === null || screen.width > screen.height) return picture;
  const { width, height } = picture;
  // An app that does not follow the device keeps a portrait picture, which already matches the live frame.
  const sideways = screen.orientation === "landscape_left" || screen.orientation === "landscape_right";
  if (sideways ? width <= height : screen.orientation !== "portrait_upside_down") return picture;
  const canvas = sideways ? new OffscreenCanvas(height, width) : new OffscreenCanvas(width, height);
  const context = canvas.getContext("2d");
  if (context === null) return picture;
  if (screen.orientation === "landscape_left") context.setTransform(0, -1, 1, 0, 0, width);
  else if (screen.orientation === "landscape_right") context.setTransform(0, 1, -1, 0, height, 0);
  else context.setTransform(-1, 0, 0, -1, width, height);
  context.drawImage(picture, 0, 0);
  return canvas;
}
