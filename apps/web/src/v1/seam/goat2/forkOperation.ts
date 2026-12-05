import { localizeHostError } from "../../../i18n/hostErrors";
import { webT } from "../../../i18n/index.ts";
import type { ForkWorktreeOptions } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client";
import { threadKey, threadKeyParts } from "../../../host/threadIdentity";
import { toastManager } from "../../components/ui/toast";
import { currentPalettePort, subscribePalettePort } from "./palette/palettePort";

const inFlight = new WeakMap<object, Map<string, "pending" | "unknown">>();

function showUnknownOutcome(): void {
  toastManager.add({ type: "warning", title: webT("fork.outcomeUnknown"), description: webT("fork.checkList"), timeout: 0 });
}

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
  if (!pending) { pending = new Map(); inFlight.set(input.client, pending); }
  const state = pending.get(input.threadId);
  if (state) {
    if (state === "unknown") showUnknownOutcome();
    return false;
  }
  pending.set(input.threadId, "pending");
  const initialThreadId = currentPalettePort()?.activeThreadId;
  let selectionChanged = false;
  const unsubscribe = subscribePalettePort(() => {
    if (currentPalettePort()?.activeThreadId !== initialThreadId) selectionChanged = true;
  });
  let progress: ReturnType<typeof toastManager.add> | null = null;
  let unknown = false;
  const timer = setTimeout(() => {
    progress = toastManager.add({ type: "loading", title: webT("fork.stillForking"), timeout: 0 });
  }, 15_000);
  try {
    const result = await input.client.command({
      type: "fork_thread", threadId: input.threadId,
      ...(input.runId === undefined ? {} : { runId: input.runId }),
      ...(input.worktree === undefined ? {} : { worktree: input.worktree }),
    });
    if (!result.ok && (result.error?.code === "unknown_outcome" || result.error?.reason === "unknown_outcome")) {
      unknown = true;
      pending.set(input.threadId, "unknown");
      showUnknownOutcome();
      return false;
    }
    if (!result.ok || !result.value?.threadId) {
      toastManager.add({ type: "error", title: webT("fork.failed"), description: (result.error?.message ? localizeHostError(result.error.message) : null) ?? webT("fork.noResult") });
      return false;
    }
    // A fork of a thread on another machine is created there (host_status remoteSideChatFork): the host answers that
    // machine's id, opened by its machine-scoped key like every remote card.
    const source = threadKeyParts(input.threadId);
    const id = source ? threadKey(result.value.threadId, { nodeId: source.nodeId }) : result.value.threadId;
    input.onCreated?.(id);
    if (!selectionChanged && currentPalettePort()?.activeThreadId === initialThreadId) input.open(id);
    else toastManager.add({ type: "success", title: webT("fork.created"), timeout: 0, actionProps: { children: webT("fork.open"), onClick: () => input.open(id) } });
    return true;
  } catch (error) {
    toastManager.add({ type: "error", title: webT("fork.failed"), description: error instanceof Error ? localizeHostError(error.message) : String(error) });
    return false;
  } finally {
    clearTimeout(timer);
    if (progress !== null) toastManager.close(progress);
    unsubscribe();
    if (!unknown) pending.delete(input.threadId);
  }
}
