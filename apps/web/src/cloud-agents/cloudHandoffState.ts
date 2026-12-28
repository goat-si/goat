// The open handoff of local work, outside React: a thread's menu and the composer both open one. The dialog mounts at the app's root, so it
// does not depend on a sidebar that is folded away.
import { useSyncExternalStore } from "react";
import type { CloudAgentRepoTarget } from "@goat2/contracts-rs";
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

/** key: a new one per handoff, so a dialog never opens with the choices of the one before. */
export interface OpenHandoff { readonly key: string; readonly client: HostClient; readonly request: HandoffRequest }

let open: OpenHandoff | null = null;
let started: HandoffRequest | null = null;
let made = 0;
const listeners = new Set<() => void>();

function show(next: OpenHandoff | null): void {
  open = next;
  for (const listener of [...listeners]) listener();
}

/** An open handoff keeps its place until it is closed or has started: it may be pushing, and what was confirmed in it is for it alone. */
export function openCloudHandoff(client: HostClient, request: HandoffRequest): void {
  if (open && open.request !== started) return request.done(false);
  show({ key: "handoff-" + (made += 1), client, request });
}

export function closeCloudHandoff(): void {
  const last = open;
  show(null);
  // A handoff that is closed has not started anything. After a start, done was told already.
  if (last && last.request !== started) last.request.done(false);
}

/** link: the thread the work came from, and its session. */
export function handoffStarted(request: HandoffRequest, link: CloudThreadLink | null): void {
  started = request;
  if (link) linkCloudThread(link);
  request.done(true);
}

export function useOpenCloudHandoff(): OpenHandoff | null {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => open,
    () => null,
  );
}
