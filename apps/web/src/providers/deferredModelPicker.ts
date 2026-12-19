// The model picker panel (ModelPickerPanel.tsx: provider rail, model list, effort fader) mounts only while a model chip's
// popup is open, so it is its own chunk (deferredSurface.ts), fetched with the idle preload after the first frame
// (surfaces.shell.ts preloadDeferredSurfaces) or on a first open (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom).
// The chip imports it from here. The popup around it is transparent, so nothing shows until the panel is there, and the
// chip keeps owning Escape and outside clicks meanwhile. A chunk that did not load says so inside the popup, on the
// tray's own surface, with Try again: a click there stays inside the popup, so the chip does not close it first.
import { createElement, type ComponentProps } from "react";
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import type { ModelPicker as ModelPickerPanel } from "./ModelPickerPanel.tsx";

export const ModelPicker = deferredSurface<ComponentProps<typeof ModelPickerPanel>>(
  () => import("./ModelPickerPanel.tsx").then((m) => m.ModelPicker),
  {
    failed: ({ retry, width }) =>
      createElement("div", { "data-model-tray": "", "data-model-picker-load-failed": "", style: { width, justifyContent: "center" } },
        createElement(DeferredLoadFailedNotice, { retry })),
  },
);
