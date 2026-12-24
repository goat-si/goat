import { useState } from "react";
import { pickDesktopFolders, readGoat2DesktopBridge } from "./desktop/useDesktopBridges";
import { useWebT } from "./i18n/index.ts";
import { ComposerControl, ComposerControlChevron } from "./components/chat/ComposerControl";
import { composerFloatingLayerProps } from "./components/chat/composerEventScope";
import { CheckIcon, FolderIcon, LayersIcon, PencilIcon, PlusIcon, XIcon } from "./components/solar";
import { Button } from "./components/ui/button";
import { Dialog, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "./components/ui/dialog";
import { Input } from "./components/ui/input";
import { Popover, PopoverPopup, PopoverTitle, PopoverTrigger } from "./components/ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "./components/ui/tooltip";
import { useImeSafeFormProps } from "./ui-state/imeForm";
import { forgetFolderWorkspace, isAbsolutePath, storeFolderWorkspace, uniqueWorkspaceFolders, useFolderWorkspaces, type FolderWorkspace } from "./folderWorkspaces";
import { additionalNewThreadRoots, newThreadPrimaryFolder, selectFolderWorkspace, useNewThreadDraft } from "./newThreadDraft";
import { folderNameOf } from "./remoteProject";

interface EditorTarget {
  readonly workspace?: FolderWorkspace;
  readonly initialFolders: readonly string[];
}

export function FolderWorkspacePicker({ supported }: { readonly supported: boolean }) {
  const t = useWebT();
  const draft = useNewThreadDraft();
  const workspaces = useFolderWorkspaces();
  const [open, setOpen] = useState(false);
  const [editor, setEditor] = useState<EditorTarget | null>(null);
  const active = draft.namedWorkspace;
  function edit(target: EditorTarget) {
    setOpen(false);
    setEditor(target);
  }
  return <>
    <Popover open={open} onOpenChange={setOpen}>
      <Tooltip>
        <TooltipTrigger render={<PopoverTrigger render={<ComposerControl size="xs" />} data-workspace-picker="" data-composer-context-control
          aria-label={active ? t("newThread.groups.selected", { name: active.name }) : t("newThread.groups.title")} />}>
          <LayersIcon aria-hidden /><span className="min-w-0 max-w-44 truncate">{active?.name ?? t("newThread.groups.title")}</span><ComposerControlChevron size="xs" />
        </TooltipTrigger>
        <TooltipPopup side="top">{active?.name ?? t("newThread.groups.title")}</TooltipPopup>
      </Tooltip>
      <PopoverPopup side="top" align="start" width="md" padding="compact" {...composerFloatingLayerProps}>
        <PopoverTitle className="px-1.5 pb-1">{t("newThread.groups.title")}</PopoverTitle>
        <div className="flex max-h-60 flex-col overflow-y-auto">
          {workspaces.map((item) => <div key={item.id} className="flex items-center">
            <button type="button" data-workspace-name={item.name} aria-pressed={item.id === active?.id}
              className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-2 py-1.5 text-start text-sm hover:bg-accent focus-visible:outline-ring"
              onClick={() => { selectFolderWorkspace(item); setOpen(false); }}>
              <LayersIcon className="size-4 shrink-0 opacity-70" />
              <span className="min-w-0 flex-1">
                <span className="block truncate">{item.name}</span>
                <span className="block truncate text-xs text-muted-foreground">{item.folders[0]}</span>
              </span>
              {item.id === active?.id && <CheckIcon className="size-4" />}
            </button>
            <Button type="button" size="icon-xs" variant="ghost" data-workspace-edit={item.name}
              aria-label={t("newThread.groups.editNamed", { name: item.name })} onClick={() => edit({ workspace: item, initialFolders: item.folders })}>
              <PencilIcon />
            </Button>
          </div>)}
        </div>
        <div className={workspaces.length ? "mt-1 border-t pt-1" : undefined}>
          <Button type="button" size="sm" variant="ghost" className="w-full justify-start" onClick={() => {
            const primary = newThreadPrimaryFolder(draft);
            edit({ initialFolders: uniqueWorkspaceFolders([...(primary ? [primary] : []), ...additionalNewThreadRoots(draft)]) });
          }}><PlusIcon />{t("newThread.groups.create")}</Button>
          {active && <Button type="button" size="sm" variant="ghost" className="w-full justify-start"
            onClick={() => { selectFolderWorkspace(null); setOpen(false); }}><FolderIcon />{t("newThread.groups.useProject")}</Button>}
        </div>
      </PopoverPopup>
    </Popover>
    {editor && <WorkspaceEditor target={editor} onClose={() => setEditor(null)} />}
    {active && active.folders.length > 1 && !supported && <span role="status" className="text-xs text-muted-foreground">{t("newThread.folders.unsupported")}</span>}
  </>;
}

function WorkspaceEditor({ target, onClose }: { readonly target: EditorTarget; readonly onClose: () => void }) {
  const t = useWebT();
  const draft = useNewThreadDraft();
  const original = target.workspace;
  const [name, setName] = useState(original?.name ?? "");
  const [folders, setFolders] = useState(target.initialFolders);
  const [path, setPath] = useState("");
  const [error, setError] = useState("");
  const [browsing, setBrowsing] = useState(false);
  const [confirmRemoval, setConfirmRemoval] = useState(false);
  const imeFormProps = useImeSafeFormProps();
  const bridge = readGoat2DesktopBridge();
  const fallbackName = folders.map((folder) => folderNameOf(folder) || folder).join(" + ");
  const dirty = name !== (original?.name ?? "") || folders !== target.initialFolders || Boolean(path);
  function append(paths: readonly string[]) {
    setFolders((before) => uniqueWorkspaceFolders([...before, ...paths]));
    setError("");
  }
  async function browse() {
    setBrowsing(true);
    try {
      const first = folders.at(0);
      const picked = await pickDesktopFolders(first ? { initialPath: first } : undefined);
      if (picked.length) append(picked);
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : t("settings.projects.add.errPickFolder"));
    }
    setBrowsing(false);
  }
  function save() {
    const record = storeFolderWorkspace(name.trim() || fallbackName, folders, original);
    if (!record) { setError(t("newThread.groups.saveFailed")); return; }
    // Creating selects the new group. Editing a different saved group leaves this chat alone.
    if (!original || original.id === draft.namedWorkspace?.id) selectFolderWorkspace(record);
    onClose();
  }
  function remove() {
    if (!original) return;
    if (!forgetFolderWorkspace(original.id)) { setError(t("newThread.groups.saveFailed")); return; }
    if (original.id === draft.namedWorkspace?.id) selectFolderWorkspace(null);
    onClose();
  }
  return <Dialog open onOpenChange={(next) => { if (!next) onClose(); }}>
    <DialogPopup {...composerFloatingLayerProps} data-workspace-editor="" data-volatile-composer-edit={dirty ? "" : undefined}>
      <DialogHeader><DialogTitle>{confirmRemoval ? t("newThread.groups.remove") : original ? t("newThread.groups.edit") : t("newThread.groups.create")}</DialogTitle></DialogHeader>
      <DialogPanel>
        {confirmRemoval ? <p className="text-sm">{t("newThread.groups.removeConfirm", { name: original?.name ?? "" })}</p> : <>
          <label className="flex flex-col gap-1.5 text-sm font-medium">{t("newThread.groups.name")}
            <Input value={name} placeholder={fallbackName} aria-label={t("newThread.groups.name")} onChange={(event) => setName(event.target.value)} />
          </label>
          <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <span className="text-sm font-medium">{t("newThread.groups.folders")}</span>
              {(bridge?.pickFolders || bridge?.pickFolder) && <Button type="button" variant="outline" size="xs" disabled={browsing} onClick={() => void browse()}>
                <FolderIcon />{t("settings.projects.add.browse")}
              </Button>}
            </div>
            {folders.length > 0 && <ol className="max-h-52 space-y-1 overflow-y-auto">
              {folders.map((folder, i) => <li key={folder} className="flex min-w-0 items-center gap-2 rounded-md bg-muted/45 px-2.5 py-1.5">
                <FolderIcon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 flex-1 break-all text-sm">{folder}</span>
                {i === 0 ? <span className="shrink-0 text-xs text-muted-foreground">{t("newThread.groups.primary")}</span> :
                  <Button type="button" size="xs" variant="ghost" data-workspace-primary={folder} aria-label={t("newThread.groups.makePrimaryNamed", { path: folder })}
                    onClick={() => setFolders([folder, ...folders.filter((item) => item !== folder)])}>{t("newThread.groups.makePrimary")}</Button>}
                <Button type="button" size="icon-xs" variant="ghost" data-workspace-remove-folder={folder}
                  aria-label={t("newThread.groups.removeFolder", { path: folder })} onClick={() => setFolders(folders.filter((item) => item !== folder))}><XIcon /></Button>
              </li>)}
            </ol>}
            <form className="flex items-center gap-2" {...imeFormProps} onSubmit={(event) => {
              event.preventDefault();
              const entered = path.trimStart();
              if (!isAbsolutePath(entered)) { setError(t("newThread.folders.absolute")); return; }
              append([entered]);
              setPath("");
            }}>
              <Input className="min-w-0 flex-1" aria-label={t("settings.projects.add.folderAria")} placeholder={t("newThread.folders.absolute")}
                value={path} onChange={(event) => { setPath(event.target.value); setError(""); }} />
              <Button type="submit" size="sm" variant="outline" disabled={!path.trim()}>{t("providers.action.add")}</Button>
            </form>
          </div>
        </>}
        {error && <p role="alert" className="text-sm text-destructive">{error}</p>}
      </DialogPanel>
      <DialogFooter>
        {original && !confirmRemoval && <Button type="button" variant="ghost-destructive" className="sm:me-auto" onClick={() => setConfirmRemoval(true)}>{t("newThread.groups.remove")}</Button>}
        <Button type="button" variant="outline" onClick={confirmRemoval ? () => setConfirmRemoval(false) : onClose}>{t("settings.projects.add.cancel")}</Button>
        {confirmRemoval ? <Button type="button" variant="destructive" onClick={remove}>{t("providers.action.remove")}</Button> :
          <Button type="button" disabled={!folders.length || Boolean(path.trim()) || browsing} onClick={save}>{t("providers.action.save")}</Button>}
      </DialogFooter>
    </DialogPopup>
  </Dialog>;
}
