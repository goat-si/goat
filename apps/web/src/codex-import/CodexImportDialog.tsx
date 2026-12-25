// The "Import from Codex" dialog (#7315): Settings > Projects & Git opens it with its own chunk and React root.
import { useRef, useState, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import type { CodexImportProblemReason, MachineRef } from "@goat2/contracts-rs";
import "../i18n/groups/codexImport.ts";
import { Button } from "../components/ui/button";
import { Checkbox } from "../components/ui/checkbox";
import { Dialog, DialogAction, DialogDescription, DialogFooter, DialogHeader, DialogPopup, DialogTitle } from "../components/ui/dialog";
import { ScrollArea } from "../components/ui/scroll-area";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useWebLocale, useWebT } from "../i18n/index.ts";
import { ChevronRightIcon } from "../lib/solar";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { FallbackToastProviders } from "../V1AppRootOverlay";
import { V1Boundary } from "../V1Boundary";
import { createCodexImport, importGroups, pickedIds, type CodexImport, type ImportClient, type ImportGroup, type ImportState } from "./codexImport.ts";

const ROWS = 50;
const MUTED = "text-xs text-muted-foreground";
const HOVER = "rounded-md hover:bg-sidebar-row-hover";

function problemKey(reason: CodexImportProblemReason) {
  switch (reason) {
    case "in_use": return "codexImport.problem.inUse" as const;
    case "too_large": return "codexImport.problem.tooLarge" as const;
    case "recently_deleted": return "codexImport.problem.recentlyDeleted" as const;
    case "folder_not_responding": return "codexImport.problem.folderNotResponding" as const;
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
  const day = uiDateTimeFormat({ dateStyle: "medium" }, useWebLocale());
  const [open, setOpen] = useState(false);
  const [limit, setLimit] = useState(ROWS);
  const ids = group.threads.map((thread) => thread.id);
  const chosen = ids.filter((id) => picked.has(id)).length;
  const title = group.project?.title ?? t("codexImport.noProject");
  return (
    <section data-codex-import-group={group.project?.key ?? "none"} className="flex flex-col">
      <div className="flex items-center gap-2.5">
        <Checkbox aria-label={title} checked={chosen === ids.length} indeterminate={chosen > 0 && chosen < ids.length}
          onCheckedChange={(on) => onPick(ids, on === true)} />
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className={"flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left " + HOVER}>
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="truncate text-[13px] font-semibold">{title}</span>
            {group.project ? <span className={"truncate " + MUTED}>{group.project.exists ? group.project.folder : t("codexImport.folderGone")}</span> : null}
          </span>
          <span className={"shrink-0 tabular-nums " + MUTED}>{chosen}/{ids.length}</span>
          <ChevronRightIcon aria-hidden="true" className={"size-3 shrink-0 text-muted-foreground " + (open ? "rotate-90" : "")} />
        </button>
      </div>
      {open ? (
        <div className="flex flex-col pb-1 ps-6.5">
          {group.threads.slice(0, limit).map((thread) => (
            <label key={thread.id} data-codex-import-row={thread.id} className={"flex items-start gap-2.5 px-2 py-1 text-[13px] " + HOVER}>
              <Checkbox className="mt-0.5" checked={picked.has(thread.id)} onCheckedChange={(on) => onPick([thread.id], on === true)} />
              <span className="line-clamp-2 min-w-0 flex-1 wrap-anywhere">{thread.title}</span>
              <span className={"shrink-0 pt-0.5 tabular-nums " + MUTED}>{thread.archived ? t("codexImport.archived") + " · " : ""}{day.format(new Date(thread.updatedAt))}</span>
            </label>
          ))}
          {group.threads.length > limit ? (
            <button type="button" className={"self-start p-2 " + HOVER + " " + MUTED} onClick={() => setLimit(limit + ROWS)}>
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
  if (!catalog.homeFound) return <p className="px-5 text-sm text-muted-foreground">{t("codexImport.noHome")}</p>;
  const groups = importGroups(state);
  const shown = groups.flatMap((group) => group.threads.map((thread) => thread.id));
  const chosen = shown.filter((id) => state.picked.has(id)).length;
  const left = catalog.leftOut;
  const leftOut = left.subagents + left.automated + left.otherApps + left.unreadable;
  const inGoat = catalog.alreadyImported + left.inGoat;
  const counts = [
    inGoat > 0 ? t("codexImport.alreadyHere", { count: inGoat }) : null,
    catalog.recentlyDeleted > 0 ? t("codexImport.recentlyDeleted", { count: catalog.recentlyDeleted }) : null,
    leftOut > 0 ? t("codexImport.leftOut", { count: leftOut }) : null,
  ].filter((line) => line !== null).join(" ");
  return (
    <>
      <div className="flex flex-wrap items-center gap-x-5 gap-y-1 px-5 text-[13px]">
        <label className="flex items-center gap-2.5">
          <Checkbox data-codex-import-all="" checked={shown.length > 0 && chosen === shown.length} indeterminate={chosen > 0 && chosen < shown.length}
            disabled={shown.length === 0} onCheckedChange={(on) => job.pick(shown, on === true)} />
          {t("codexImport.selectAll")}
        </label>
        <label className="flex items-center gap-2.5">
          <Checkbox data-codex-import-archived="" checked={state.showArchived} onCheckedChange={(on) => job.setShowArchived(on === true)} />
          {t("codexImport.showArchived")}
        </label>
      </div>
      <div className="min-h-0 flex-1">
        <ScrollArea scrollFade>
          <div className="flex flex-col px-5 py-1">
            {groups.length === 0 ? <p className="py-2 text-sm text-muted-foreground">{t(state.threads.length === 0 ? "codexImport.empty" : "codexImport.onlyArchived")}</p> : null}
            {groups.map((group) => <Group key={group.project?.key ?? ""} group={group} picked={state.picked} onPick={job.pick} />)}
            {catalog.next ? (
              <Button variant="outline" size="sm" className="my-2 self-start" disabled={state.loadingOlder} onClick={() => void job.loadOlder()}>
                {t(state.loadingOlder ? "codexImport.loading" : "codexImport.older")}
              </Button>
            ) : null}
          </div>
        </ScrollArea>
      </div>
      <div className={"flex flex-col gap-1 px-5 " + MUTED}>
        {counts ? <p>{counts}</p> : null}
        <p>{t("codexImport.note")}</p>
      </div>
    </>
  );
}

function Progress({ state }: { readonly state: ImportState }) {
  const t = useWebT();
  const { done, total } = state.progress;
  const line = t("codexImport.importing", { done, total });
  return (
    <div className="flex flex-col gap-2 px-5 text-[13px]">
      <span role="status" className="tabular-nums">{line}</span>
      <div role="progressbar" aria-label={t("codexImport.title")} aria-valuemin={0} aria-valuemax={total} aria-valuenow={done} aria-valuetext={line}
        className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
        <div className="h-full rounded-full bg-foreground transition-[width] duration-150 ease-out motion-reduce:transition-none" style={{ width: (done / total) * 100 + "%" }} />
      </div>
    </div>
  );
}

function Result({ state }: { readonly state: ImportState }) {
  const t = useWebT();
  const { totals } = state;
  return (
    <ul data-codex-import-result="" className="flex flex-col gap-1 px-5 text-[13px]">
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
  const { phase, progress: { total } } = state;
  const importing = phase === "importing";
  const count = importing ? total : pickedIds(state).length;
  const failed = phase === "failed" || state.olderFailed;
  const leave = useRef<HTMLButtonElement>(null);
  // The other button is disabled while it works, so the keyboard goes to the one that is not.
  const start = (work: () => Promise<void>) => { leave.current?.focus(); void work(); };
  return (
    // Closing while it imports ends the import after the running batch; what came over stays.
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup data-codex-import={phase} className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{machineName ? t("codexImport.titleOn", { machine: machineName }) : t("codexImport.title")}</DialogTitle>
          <DialogDescription>{t("codexImport.lead")}</DialogDescription>
        </DialogHeader>
        {/* One height in every state, so nothing moves under the pointer. */}
        <div className="flex h-[min(26rem,56vh)] min-h-0 flex-col gap-3 pb-4" aria-busy={phase === "loading" || importing}>
          {failed ? (
            <p role="alert" className="px-5 text-sm text-destructive-foreground">
              {state.error ? localizeHostError(state.error) : t(total > 0 ? "codexImport.importFailed" : "codexImport.failed")}
            </p>
          ) : null}
          {phase === "loading" ? <p role="status" className="px-5 text-sm text-muted-foreground">{t("codexImport.loading")}</p> : null}
          {phase === "choose" ? <Choose state={state} job={job} /> : null}
          {importing ? <Progress state={state} /> : null}
          {phase === "done" || (phase === "failed" && total > 0) ? <Result state={state} /> : null}
        </div>
        <DialogFooter>
          <DialogAction ref={leave} variant="outline" aria-disabled={state.stopping || undefined} onClick={importing ? job.stop : onClose}>
            {t(importing ? "codexImport.stop" : "codexImport.close")}
          </DialogAction>
          {phase === "done" || phase === "failed" ? <Button onClick={() => start(job.load)}>{t("codexImport.again")}</Button> : (
            <Button data-codex-import-run="" disabled={phase !== "choose" || count === 0} onClick={() => start(job.run)}>{t("codexImport.run", { count })}</Button>
          )}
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
