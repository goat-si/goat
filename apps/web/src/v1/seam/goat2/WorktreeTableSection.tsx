// GOAT 2 inventory: v1 settingsLayout.tsx:206,306; DiskUsageSettings.tsx:174-185 list classes;
// ui/badge.tsx:46, ui/button.tsx:79, ui/alert-dialog.tsx:17-147 @ 916b5ccc1b2.
import { useRef, useState, useSyncExternalStore } from "react";
import { msg, useGT, useLocale, useMessages } from "gt-react";
import type { WorktreeInventoryRow } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../../../host/HostProvider";
import { SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { storageRelativeTime } from "../../components/settings/DiskUsageSettings.logic";
import { formatBytes } from "../../lib/formatBytes";
import { Badge } from "../../components/ui/badge";
import { Button } from "../../components/ui/button";
import { AlertDialog, AlertDialogPopup, AlertDialogHeader, AlertDialogTitle, AlertDialogDescription, AlertDialogFooter } from "../../components/ui/alert-dialog";
import { useWorktreeInventory, type WorktreeRefusal } from "./worktreeInventory";
import { restoreWorkspace } from "./workspaceRestore";
import type { HostClient } from "../../../host/client";

const refusalText = {
  busy: msg("A thread is using this worktree."), main_checkout: msg("The main checkout cannot be removed."),
  project_folder: msg("The project folder cannot be removed."), unsaved_work: msg("This worktree has unsaved work."),
  in_use: msg("This worktree is in use."), not_a_worktree: msg("This folder is no longer a worktree."),
  default_branch: msg("The default branch cannot be deleted."),
} satisfies Record<WorktreeRefusal, unknown>;

function Inventory({ client, removalUnavailable, setRemovalUnavailable }: { client: HostClient; removalUnavailable: boolean; setRemovalUnavailable: (value: boolean) => void }) {
  const gt = useGT();
  const m = useMessages();
  const locale = useLocale();
  const { state, refresh, remove } = useWorktreeInventory(client);
  const [confirmation, setConfirmation] = useState<{ row: WorktreeInventoryRow; force: boolean } | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const pendingRef = useRef(false);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const fail = (path: string, error: unknown) => setErrors(previous => ({ ...previous, [path]: error instanceof Error ? error.message : String(error) }));
  const removeRow = async (row: WorktreeInventoryRow, force: boolean) => {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setConfirmation(null); setPending(row.path);
    setErrors(previous => ({ ...previous, [row.path]: "" }));
    try {
      const result = await remove({ path: row.path }, force ? { force: true } : {});
      if (result.ok) await refresh();
      else if (result.error.reason === "not_available") setRemovalUnavailable(true);
      else if (result.reason === "unsaved_work" && !force) setConfirmation({ row, force: true });
      else setErrors(previous => ({ ...previous, [row.path]: result.reason === "other" ? result.error.message : m(refusalText[result.reason]) }));
    } catch (error) { fail(row.path, error); }
    finally { pendingRef.current = false; setPending(null); }
  };
  const restoreRow = async (row: WorktreeInventoryRow, threadId: string) => {
    setPending(row.path); setErrors(previous => ({ ...previous, [row.path]: "" }));
    try {
      await restoreWorkspace({ status: id => client.getThreadWorkspaceStatus(id), restore: (id, mode) => client.restoreThreadWorkspace(id, mode) }, threadId, "restore");
      await refresh();
    } catch (error) { fail(row.path, error); }
    finally { setPending(null); }
  };
  if (state.status === "unavailable" || state.status === "loading") return null;
  const inventory = state.status === "ready" ? state.inventory : null;
  return <SettingsSection title={gt("Worktrees on this Mac")} headerAction={<Button size="xs" variant="outline" onClick={() => void refresh()}>{gt("Refresh")}</Button>}>
    {state.status === "error" && <SettingsRow title={gt("Could not load worktrees")} status={<span role="alert">{state.message}</span>} />}
    {inventory?.worktrees.length === 0 && <SettingsRow title={gt("No worktrees found")} />}
    {inventory?.worktrees.map(row => {
      const busy = row.threads.some(thread => thread.busy);
      const thread = row.threads[0];
      const badges = [row.main && gt("Main checkout"), row.missing && gt("Missing"), busy && gt("Busy"), row.dirtyCount !== null && row.dirtyCount > 0 && gt("{count} uncommitted", { count: row.dirtyCount }), row.aheadCount !== null && row.aheadCount > 0 && gt("{count} unpushed", { count: row.aheadCount }), !row.managed && gt("Set by hand")].filter((value): value is string => typeof value === "string");
      return <SettingsRow key={row.path} data-worktree-path={row.path} title={row.branch ?? gt("Detached")} status={errors[row.path] ? <span role="alert">{errors[row.path]}</span> : undefined} control={<div className="flex flex-wrap gap-2">
        {row.missing && thread && <Button size="xs" variant="outline" disabled={pending !== null} onClick={() => void restoreRow(row, thread.threadId)}>{gt("Restore")}</Button>}
        {!removalUnavailable && !row.main && !busy && <Button size="xs" variant="outline" disabled={pending !== null} onClick={() => setConfirmation({ row, force: false })}>{gt("Remove")}</Button>}
      </div>}>
        <div className="space-y-1 pb-2 text-xs text-muted-foreground">
          <p className="break-all">{row.path}</p>
          <p>{row.threads.map(item => item.title).join(", ") || gt("No linked threads")} · {row.sizeBytes === null ? "–" : formatBytes(row.sizeBytes)}{row.lastUsedAt !== null && <> · {storageRelativeTime(row.lastUsedAt, locale)}</>}</p>
          <div className="flex flex-wrap gap-1">{badges.map(badge => <Badge key={badge} variant="secondary" size="sm">{badge}</Badge>)}</div>
          {row.cleanup?.planned && <p>{row.cleanup.reason}</p>}
        </div>
      </SettingsRow>;
    })}
    {removalUnavailable && <SettingsRow title={<span className="text-muted-foreground">{gt("Removing worktrees is not available on this host yet.")}</span>} />}
    {inventory && inventory.snapshots.length > 0 && <SettingsRow title={gt("Snapshots")}><ul className="flex flex-col gap-0.5 pb-2 text-xs text-muted-foreground">{inventory.snapshots.map(snapshot => <li key={snapshot.snapshotRef} className="flex min-w-0 flex-wrap items-center gap-2"><span className="min-w-0 flex-1 truncate">{snapshot.branch ?? gt("Detached")} · {inventory.worktrees.flatMap(row => row.threads).find(thread => thread.threadId === snapshot.threadId)?.title ?? snapshot.threadId}</span><span>{gt("Taken {time}", { time: storageRelativeTime(snapshot.createdAt, locale) })}</span><span>{snapshot.restoredAt ? gt("Restored {time}", { time: storageRelativeTime(snapshot.restoredAt, locale) }) : gt("Not restored")}</span></li>)}</ul></SettingsRow>}
    {inventory?.truncated && <SettingsRow title={<span className="text-muted-foreground">{gt("The list was cut short.")}</span>} />}
    <AlertDialog open={confirmation !== null} onOpenChange={open => { if (!open) setConfirmation(null); }}>
      <AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{confirmation?.force ? gt("Remove anyway?") : gt("Remove worktree?")}</AlertDialogTitle><AlertDialogDescription>{confirmation?.force
        ? (confirmation.row.dirtyCount === null
          ? gt("This worktree has uncommitted changes. A snapshot of them is saved first, and you can restore the worktree from its thread.")
          : gt("This worktree has {count} uncommitted changes. A snapshot of them is saved first, and you can restore the worktree from its thread.", { count: confirmation.row.dirtyCount }))
        : gt("The folder {path} moves to GOAT's trash folder. A snapshot of any uncommitted changes is saved first, and you can restore a worktree from its thread. Branches and thread history are kept.", { path: confirmation?.row.path ?? "" })}</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" onClick={() => setConfirmation(null)}>{gt("Cancel")}</Button><Button variant="destructive" onClick={() => { if (confirmation) void removeRow(confirmation.row, confirmation.force); }}>{confirmation?.force ? gt("Remove anyway") : gt("Remove")}</Button></AlertDialogFooter></AlertDialogPopup>
    </AlertDialog>
  </SettingsSection>;
}

function ConnectedInventory({ client }: { client: HostClient }) {
  const [removalUnavailable, setRemovalUnavailable] = useState(false);
  const snapshot = useSyncExternalStore(client.subscribe, client.getSnapshot, client.getSnapshot);
  return snapshot.connection === "open" ? <Inventory client={client} removalUnavailable={removalUnavailable} setRemovalUnavailable={setRemovalUnavailable} /> : null;
}

export function V1WorktreeTableSection() {
  const client = useOptionalHostClient();
  return client ? <ConnectedInventory client={client} /> : null;
}
