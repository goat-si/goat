// The expanded image viewer (P14-4a): every image, chart and screen-cell thumbnail mounts it closed, so it is its own
// chunk (deferredDialog.ts) and mounts on the first preview. Import it from here; components/chat/ExpandedImageDialog.tsx is the chunk.
import { deferredDialog } from "./deferredDialog.ts";
import type { ExpandedImageDialogProps } from "./components/chat/ExpandedImageDialog.tsx";

export const ExpandedImageDialog = deferredDialog<ExpandedImageDialogProps>(
  () => import("./components/chat/ExpandedImageDialog.tsx").then((m) => m.ExpandedImageDialog),
  (props) => props.preview !== null,
  (props) => props.onClose(),
);

