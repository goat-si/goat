// The "Import from Codex" dialog (#7315): Settings > Projects & Git opens it with its own chunk and React root.
import { useState, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import type { CodexImportProblemReason, MachineRef } from "@goat2/contracts-rs";
import "../i18n/groups/codexImport.ts";
import { Button } from "../components/ui/button";
import { Checkbox } from "../components/ui/checkbox";
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebT } from "../i18n/index.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { FallbackToastProviders } from "../V1AppRootOverlay";
import { V1Boundary } from "../V1Boundary";
import { createCodexImport, importGroups, pickedIds, type CodexImport, type ImportClient, type ImportGroup, type ImportState } from "./codexImport.ts";

const ROWS = 50;
const MUTED = "text-xs text-muted-foreground";

function problemKey(reason: CodexImportProblemReason) {
  switch (reason) {
    case "in_use": return "codexImport.problem.inUse" as const;
    case "too_large": return "codexImport.problem.tooLarge" as const;
    case "recently_deleted": return "codexImport.problem.recentlyDeleted" as const;
    case "not_written": return "codexImport.problem.notWritten" as const;
    case "not_found": return "codexImport.problem.notFound" as const;
    default: return "codexImport.problem.unreadable" as const;
  }
}

function Group({ group, picked, onPick }: {
  readonly group: ImportGroup;
  readonly picked: ReadonlySet<string>;
  readonly onPick: (ids: ReadonlyArray<string>, on: boolean) => void;
}) {
  const t = useWebT();
  const [open, setOpen] = useState(false);
  const [limit, setLimit] = useState(ROWS);
  const ids = group.threads.map((thread) => thread.id);
  const chosen = ids.filter((id) => picked.has(id)).length;
  const title = group.project?.title ?? t("codexImport.noProject");
  return (
    <section data-codex-import-group={group.project?.key ?? "none"} className="flex flex-col">
      <div className="flex items-center gap-2 py-1.5">
        <Checkbox aria-label={title} checked={chosen === ids.length} indeterminate={chosen > 0 && chosen < ids.length}
          onCheckedChange={(on) => onPick(ids, on === true)} />
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex min-w-0 flex-1 items-center gap-2 rounded-md px-1 text-left hover:bg-sidebar-row-hover">
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="truncate text-[13px] font-semibold">{title}</span>
            {group.project ? <span className={"truncate " + MUTED}>{group.project.exists ? group.project.folder : t("codexImport.folderGone")}</span> : null}
          </span>
          <span className={"shrink-0 tabular-nums " + MUTED}>{chosen}/{ids.length}</span>
        </button>
      </div>
      {open ? (
        <div className="flex flex-col pl-6">
          {group.threads.slice(0, limit).map((thread) => (
            <label key={thread.id} data-codex-import-row={thread.id} className="flex items-center gap-2 rounded-md px-1 py-1 text-[13px] hover:bg-sidebar-row-hover">
              <Checkbox checked={picked.has(thread.id)} onCheckedChange={(on) => onPick([thread.id], on === true)} />
              <span className="min-w-0 flex-1 truncate">{thread.title}</span>
              <span className={"shrink-0 " + MUTED}>{thread.archived ? t("codexImport.archived") + " · " : ""}{thread.updatedAt.slice(0, 10)}</span>
            </label>
          ))}
          {group.threads.length > limit ? (
            <button type="button" className={"self-start rounded-md p-1 hover:bg-sidebar-row-hover " + MUTED} onClick={() => setLimit(limit + ROWS)}>
              {t("codexImport.more", { count: Math.min(ROWS, group.threads.length - limit) })}
            </button>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

function Choose({ state, job }: { readonly state: ImportState; readonly job: CodexImport }) {
  const t = useWebT();
  const catalog = state.catalog;
  if (!catalog) return null;
  if (!catalog.homeFound) return <p className="text-sm text-muted-foreground">{t("codexImport.noHome")}</p>;
  const groups = importGroups(state);
  const shown = groups.flatMap((group) => group.threads.map((thread) => thread.id));
  const chosen = shown.filter((id) => state.picked.has(id)).length;
  const left = catalog.leftOut;
  const leftOut = left.subagents + left.automated + left.otherApps + left.unreadable;
  const inGoat = catalog.alreadyImported + left.inGoat;
  return (
    <>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[13px]">
        <label className="flex items-center gap-2">
          <Checkbox checked={shown.length > 0 && chosen === shown.length} indeterminate={chosen > 0 && chosen < shown.length}
            disabled={shown.length === 0} onCheckedChange={(on) => job.pick(shown, on === true)} />
          {t("codexImport.selectAll")}
        </label>
        <label className="flex items-center gap-2">
          <Checkbox data-codex-import-archived="" checked={state.showArchived} onCheckedChange={(on) => job.setShowArchived(on === true)} />
          {t("codexImport.showArchived")}
        </label>
      </div>
      <div className="flex max-h-[42vh] flex-col overflow-y-auto">
        {groups.length === 0 ? <p className="py-2 text-sm text-muted-foreground">{t(state.threads.length === 0 ? "codexImport.empty" : "codexImport.onlyArchived")}</p> : null}
        {groups.map((group) => <Group key={group.project?.key ?? ""} group={group} picked={state.picked} onPick={job.pick} />)}
        {catalog.next ? (
          <Button variant="outline" size="sm" className="my-2 self-start" disabled={state.loadingOlder} onClick={() => void job.loadOlder()}>
            {t(state.loadingOlder ? "codexImport.loading" : "codexImport.older")}
          </Button>
        ) : null}
      </div>
      <p className={MUTED}>
        {[
          inGoat > 0 ? t("codexImport.alreadyHere", { count: inGoat }) : null,
          catalog.recentlyDeleted > 0 ? t("codexImport.recentlyDeleted", { count: catalog.recentlyDeleted }) : null,
          leftOut > 0 ? t("codexImport.leftOut", { count: leftOut }) : null,
        ].filter((line) => line !== null).join(" ")}
      </p>
      <p className={MUTED}>{t("codexImport.note")}</p>
    </>
  );
}

function Result({ state }: { readonly state: ImportState }) {
  const t = useWebT();
  const { totals } = state;
  return (
    <ul data-codex-import-result="" className="flex flex-col gap-1 text-[13px]">
      <li className="font-semibold">{t("codexImport.done", { count: totals.imported })}</li>
      {totals.projectsCreated > 0 ? <li>{t("codexImport.doneProjects", { count: totals.projectsCreated })}</li> : null}
      {totals.alreadyPresent > 0 ? <li>{t("codexImport.alreadyHere", { count: totals.alreadyPresent })}</li> : null}
      {[...totals.problems].map(([reason, count]) => <li key={reason} className="text-muted-foreground">{t(problemKey(reason), { count })}</li>)}
      {state.stopped ? <li className="text-muted-foreground">{t("codexImport.stopped")}</li> : null}
    </ul>
  );
}

export function CodexImportDialog({ job, machineName, onClose }: {
  readonly job: CodexImport;
  readonly machineName: string | null;
  readonly onClose: () => void;
}) {
  const t = useWebT();
  const state = useSyncExternalStore(job.subscribe, job.getState, job.getState);
  const count = pickedIds(state).length;
  const importing = state.phase === "importing";
  const { done, total } = state.progress;
  return (
    // Closing while it imports ends the import after the running batch; what came over stays.
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup data-codex-import={state.phase} className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{machineName ? t("codexImport.titleOn", { machine: machineName }) : t("codexImport.title")}</DialogTitle>
          <DialogDescription>{t("codexImport.lead")}</DialogDescription>
        </DialogHeader>
        <DialogPanel className="flex min-h-0 flex-col gap-3">
          {state.phase === "loading" ? <p role="status" className="text-sm text-muted-foreground">{t("codexImport.loading")}</p> : null}
          {state.phase === "choose" ? <Choose state={state} job={job} /> : null}
          {importing ? (
            <div role="status" className="flex flex-col gap-2 text-[13px]">
              <span className="tabular-nums">{t("codexImport.importing", { done, total })}</span>
              <progress className="w-full" max={total} value={done} aria-label={t("codexImport.title")} />
            </div>
          ) : null}
          {state.phase === "done" || (state.phase === "failed" && total > 0) ? <Result state={state} /> : null}
          {state.phase === "failed" || state.error ? (
            <p role="alert" className="text-sm text-destructive-foreground">
              {state.error ? localizeHostError(state.error) : t(total > 0 ? "codexImport.importFailed" : "codexImport.failed")}
            </p>
          ) : null}
        </DialogPanel>
        <DialogFooter>
          {importing ? <Button variant="outline" onClick={job.stop}>{t("codexImport.stop")}</Button> : <Button variant="outline" onClick={onClose}>{t("codexImport.close")}</Button>}
          {state.phase === "failed" || (state.phase === "done" && state.stopped) ? <Button onClick={() => void job.load()}>{t("codexImport.again")}</Button> : null}
          {state.phase === "choose" ? <Button data-codex-import-run="" disabled={count === 0} onClick={() => void job.run()}>{t("codexImport.run", { count })}</Button> : null}
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}

let closeOpen: (() => void) | null = null;

export function openCodexImport(client: ImportClient, machine: MachineRef | null): void {
  closeOpen?.();
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  const element = document.createElement("div");
  document.body.append(element);
  const root = createRoot(element);
  const job = createCodexImport(client, machine);
  const close = () => {
    if (closeOpen !== close) return;
    closeOpen = null;
    job.stop();
    root.unmount();
    element.remove();
    if (opener?.isConnected) opener.focus();
  };
  closeOpen = close;
  root.render(
    <V1Boundary>
      <AppAtomRegistryProvider>
        <FallbackToastProviders>
          <CodexImportDialog job={job} machineName={machine?.name ?? null} onClose={close} />
        </FallbackToastProviders>
      </AppAtomRegistryProvider>
    </V1Boundary>,
  );
  void job.load();
}
