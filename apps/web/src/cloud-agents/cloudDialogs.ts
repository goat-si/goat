// Which cloud dialog is open, outside React: the sidebar, a thread's timeline and the composer all open one. The dialogs mount at the
// app's root, so none of them depends on a sidebar that is folded away.
import { useSyncExternalStore } from "react";
import type { CloudAgentRepoTarget, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import type { CloudCheckout } from "./cloudCheck.ts";
import type { CloudChoices } from "./cloudSpawn.ts";
import type { CloudTarget } from "./cloudTargets.ts";
import { linkCloudThread, type CloudThreadLink } from "./cloudThreadLinks.ts";

export interface HandoffRequest {
  readonly checkout: CloudCheckout;
  /** null: no account yet, the dialog proposes one. */
  readonly target: CloudTarget | null;
  readonly choices: CloudChoices;
  readonly prompt: string;
  /** Names the branch while there is no task text yet. */
  readonly title: string;
  /** The thread this work comes from. Its task can still be written in the dialog. */
  readonly thread: string | null;
  /** What the agent could start from without the local work. null: the remote does not have enough. */
  readonly without: CloudAgentRepoTarget | null;
  readonly done: (started: boolean) => void;
}

export type CloudDialog =
  | { readonly kind: "session"; readonly client: HostClient; readonly id: string; readonly machine: MachineRef | null }
  | { readonly kind: "handoff"; readonly client: HostClient; readonly request: HandoffRequest };

let open: CloudDialog | null = null;
let started: HandoffRequest | null = null;
const listeners = new Set<() => void>();

/** An open handoff keeps its place until it is closed or has started: it may be pushing, and what was confirmed in it is for it alone. */
export function openCloudDialog(next: CloudDialog | null): void {
  const last = open;
  if (next && last?.kind === "handoff" && last.request !== started) {
    if (next.kind === "handoff") next.request.done(false);
    return;
  }
  open = next;
  for (const listener of [...listeners]) listener();
  // A handoff that is closed has not started anything. After a start, done was told already.
  if (last?.kind === "handoff" && last !== next && last.request !== started) last.request.done(false);
}

/** link: the thread the work came from, and its session. */
export function handoffStarted(request: HandoffRequest, link: CloudThreadLink | null): void {
  started = request;
  if (link) linkCloudThread(link);
  request.done(true);
}

export function useCloudDialog(): CloudDialog | null {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => open,
    () => null,
  );
}
