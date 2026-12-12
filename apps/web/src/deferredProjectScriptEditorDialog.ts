// The project script editor dialog (P14-5, devlog 2026-12-13-p14-5-web-entry-bundle-diet): the project
// scripts control in a thread's details card mounts it closed, so it is its own chunk (deferredDialog.ts), fetched with
// the idle preload after the first frame (surfaces.shell.ts) or on a first open. Import it from here; the chunk is
// components/projectScriptEditor.tsx.
import type { ComponentProps } from "react";
import { deferredDialog } from "./deferredDialog.ts";
import type { ProjectScriptEditorDialog as EditorDialog } from "./components/projectScriptEditor.tsx";

export const ProjectScriptEditorDialog = deferredDialog<ComponentProps<typeof EditorDialog>>(
  () => import("./components/projectScriptEditor.tsx").then((m) => m.ProjectScriptEditorDialog),
  (props) => props.request !== null,
  (props) => props.onClose(),
);
