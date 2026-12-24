// The question before a hazardous paste, fetched when the first one is asked: a page with an open terminal starts without
// the dialog and its texts. Dismissing a failed load cancels the paste, so it never waits for an answer nobody can give.
import type { ComponentProps } from "react";
import { deferredDialog } from "../deferredDialog.ts";
import type { TerminalPasteConfirmModal } from "./TerminalPasteConfirmModal.tsx";

export const TerminalPasteConfirm = deferredDialog<ComponentProps<typeof TerminalPasteConfirmModal>>(
  () => import("./TerminalPasteConfirmModal.tsx").then((module) => module.TerminalPasteConfirmModal),
  ({ report }) => report !== null,
  ({ onChoice }) => onChoice("cancel"),
);
