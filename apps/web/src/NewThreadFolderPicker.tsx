import { useState } from "react";
import { pickDesktopFolders, readGoat2DesktopBridge } from "./desktop/useDesktopBridges";
import { useWebT } from "./i18n/index.ts";
import { ComposerControl, ComposerControlChevron } from "./components/chat/ComposerControl";
import { useComposerMenuProps } from "./components/chat/composerEventScope";
import { FolderPlusIcon } from "./components/solar";
import { Button } from "./components/ui/button";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "./components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./components/ui/tooltip";
import { useImeSafeFormProps } from "./ui-state/imeForm";
import {
  addNewThreadFolders, additionalNewThreadRoots, newThreadPrimaryFolder, readNewThreadDraft,
  removeNewThreadFolder, useNewThreadDraft,
} from "./newThreadDraft";

import { isAbsolutePath, workspaceFolderKey } from "./folderWorkspaces";

export function NewThreadFolderPicker({ supported }: { readonly supported: boolean }) {
  const draft = useNewThreadDraft();
  const t = useWebT();
  const menuProps = useComposerMenuProps();
  const roots = additionalNewThreadRoots(draft);
  const primary = newThreadPrimaryFolder(draft);
  const desktop = readGoat2DesktopBridge();
  const [path, setPath] = useState("");
  const [error, setError] = useState("");
  const [picking, setPicking] = useState(false);
  const imeFormProps = useImeSafeFormProps();
  const choices = new Map(roots.map((root) => [workspaceFolderKey(root), root]));
  for (const project of draft.hostProjects) {
    const key = workspaceFolderKey(project.workspaceRoot);
    if (!project.archivedAt && !project.deletedAt && isAbsolutePath(project.workspaceRoot) &&
        (!primary || key !== workspaceFolderKey(primary)) && !choices.has(key)) {
      choices.set(key, project.workspaceRoot);
    }
  }
  const browse = async () => {
    setPicking(true);
    setError("");
    try {
      const picked = await pickDesktopFolders(primary ? { initialPath: primary } : undefined);
      if (readNewThreadDraft().machineRevision === draft.machineRevision && picked.length) {
        addNewThreadFolders(picked);
      }
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t("settings.projects.add.errPickFolder"));
    }
    setPicking(false);
  };
  const title = t("newThread.folders.title");
  return <Popover>
    <Tooltip>
      <TooltipTrigger render={<PopoverTrigger render={<ComposerControl size="xs" />} data-composer-context-control aria-label={title} />}>
        <FolderPlusIcon aria-hidden />
        <span className="min-w-0 truncate">{title}{roots.length > 0 && ` (${roots.length})`}</span>
        <ComposerControlChevron size="xs" />
      </TooltipTrigger>
      <TooltipPopup side="top">{title}</TooltipPopup>
    </Tooltip>
    <PopoverPopup side="top" align="start" width="md" {...menuProps}>
      <div className="flex flex-col gap-3">
        <PopoverTitle>{title}</PopoverTitle>
        {supported ? <>
          <form className="flex items-center gap-1.5" {...imeFormProps} onSubmit={(event) => {
            event.preventDefault();
            const folder = path.trimStart();
            if (!isAbsolutePath(folder)) {
              setError(t("newThread.folders.absolute"));
              return;
            }
            addNewThreadFolders([folder]);
            setPath("");
            setError("");
          }}>
            <input className="min-w-0 flex-1 rounded-sm border border-input px-2 py-1 text-sm"
              aria-label={t("settings.projects.add.folderAria")} placeholder={t("newThread.folders.absolute")}
              value={path} onChange={(event) => { setPath(event.target.value); setError(""); }} />
            <Button type="submit" size="xs" variant="outline" disabled={!path.trim()}>{t("providers.action.add")}</Button>
          </form>
          {(desktop?.pickFolders || desktop?.pickFolder) && <Button type="button" variant="outline" size="sm"
            disabled={picking} onClick={() => void browse()}>{t("settings.projects.add.browse")}</Button>}
        </> : <p role="status" className="text-xs">{t("newThread.folders.unsupported")}</p>}
        {choices.size > 0 && <div className="flex max-h-48 flex-col gap-1 overflow-y-auto">
          {[...choices.values()].map((folder) => {
            const checked = roots.includes(folder);
            return <label key={folder} className="flex cursor-pointer items-center gap-2 rounded-sm px-1 py-1 text-xs hover:bg-accent">
              <input type="checkbox" checked={checked} disabled={!supported && !checked}
                onChange={() => checked ? removeNewThreadFolder(folder) : addNewThreadFolders([folder])} />
              <span className="break-all">{folder}</span>
            </label>;
          })}
        </div>}
        {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      </div>
    </PopoverPopup>
  </Popover>;
}
