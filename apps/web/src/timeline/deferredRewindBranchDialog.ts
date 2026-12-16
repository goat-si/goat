// Deferred chunk wrappers for timeline dialogs, anchored menus and the inline message editor so none add to first-frame JS.
import { deferredDialog, deferredOverlay } from "../deferredDialog.ts";
import type { CheckpointRollbackDialogProps } from "./CheckpointRollbackDialog.tsx";
import type { TurnForkMenuProps } from "./TurnForkMenu.tsx";
import type { UserMessageInlineEditorProps } from "./UserMessageInlineEditor.tsx";

export const DeferredCheckpointRollbackDialog = deferredDialog<CheckpointRollbackDialogProps>(
  () => import("./CheckpointRollbackDialog.tsx").then((m) => m.CheckpointRollbackDialog),
  (props) => props.request !== null,
  (props) => props.onClose(),
);

export const DeferredTurnForkMenu = deferredOverlay<TurnForkMenuProps>(
  () => import("./TurnForkMenu.tsx").then((m) => m.TurnForkMenu),
  (props) => props.onClose(),
);

export const DeferredUserMessageInlineEditor = deferredOverlay<UserMessageInlineEditorProps>(
  () => import("./UserMessageInlineEditor.tsx").then((m) => m.UserMessageInlineEditor),
  (props) => props.onCancel(),
);
