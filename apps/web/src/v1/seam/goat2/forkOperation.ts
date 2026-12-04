import type { ForkWorktreeOptions } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client";
import { toastManager } from "../../components/ui/toast";
import { currentPalettePort, subscribePalettePort } from "./palette/palettePort";

const inFlight = new WeakMap<object, Set<string>>();

/** Keep one fork per source in flight and preserve the user's navigation intent. */
export async function forkOperation(input: {
  client: Pick<HostClient, "command">;
  threadId: string;
  runId?: string;
  worktree?: ForkWorktreeOptions;
  open: (id: string) => void;
  onCreated?: (id: string) => void;
}): Promise<boolean> {
  let pending = inFlight.get(input.client);
  if (!pending) { pending = new Set(); inFlight.set(input.client, pending); }
  if (pending.has(input.threadId)) return false;
  pending.add(input.threadId);
  let leftSource = currentPalettePort()?.activeThreadId !== input.threadId;
  const unsubscribe = subscribePalettePort(() => {
    if (currentPalettePort()?.activeThreadId !== input.threadId) leftSource = true;
  });
  let progress: ReturnType<typeof toastManager.add> | null = null;
  let unknown = false;
  const timer = setTimeout(() => {
    progress = toastManager.add({ type: "loading", title: "Still forking…", timeout: 0 });
  }, 15_000);
  try {
    const result = await input.client.command({
      type: "fork_thread", threadId: input.threadId,
      ...(input.runId === undefined ? {} : { runId: input.runId }),
      ...(input.worktree === undefined ? {} : { worktree: input.worktree }),
    });
    if (!result.ok && (result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome")) {
      unknown = true;
      toastManager.add({ type: "warning", title: "Fork outcome unknown", description: "Check the thread list for the fork before trying again. This fork remains blocked while its outcome is unknown.", timeout: 0 });
      return false;
    }
    if (!result.ok || !result.value?.threadId) {
      toastManager.add({ type: "error", title: "Could not fork thread", description: result.error?.message ?? "The host did not return a fork." });
      return false;
    }
    const id = result.value.threadId;
    input.onCreated?.(id);
    if (!leftSource && currentPalettePort()?.activeThreadId === input.threadId) input.open(id);
    else toastManager.add({ type: "success", title: "Fork created", timeout: 0, actionProps: { children: "Open fork", onClick: () => input.open(id) } });
    return true;
  } catch (error) {
    toastManager.add({ type: "error", title: "Could not fork thread", description: error instanceof Error ? error.message : String(error) });
    return false;
  } finally {
    clearTimeout(timer);
    if (progress !== null) toastManager.close(progress);
    unsubscribe();
    if (!unknown) pending.delete(input.threadId);
  }
}
