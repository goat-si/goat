// Deferred chunk wrappers for rewind and rollback dialogs so neither adds to first-frame JS.
import { deferredDialog } from "../deferredDialog.ts";
import type { RewindBranchDialogProps } from "./RewindBranchDialog.tsx";
import type { CheckpointRollbackDialogProps } from "./CheckpointRollbackDialog.tsx";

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
