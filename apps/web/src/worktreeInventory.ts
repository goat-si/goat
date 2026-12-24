// On-demand worktree inventory. The host reserves reads but scans again for each request.
import { useState, useSyncExternalStore } from "react";
import type { CommandError, WorktreeBuildArtifactsCleanup, WorktreeInventory, WorktreeRemoval } from "@goat2/contracts-rs";
import type { HostClient } from "./host/client";
import { webT } from "./i18n/index.ts";

export type WorktreeTarget = { path: string; threadId?: never } | { threadId: string; path?: never };
export type WorktreeRemoveOptions = { force?: boolean; deleteBranch?: boolean; deleteUnsavedBranch?: boolean };
export type WorktreeRefusal = "busy" | "main_checkout" | "project_folder" | "unsaved_work" | "in_use" | "not_a_worktree" | "default_branch";
export type RemoveResult = { ok: true; value: WorktreeRemoval } | { ok: false; reason: WorktreeRefusal | "other"; error: CommandError };
export type InventoryState = { status: "loading" } | { status: "unavailable" } | { status: "ready"; inventory: WorktreeInventory } | { status: "error"; message: string };
export type InventoryClient = Pick<HostClient, "listWorktrees" | "removeWorktree"> & Partial<Pick<HostClient, "cleanWorktreeBuildArtifacts">>;
export type CleanResult = { ok: true; value: WorktreeBuildArtifactsCleanup } | { ok: false; reason: WorktreeRefusal | "other"; error: CommandError };

const refusalReasons: readonly string[] = ["busy", "main_checkout", "project_folder", "unsaved_work", "in_use", "not_a_worktree", "default_branch"];
function isRefusal(reason: string): reason is WorktreeRefusal { return refusalReasons.includes(reason); }

export async function removeInventoryWorktree(client: InventoryClient, target: WorktreeTarget, opts: WorktreeRemoveOptions = {}): Promise<RemoveResult> {
  const result = await client.removeWorktree(target, opts);
  if (!result.ok) {
    if (!result.error) throw new Error("The host did not explain why removal failed.");
    return { ok: false, reason: isRefusal(result.error.reason) ? result.error.reason : "other", error: result.error };
  }
  if (!result.value?.worktreeRemoval) throw new Error("The host returned no worktree removal result.");
  return { ok: true, value: result.value.worktreeRemoval };
}

/** P5-09: removes a worktree's build output; refusals keep the host's reason so the row can say why. */
export async function cleanInventoryBuildArtifacts(client: InventoryClient, path: string): Promise<CleanResult> {
  if (!client.cleanWorktreeBuildArtifacts) throw new Error("This host cannot clean build output.");
  const result = await client.cleanWorktreeBuildArtifacts(path);
  if (!result.ok) {
    if (!result.error) throw new Error("The host did not explain why cleaning failed.");
    return { ok: false, reason: isRefusal(result.error.reason) ? result.error.reason : "other", error: result.error };
  }
  if (!result.value?.worktreeBuildArtifactsCleanup) throw new Error("The host returned no build output cleanup result.");
  return { ok: true, value: result.value.worktreeBuildArtifactsCleanup };
}

export function createWorktreeInventory(client: InventoryClient, repo?: string) {
  let state: InventoryState = { status: "loading" };
  let generation = 0;
  const listeners = new Set<() => void>();
  const publish = (next: InventoryState) => { state = next; for (const listener of listeners) listener(); };
  const refresh = async () => {
    const current = ++generation;
    publish({ status: "loading" });
    try {
      const result = await client.listWorktrees(repo === undefined ? {} : { repo });
      if (current !== generation) return;
      if (!result.ok) {
        publish(result.error?.reason === "not_available" ? { status: "unavailable" } : { status: "error", message: result.error?.message ?? webT("settings.projects.checkouts.loadFailed") });
      } else if (result.value?.worktreeInventory) {
        publish({ status: "ready", inventory: result.value.worktreeInventory });
      } else {
        publish({ status: "error", message: "The host returned no worktree inventory." });
      }
    } catch (error) {
      if (current === generation) publish({ status: "error", message: error instanceof Error ? error.message : String(error) });
    }
  };
  return {
    getSnapshot: () => state,
    subscribe(listener: () => void) {
      listeners.add(listener);
      if (listeners.size === 1) void refresh();
      return () => { listeners.delete(listener); if (!listeners.size) generation++; };
    },
    refresh,
    remove: (target: WorktreeTarget, opts?: WorktreeRemoveOptions) => removeInventoryWorktree(client, target, opts),
    cleanBuild: (path: string) => cleanInventoryBuildArtifacts(client, path),
  };
}

/** The client and repository are fixed for the lifetime of the mounted consumer. */
export function useWorktreeInventory(client: InventoryClient, repo?: string) {
  const [store] = useState(() => createWorktreeInventory(client, repo));
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  return { state, refresh: store.refresh, remove: store.remove, cleanBuild: store.cleanBuild };
}
