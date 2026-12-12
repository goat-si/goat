// The Help and Report a problem dialogs (P14-4a): mounted closed in every workspace, each is its own chunk
// (deferredDialog.ts). Closing goes through the help dialogs store, as the dialogs' own close does.
import { deferredDialog } from "../deferredDialog.ts";
import type { HelpDocsDialogProps } from "./HelpDocsDialog.tsx";
import { closeHelpDialogs } from "./helpDialogsStore.ts";
import type { ReportProblemDialogProps } from "./ReportProblemDialog.tsx";

export const HelpDocsDialog = deferredDialog<HelpDocsDialogProps>(
  () => import("./HelpDocsDialog.tsx").then((m) => m.HelpDocsDialog),
  (props) => props.open,
  () => closeHelpDialogs(),
);

export const ReportProblemDialog = deferredDialog<ReportProblemDialogProps>(
  () => import("./ReportProblemDialog.tsx").then((m) => m.ReportProblemDialog),
  (props) => props.open,
  () => closeHelpDialogs(),
);

