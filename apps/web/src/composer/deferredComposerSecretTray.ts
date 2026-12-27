// The secret tray is its own chunk (ComposerSecretTraySlot.tsx mounts it, surfaces.shell.ts preloads it when the page is idle).
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import type { ComposerSecretTrayProps } from "./ComposerSecretTray.tsx";

export const DeferredComposerSecretTray = deferredSurface<ComposerSecretTrayProps>(
  () => import("./ComposerSecretTray.tsx").then((m) => m.ComposerSecretTray),
  { failed: DeferredLoadFailedNotice },
);
