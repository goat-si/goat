// v1 apps/web/src/components/promoteThread.ts @916b5ccc1b2 on GOAT 2's detach (#7242): a delegated or launched thread
// becomes a top-level thread of its own.
import { AuthOrchestrationOperateScope, type ScopedThreadRef } from "@goat2/contracts";
import { useAtomValue } from "@effect/atom-react";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { webT } from "../i18n/index.ts";
import { canDetachThread, detachThreadFrame } from "../sidebar/threadParent.ts";
import { appAtomRegistry } from "../rpc/atomRegistry";
import { cardForRef } from "../state/entities.ts";
import { readEnvironmentScope } from "../state/session.ts";
import { timelineHostAtom } from "../timeline/hostItems.ts";
import { toastManager } from "./ui/toast";

type HostSource = { readonly getSnapshot: () => { readonly state: { readonly cards: Parameters<typeof cardForRef>[0] } } } | null;

function detachableCard(host: HostSource, ref: ScopedThreadRef) {
  const card = host ? cardForRef(host.getSnapshot().state.cards, ref) : undefined;
  return card && canDetachThread(card) && readEnvironmentScope(ref.environmentId, AuthOrchestrationOperateScope) ? card : undefined;
}

export function useCanPromoteThread(thread: { readonly environmentId: ScopedThreadRef["environmentId"]; readonly id: ScopedThreadRef["threadId"] } | null | undefined): boolean {
  const host = useAtomValue(timelineHostAtom);
  return thread != null && detachableCard(host, { environmentId: thread.environmentId, threadId: thread.id }) !== undefined;
}

/** Resolves true once the host cut the link; a refusal shows the host's reason. */
export async function promoteThread(ref: ScopedThreadRef): Promise<boolean> {
  const host = appAtomRegistry.get(timelineHostAtom);
  const card = detachableCard(host, ref);
  let reason: string | undefined;
  if (host && card) {
    try {
      const result = await host.command(detachThreadFrame(card));
      if (result.ok) return true;
      reason = result.error?.message;
    } catch (error) {
      reason = error instanceof Error ? error.message : undefined;
    }
  }
  toastManager.add({ type: "error", title: webT("sidebar.move.detachFailed"), ...(reason ? { description: localizeHostError(reason) } : {}) });
  return false;
}

export function usePromoteThread(): (threadRef: ScopedThreadRef) => Promise<boolean> {
  return promoteThread;
}
