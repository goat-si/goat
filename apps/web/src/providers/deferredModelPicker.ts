// The model picker panel (ModelPickerPanel.tsx: provider rail, model list, effort fader) mounts only while a model chip's
// popup is open, so it is its own chunk (deferredDialog.ts deferredOverlay), fetched with the idle preload after the first
// frame (surfaces.shell.ts preloadDeferredSurfaces) or on a first open (devlog 2026-12-19-bot-sprint-web-entry-bundle-headroom).
// The chip imports it from here; the popup around it is transparent, so nothing shows until the panel is there.
import type { ComponentProps } from "react";
import { deferredOverlay } from "../deferredDialog.ts";
import type { ModelPicker as ModelPickerPanel } from "./ModelPickerPanel.tsx";

export const ModelPicker = deferredOverlay<ComponentProps<typeof ModelPickerPanel>>(
  () => import("./ModelPickerPanel.tsx").then((m) => m.ModelPicker),
  (props) => props.onClose(),
);
