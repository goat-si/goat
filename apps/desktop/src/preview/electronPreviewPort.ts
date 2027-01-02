// What the tab code needs of Electron.
import { Menu, nativeImage, webContents } from "electron";
import { newAutomationEpoch } from "./automation/AutomationPort.ts";
import type { PreviewPort } from "./previewPort.ts";

export const electronPreviewPort = (own: Required<Pick<PreviewPort, "log" | "windowInBackground">>): PreviewPort => ({
  ...own,
  fromId: (id) => webContents.fromId(id),
  platform: process.platform,
  // The action comes later, because it can close the page that is still handing over the key.
  sendAppAction: (action) => void setImmediate(() => Menu.sendActionToFirstResponder(action)),
  epoch: newAutomationEpoch(),
  now: () => Date.now(),
  setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
  imageFromBuffer: (buffer) => nativeImage.createFromBuffer(Buffer.from(buffer)),
});
