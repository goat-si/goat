import { KeyboardIcon } from "~/components/solar";
import { useAtomValue } from "@effect/atom-react";

import { Button } from "~/components/ui/button";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "~/components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import { isMacPlatform } from "~/lib/utils";
import { primaryServerKeybindingsAtom } from "~/state/server";

import { fileViewShortcutLabel, type FileViewCommand } from "./fileViewCommands";
import "../../i18n/groups/fileView.ts";
import { useWebT, type WebTranslationKey } from "../../i18n/index.ts";

const COMMAND_ROWS: ReadonlyArray<readonly [FileViewCommand, WebTranslationKey]> = [
  ["files.find", "fileView.shortcuts.find"],
  ["files.open", "fileView.shortcuts.open"],
  ["files.pageDown", "fileView.shortcuts.nextPage"],
  ["files.pageUp", "fileView.shortcuts.previousPage"],
  ["files.expandRecursive", "fileView.shortcuts.expandRecursive"],
  ["files.collapseRecursive", "fileView.shortcuts.collapseRecursive"],
  ["files.expandAll", "changedFiles.expandAllFolders"],
  ["files.collapseAll", "changedFiles.collapseAllFolders"],
  ["files.goToLine", "fileView.goToLine.label"],
  ["files.toggleFocus", "fileView.shortcuts.toggleFocus"],
  ["files.revealInFileManager", "fileView.shortcuts.reveal"],
  ["files.refresh", "botHome.waits.refresh"],
  ["files.copyPath", "chat.copyFullPath"],
  ["files.copyRelativePath", "chat.copyRelativePath"],
  ["files.copyName", "fileView.copy.nameOne"],
  ["files.copyContents", "files.preview.copyContents"],
];

function builtInRows(t: ReturnType<typeof useWebT>): ReadonlyArray<readonly [string, string]> {
  const mod = isMacPlatform(navigator.platform) ? "⌘" : "Ctrl+";
  return [
    [t("fileView.shortcuts.moveRows"), "↑ ↓ Home End"],
    [t("fileView.shortcuts.toggleFolder"), "→ ←"],
    [t("fileView.shortcuts.activateRow"), "Enter, Space"],
    [t("fileView.shortcuts.selectRows"), t("fileView.shortcuts.selectRowsKeys", { mod })],
    [t("fileView.shortcuts.typeToSearch"), "a–z"],
  ];
}

/**
 * Lists the Files panel and file view shortcuts with their current keys, so a rebind
 * in Settings shows up here. Built-in tree keys are listed but are not rebindable.
 */
export function FileShortcutsHelp() {
  const t = useWebT();
  const keybindings = useAtomValue(primaryServerKeybindingsAtom);
  return (
    <Popover>
      <Tooltip>
        <TooltipTrigger
          render={
            <PopoverTrigger
              render={
                <Button
                  type="button"
                  variant="ghost-muted"
                  size="icon-xs"
                  aria-label={t("fileView.shortcuts.buttonLabel")}
                />
              }
            />
          }
        >
          <KeyboardIcon className="size-3.5" />
        </TooltipTrigger>
        <TooltipPopup>{t("rail.account.actionShortcuts")}</TooltipPopup>
      </Tooltip>
      <PopoverPopup width="md" padding="compact" align="end">
        <PopoverTitle className="mb-2">{t("fileView.shortcuts.title")}</PopoverTitle>
        <dl
          className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-1 text-xs"
          aria-label={t("fileView.shortcuts.title")}
        >
          {builtInRows(t).map(([label, keys]) => (
            <div key={label} className="contents">
              <dt className="text-muted-foreground">{label}</dt>
              <dd className="font-medium">{keys}</dd>
            </div>
          ))}
          {COMMAND_ROWS.map(([command, labelKey]) => (
            <div key={command} className="contents" data-command={command}>
              <dt className="text-muted-foreground">{t(labelKey)}</dt>
              <dd className="font-medium">
                {fileViewShortcutLabel(keybindings, command) ?? t("app.executionMachine.notSet")}
              </dd>
            </div>
          ))}
        </dl>
      </PopoverPopup>
    </Popover>
  );
}
