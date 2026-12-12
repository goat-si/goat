// The pasted-text viewer (P15-2) is its own chunk (deferredDialog.ts): the chip strip mounts it closed, it renders nothing
// and fetches nothing until a chip is opened or its preview hints the open is near (preload). Import it from here;
// PastedTextViewer.tsx is the chunk, and entryIsolation.ts keeps it out of the entry bundle.
import { deferredDialog } from "../deferredDialog.ts";
import type { PastedTextViewerProps } from "./PastedTextViewer.tsx";

export const PastedTextViewerDialog = deferredDialog<PastedTextViewerProps>(
  () => import("./PastedTextViewer.tsx").then((module) => module.PastedTextViewer),
  (props) => props.chip !== null,
  (props) => props.onClose(),
);
