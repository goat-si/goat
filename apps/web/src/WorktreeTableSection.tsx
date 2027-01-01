// GOAT 2 inventory: v1 settingsLayout.tsx:206,306; DiskUsageSettings.tsx:174-185 list classes;
// ui/badge.tsx:46, ui/button.tsx:79, ui/alert-dialog.tsx:17-147 @ 916b5ccc1b2.
import "./i18n/groups/settings.ts";
import { useRef, useState, useSyncExternalStore } from "react";
import { useGT, useLocale } from "gt-react";
import type { WorktreeInventoryRow } from "@goat2/contracts-rs";
import { HintTooltip } from "./HintTooltip.tsx";
import { useOptionalHostClient } from "./host/HostProvider";
import { useWebT, type WebTranslationKey } from "./i18n/index.ts";
import { SettingsRow, SettingsSection } from "./components/settings/settingsLayout";
import { storageRelativeTime } from "./components/settings/DiskUsageSettings.logic";
import { formatBytes } from "./lib/formatBytes";
import { StatusPill } from "./settings/projects/styles.tsx";
import { Button } from "./components/ui/button";
import { AlertDialog, AlertDialogPopup, AlertDialogHeader, AlertDialogTitle, AlertDialogDescription, AlertDialogFooter } from "./components/ui/alert-dialog";
import { useWorktreeInventory, type WorktreeRefusal } from "./worktreeInventory";
import { restoreWorkspace } from "./workspaceRestore";
import { useSettingsMachineScope } from "./settings/settingsScopeContext.ts";
import type { HostClient } from "./host/client";
import { useNowMinute } from "./hooks/useNowMinute.ts";

const refusalKey = {
  busy: "settings.storage.worktrees.refusal.busy", main_checkout: "settings.storage.worktrees.refusal.mainCheckout",
  project_folder: "settings.storage.worktrees.refusal.projectFolder", unsaved_work: "settings.storage.worktrees.refusal.unsavedWork",
  in_use: "settings.storage.worktrees.refusal.inUse", not_a_worktree: "settings.storage.worktrees.refusal.notAWorktree",
  default_branch: "settings.storage.worktrees.refusal.defaultBranch",
} as const satisfies Record<WorktreeRefusal, WebTranslationKey>;

/** The removal confirmation's text, true to what the host does (#5739): a worktree no thread uses cannot be restored
 * from a thread (remove_host.rs snapshots it under the thread segment "worktree"); a missing one has no folder to move
 * or snapshot, so only Git's records go (remove_host.rs prunes; its unheld commits are not saved); a forced removal
 * with no uncommitted change was refused for commits no branch or remote holds (inventory_core.rs unsaved_work). */
export function removalDescription(row: WorktreeInventoryRow, force: boolean, t: ReturnType<typeof useWebT>): string {
  const linked = row.threads.length > 0;
  if (row.missing) return t(force ? "settings.storage.worktrees.confirmMissingUnsaved" : "settings.storage.worktrees.confirmMissing", { path: row.path });
  if (!force) return t(linked ? "common.storageWorktreesConfirmDescription" : "settings.storage.worktrees.confirmDescriptionNoThread", { path: row.path });
  if (row.dirtyCount === 0) return t(linked ? "settings.storage.worktrees.confirmUnheldCommits" : "settings.storage.worktrees.confirmUnheldCommitsNoThread");
  if (row.dirtyCount === null) return t(linked ? "settings.storage.worktrees.confirmDirty" : "settings.storage.worktrees.confirmDirtyNoThread");
  const key = linked ? "settings.storage.worktrees.confirmDirtyCount" : "settings.storage.worktrees.confirmDirtyCountNoThread";
  return t(key, { count: row.dirtyCount });
}

/** P5-09: more .dSYM bundles than this in a worktree's target/ means a dev build writes debug info (AGENTS.md section 1). */
export const DSYM_WARNING_THRESHOLD = 50;

type InventoryActions = {
  readonly remove: ReturnType<typeof useWorktreeInventory>["remove"];
  readonly cleanBuild: ReturnType<typeof useWorktreeInventory>["cleanBuild"];
  readonly refresh: ReturnType<typeof useWorktreeInventory>["refresh"];
  readonly client: HostClient;
  readonly t: ReturnType<typeof useWebT>;
  readonly setPending: (path: string | null) => void;
  readonly setConfirmation: (confirmation: { row: WorktreeInventoryRow; force: boolean } | null) => void;
  readonly setCleanConfirmation: (row: WorktreeInventoryRow | null) => void;
  readonly setErrors: (update: (previous: Record<string, string>) => Record<string, string>) => void;
  readonly setNotices: (update: (previous: Record<string, string>) => Record<string, string>) => void;
  readonly setRemovalUnavailable: (value: boolean) => void;
  readonly fail: (path: string, error: unknown) => void;
};

// React Compiler cannot compile a component holding try/finally, so both row actions run in module functions.
async function removeInventoryRow(row: WorktreeInventoryRow, force: boolean, { remove, refresh, t, setPending, setConfirmation, setErrors, setRemovalUnavailable, fail }: InventoryActions) {
  setConfirmation(null); setPending(row.path);
  setErrors(previous => ({ ...previous, [row.path]: "" }));
  try {
    const result = await remove({ path: row.path }, force ? { force: true } : {});
    if (result.ok) await refresh();
    else if (result.error.reason === "not_available") setRemovalUnavailable(true);
    else if (result.reason === "unsaved_work" && !force) setConfirmation({ row, force: true });
    else setErrors(previous => ({ ...previous, [row.path]: result.reason === "other" ? result.error.message : t(refusalKey[result.reason]) }));
  } catch (error) { fail(row.path, error); }
  finally { setPending(null); }
}

async function restoreInventoryRow(row: WorktreeInventoryRow, threadId: string, { client, refresh, setPending, setErrors, fail }: InventoryActions) {
  setPending(row.path); setErrors(previous => ({ ...previous, [row.path]: "" }));
  try {
    await restoreWorkspace({ status: id => client.getThreadWorkspaceStatus(id), restore: (id, mode) => client.restoreThreadWorkspace(id, mode) }, threadId, "restore");
    await refresh();
  } catch (error) { fail(row.path, error); }
  finally { setPending(null); }
}

async function cleanBuildRow(row: WorktreeInventoryRow, { cleanBuild, refresh, t, setPending, setCleanConfirmation, setErrors, setNotices, fail }: InventoryActions) {
  setCleanConfirmation(null); setPending(row.path);
  setErrors(previous => ({ ...previous, [row.path]: "" })); setNotices(previous => ({ ...previous, [row.path]: "" }));
  try {
    const result = await cleanBuild(row.path);
    if (!result.ok) {
      setErrors(previous => ({ ...previous, [row.path]: result.reason === "other" ? result.error.message : t(refusalKey[result.reason]) }));
      return;
    }
    const { bytesFreed, notes } = result.value;
    const done = bytesFreed === null ? t("settings.storage.worktrees.cleanBuildDoneUnmeasured") : t("settings.storage.worktrees.cleanBuildDone", { size: formatBytes(bytesFreed) });
    setNotices(previous => ({ ...previous, [row.path]: notes.length > 0 ? `${done} · ${t("settings.storage.worktrees.cleanBuildKept", { notes: notes.join("; ") })}` : done }));
    await refresh();
  } catch (error) { fail(row.path, error); }
  finally { setPending(null); }
}

function Inventory({ client, removalUnavailable, setRemovalUnavailable }: { client: HostClient; removalUnavailable: boolean; setRemovalUnavailable: (value: boolean) => void }) {
  const gt = useGT();
  const t = useWebT();
  const locale = useLocale();
  const { state, refresh, remove, cleanBuild } = useWorktreeInventory(client);
  const [confirmation, setConfirmation] = useState<{ row: WorktreeInventoryRow; force: boolean } | null>(null);
  const [cleanConfirmation, setCleanConfirmation] = useState<WorktreeInventoryRow | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [notices, setNotices] = useState<Record<string, string>>({});
  const [copiedPath, setCopiedPath] = useState<string | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const [sectionCleanupRef] = useState(
    () => (node: HTMLElement | null) => {
      if (!node) return;
      return () => {
        if (copyTimerRef.current !== null) {
          clearTimeout(copyTimerRef.current);
          copyTimerRef.current = null;
        }
      };
    },
  );
  const copyRowPath = (path: string) => {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) {
      setErrors((previous) => ({ ...previous, [path]: t("sidebar.workspace.copyPathFailed") }));
      return;
    }
    void navigator.clipboard
      .writeText(path)
      .then(() => {
        setCopiedPath(path);
        const copyErr = t("sidebar.workspace.copyPathFailed");
        setErrors((previous) => {
          if (previous[path] !== copyErr) return previous;
          const next = { ...previous };
          delete next[path];
          return next;
        });
        if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
        copyTimerRef.current = setTimeout(() => {
          copyTimerRef.current = null;
          setCopiedPath((curr) => (curr === path ? null : curr));
        }, 1500);
      })
      .catch(() => {
        setCopiedPath(null);
        setErrors((previous) => ({ ...previous, [path]: t("sidebar.workspace.copyPathFailed") }));
      });
  };
  const fail = (path: string, error: unknown) => setErrors(previous => ({ ...previous, [path]: error instanceof Error ? error.message : String(error) }));
  const actions: InventoryActions = { remove, cleanBuild, refresh, client, t, setPending, setConfirmation, setCleanConfirmation, setErrors, setNotices, setRemovalUnavailable, fail };
  const removeRow = (row: WorktreeInventoryRow, force: boolean) => removeInventoryRow(row, force, actions);
  const restoreRow = (row: WorktreeInventoryRow, threadId: string) => restoreInventoryRow(row, threadId, actions);
  const cleanRow = (row: WorktreeInventoryRow) => cleanBuildRow(row, actions);
  const folderList = (row: WorktreeInventoryRow) => (row.buildArtifacts?.folders ?? []).map(folder => `${folder}/`).join(", ");
  // Relative times follow the subscribed minute tick, so they move on while the table stays open.
  const nowMs = Date.parse(`${useNowMinute()}:00.000Z`);
  if (state.status === "unavailable" || state.status === "loading") return null;
  const inventory = state.status === "ready" ? state.inventory : null;
  return <>
    <span ref={sectionCleanupRef} hidden />
    <SettingsSection title={t("settings.storage.worktrees.title")} headerAction={<Button size="xs" variant="outline" onClick={() => void refresh()}>{gt("Refresh")}</Button>}>
    {state.status === "error" && <SettingsRow title={t("settings.storage.worktrees.loadError")} status={<span role="alert">{state.message}</span>} />}
    {inventory?.worktrees.length === 0 && <SettingsRow title={t("settings.storage.worktrees.empty")} />}
    {inventory?.worktrees.map(row => {
      const busy = row.threads.some(thread => thread.busy);
      const thread = row.threads[0];
      const artifacts = row.buildArtifacts;
      const dsymWarning = artifacts !== undefined && artifacts.dsymCount > DSYM_WARNING_THRESHOLD;
      const metaTags: Array<{ readonly text: string; readonly tone: "danger" | "warn" | "muted" }> = [];
      if (row.main) metaTags.push({ text: t("settings.storage.worktrees.badgeMain"), tone: "muted" });
      if (row.missing) metaTags.push({ text: t("settings.storage.worktrees.badgeMissing"), tone: "danger" });
      if (busy) metaTags.push({ text: t("settings.storage.worktrees.badgeBusy"), tone: "muted" });
      if (row.dirtyCount !== null && row.dirtyCount > 0) metaTags.push({ text: t("settings.storage.worktrees.badgeUncommitted", { count: row.dirtyCount }), tone: "warn" });
      if (row.aheadCount !== null && row.aheadCount > 0) metaTags.push({ text: t("settings.storage.worktrees.badgeUnpushed", { count: row.aheadCount }), tone: "warn" });
      if (!row.managed) metaTags.push({ text: t("settings.storage.worktrees.badgeManual"), tone: "muted" });
      return <SettingsRow key={row.path} data-worktree-path={row.path} title={row.branch ?? t("settings.storage.worktrees.detached")} status={errors[row.path] ? <span role="alert">{errors[row.path]}</span> : notices[row.path] ? <span role="status">{notices[row.path]}</span> : undefined} control={<div className="flex flex-wrap gap-2">
        {row.missing && thread && <Button size="xs" variant="outline" disabled={pending !== null} onClick={() => void restoreRow(row, thread.threadId)}>{t("settings.storage.worktrees.restore")}</Button>}
        {!removalUnavailable && !row.main && !busy && <Button size="xs" variant="outline" disabled={pending !== null} onClick={() => setConfirmation({ row, force: false })}>{gt("Remove")}</Button>}
        {client.cleanWorktreeBuildArtifacts !== undefined && !row.main && !busy && artifacts !== undefined && artifacts.folders.length > 0 && <Button size="xs" variant="outline" data-clean-build disabled={pending !== null} onClick={() => setCleanConfirmation(row)}>{t("settings.storage.worktrees.cleanBuild")}</Button>}
      </div>}>
        <div className="space-y-1 pb-2 text-xs text-muted-foreground">
          <div className="flex min-w-0 items-center gap-1.5">
            <HintTooltip label={row.path}>
              <code data-worktree-path-text="" className="min-w-0 truncate font-mono text-xs text-muted-foreground">{row.path}</code>
            </HintTooltip>
            <Button size="xs" variant="ghost" data-worktree-copy-path="" onClick={() => copyRowPath(row.path)}>
              {copiedPath === row.path ? t("common.machinesDetailsCopied") : gt("Copy")}
            </Button>
          </div>
          <p className="tabular-nums">{row.threads.map(item => item.title).join(", ") || t("settings.storage.worktrees.noThreads")} · {row.sizeBytes === null ? "–" : formatBytes(row.sizeBytes)}{row.lastUsedAt !== null && <> · {storageRelativeTime(row.lastUsedAt, locale, nowMs)}</>}</p>
          {artifacts !== undefined && artifacts.folders.length > 0 && <p data-build-output className="tabular-nums">{t("settings.storage.worktrees.buildOutput", { size: artifacts.bytes === null ? "–" : formatBytes(artifacts.bytes), folders: folderList(row) })}</p>}
          {(metaTags.length > 0 || dsymWarning) && (
            <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
              {metaTags.map((tag, idx) => (
                <span key={tag.text} className="inline-flex items-center gap-2">
                  {idx > 0 ? <span aria-hidden="true" className="text-muted-foreground">·</span> : null}
                  <span className={tag.tone === "danger" ? "font-semibold text-destructive" : tag.tone === "warn" ? "font-semibold text-foreground" : "text-muted-foreground"}>
                    {tag.text}
                  </span>
                </span>
              ))}
              {dsymWarning && <StatusPill dot tone="warn" data-dsym-warning="" label={t("settings.storage.worktrees.badgeDsym", { count: artifacts.dsymCount })} />}
            </div>
          )}
          {dsymWarning && <p>{t("settings.storage.worktrees.dsymWarning", { threshold: DSYM_WARNING_THRESHOLD })}</p>}
          {row.cleanup?.planned && <p>{row.cleanup.reason}</p>}
        </div>
      </SettingsRow>;
    })}
    {removalUnavailable && <SettingsRow title={<span className="text-muted-foreground">{t("settings.storage.worktrees.removalUnavailable")}</span>} />}
    {inventory && inventory.snapshots.length > 0 && <SettingsRow title={t("settings.storage.worktrees.snapshots")}><ul className="flex flex-col gap-0.5 pb-2 text-xs text-muted-foreground">{inventory.snapshots.map(snapshot => <li key={snapshot.snapshotRef} className="flex min-w-0 flex-wrap items-center gap-2"><span className="min-w-0 flex-1 truncate">{snapshot.branch ?? t("settings.storage.worktrees.detached")} · {inventory.worktrees.flatMap(row => row.threads).find(thread => thread.threadId === snapshot.threadId)?.title ?? snapshot.threadId}</span><span>{t("settings.storage.worktrees.snapshotTaken", { time: storageRelativeTime(snapshot.createdAt, locale, nowMs) })}</span><span>{snapshot.restoredAt ? t("settings.storage.worktrees.snapshotRestored", { time: storageRelativeTime(snapshot.restoredAt, locale, nowMs) }) : t("settings.storage.worktrees.notRestored")}</span></li>)}</ul></SettingsRow>}
    {inventory?.truncated && <SettingsRow title={<span className="text-muted-foreground">{t("settings.storage.worktrees.truncated")}</span>} />}
    {/* The second warning is a dialog of its own: it opens with its focus on Cancel, so the Enter that answered the first one cannot answer it too. */}
    {[false, true].map(force => <RemoveWorktreeDialog key={String(force)} row={confirmation?.force === force ? confirmation.row : null} force={force} onCancel={() => setConfirmation(null)} onRemove={row => void removeRow(row, force)} />)}
    <AlertDialog open={cleanConfirmation !== null} onOpenChange={open => { if (!open) setCleanConfirmation(null); }}>
      <AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{t("settings.storage.worktrees.cleanBuildTitle")}</AlertDialogTitle><AlertDialogDescription>{t("settings.storage.worktrees.cleanBuildDescription", { folders: cleanConfirmation ? folderList(cleanConfirmation) : "", path: cleanConfirmation?.path ?? "" })}</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" onClick={() => setCleanConfirmation(null)}>{gt("Cancel")}</Button><Button variant="destructive" onClick={() => { if (cleanConfirmation) void cleanRow(cleanConfirmation); }}>{t("settings.storage.worktrees.cleanBuildAction")}</Button></AlertDialogFooter></AlertDialogPopup>
    </AlertDialog>
  </SettingsSection>
  </>;
}

function RemoveWorktreeDialog({ row, force, onCancel, onRemove }: { row: WorktreeInventoryRow | null; force: boolean; onCancel: () => void; onRemove: (row: WorktreeInventoryRow) => void }) {
  const gt = useGT();
  const t = useWebT();
  return <AlertDialog open={row !== null} onOpenChange={open => { if (!open) onCancel(); }}>
    <AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{force ? t("settings.storage.worktrees.confirmForceTitle") : t("common.storageWorktreesConfirmTitle")}</AlertDialogTitle><AlertDialogDescription>{row ? removalDescription(row, force, t) : null}</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" onClick={onCancel}>{gt("Cancel")}</Button><Button variant="destructive" onClick={() => { if (row) onRemove(row); }}>{force ? t("settings.storage.worktrees.confirmForceAction") : gt("Remove")}</Button></AlertDialogFooter></AlertDialogPopup>
  </AlertDialog>;
}

function ConnectedInventory({ client }: { client: HostClient }) {
  const [removalUnavailable, setRemovalUnavailable] = useState(false);
  const readOpen = () => client.getSnapshot().connection === "open";
  const open = useSyncExternalStore(client.subscribeConnection ?? client.subscribe, readOpen, readOpen);
  return open ? <Inventory client={client} removalUnavailable={removalUnavailable} setRemovalUnavailable={setRemovalUnavailable} /> : null;
}

export function V1WorktreeTableSection() {
  const client = useOptionalHostClient();
  const scopeCtx = useSettingsMachineScope();
  const activeScope = scopeCtx?.scope ?? null;
  const localAllowed =
    activeScope === null ||
    (activeScope.kind === "environment" && activeScope.isLocal) ||
    (activeScope.kind === "all" && activeScope.localMachine !== null && activeScope.localMachine.online);
  return client && localAllowed ? <ConnectedInventory client={client} /> : null;
}
