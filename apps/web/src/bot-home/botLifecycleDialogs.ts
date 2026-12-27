// What the bot management menu opens. The menu ships with the entry; these dialogs and the settings.bot strings they and
// the menu's lifecycle toasts use are their own chunk, loaded when a person first picks Archive or Delete.
import "../i18n/groups/bot.ts";
import type { useWebT } from "../i18n/index.ts";

export { ArchiveBotConfirmation } from "../settings/bot/ArchiveBotConfirmation.tsx";
export { DeleteBotDialog } from "../settings/bot/DeleteBotDialog.tsx";

export function botLifecycleText(t: ReturnType<typeof useWebT>) {
  return {
    archivedTitle: (name: string) => t("settings.bot.archived.title", { name }),
    restore: t("settings.bot.archived.restore"),
    restoreFailed: t("settings.bot.archived.restoreFailed"),
    archiveBeforeDeleteFailed: t("settings.bot.lifecycle.archiveBeforeDeleteFailed"),
    deleteFailed: t("settings.bot.lifecycle.deleteFailed"),
    archivedNow: (name: string, error: string) => t("settings.bot.lifecycle.archivedNow", { name, error }),
  };
}
