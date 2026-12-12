// The publish repository dialog opens from one git actions menu item, so it is its own chunk (P14-4a, deferredDialog.ts).
// Import it from here; PublishRepositoryDialog.tsx is the chunk.
import { deferredDialog } from "../deferredDialog.ts";
import type { PublishRepositoryDialog as PublishRepositoryDialogComponent } from "./PublishRepositoryDialog.tsx";

export const PublishRepositoryDialog = deferredDialog<Parameters<typeof PublishRepositoryDialogComponent>[0]>(
  () => import("./PublishRepositoryDialog.tsx").then((m) => m.PublishRepositoryDialog),
  (props) => props.open,
  (props) => props.onOpenChange(false),
);

