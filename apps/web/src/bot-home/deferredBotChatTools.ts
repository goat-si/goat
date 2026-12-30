import { deferredDialog } from "../deferredDialog.ts";
import type { BotChatExportDialogProps } from "./BotChatExportDialog.tsx";
import type { BotChatTabMenuProps } from "./BotChatTabMenu.tsx";
import type { BotClosedChatsPickerProps } from "./BotClosedChatsPicker.tsx";

export const BotChatTabMenu = deferredDialog<BotChatTabMenuProps>(
  () => import("./BotChatTabMenu.tsx").then((m) => m.BotChatTabMenu), (props) => props.target !== null, (props) => props.onDismiss());

export const BotClosedChatsPicker = deferredDialog<BotClosedChatsPickerProps>(
  () => import("./BotClosedChatsPicker.tsx").then((m) => m.BotClosedChatsPicker), (props) => props.anchor !== null, (props) => props.onDismiss());

export const BotChatExportDialog = deferredDialog<BotChatExportDialogProps>(
  () => import("./BotChatExportDialog.tsx").then((m) => m.BotChatExportDialog), (props) => props.target !== null, (props) => props.onClose());
