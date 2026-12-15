// Deferred chunk wrappers for timeline dialogs & anchored menus so none add to first-frame JS.
import { deferredDialog, deferredOverlay } from "../deferredDialog.ts";
import type { RewindBranchDialogProps } from "./RewindBranchDialog.tsx";
import type { CheckpointRollbackDialogProps } from "./CheckpointRollbackDialog.tsx";
import type { TurnForkMenuProps } from "./TurnForkMenu.tsx";
import type { EditFromHereMenuProps } from "./EditFromHereMenu.tsx";

export const DeferredRewindBranchDialog = deferredDialog<RewindBranchDialogProps>(
  () => import("./RewindBranchDialog.tsx").then((m) => m.RewindBranchDialog),
  (props) => props.request !== null,
  (props) => props.onClose(),
);

export const DeferredCheckpointRollbackDialog = deferredDialog<CheckpointRollbackDialogProps>(
  () => import("./CheckpointRollbackDialog.tsx").then((m) => m.CheckpointRollbackDialog),
  (props) => props.request !== null,
  (props) => props.onClose(),
);

export const DeferredTurnForkMenu = deferredOverlay<TurnForkMenuProps>(
  () => import("./TurnForkMenu.tsx").then((m) => m.TurnForkMenu),
  (props) => props.onClose(),
);

export const DeferredEditFromHereMenu = deferredOverlay<EditFromHereMenuProps>(
  () => import("./EditFromHereMenu.tsx").then((m) => m.EditFromHereMenu),
  (props) => props.onClose(),
);
