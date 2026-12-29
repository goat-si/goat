// The details card mounts the editor closed.
// Import through here so the form loads at idle after first paint or on first open.
import type { ComponentProps } from "react";
import { deferredDialog } from "./deferredDialog.ts";
import type { ProjectScriptEditorDialog as EditorDialog } from "./components/projectScriptEditor.tsx";

export const ProjectScriptEditorDialog = deferredDialog<ComponentProps<typeof EditorDialog>>(
  () => import("./components/projectScriptEditor.tsx").then((m) => m.ProjectScriptEditorDialog),
  (props) => props.request !== null,
  (props) => props.onClose(),
);
