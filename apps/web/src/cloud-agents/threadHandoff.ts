// "Continue in the cloud" in a thread's menu: the handoff dialog for that thread's folder.
import type { MachineRef, RepositoryIdentity, ThreadCard } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { repositoryAddress } from "./cloudCheck.ts";
import { openCloudDialog } from "./cloudDialogs.ts";
import { NO_CHOICES } from "./cloudSpawn.ts";

type HandoffCard = Pick<ThreadCard, "id" | "title"> & { readonly machine?: MachineRef | null | undefined } & Parameters<typeof effectiveThreadCwd>[0];

export function openThreadHandoff(client: HostClient, card: HandoffCard, identity: RepositoryIdentity | null): void {
  const cwd = effectiveThreadCwd(card);
  if (!cwd) return;
  const machine = card.machine ?? null;
  openCloudDialog({
    kind: "handoff", client,
    request: {
      checkout: { cwd, machine, threadId: card.id, ...repositoryAddress(identity), branch: null, fromFolder: true },
      target: null, choices: NO_CHOICES, prompt: "", title: card.title, thread: threadKey(card.id, card.machine), without: null, done: () => {},
    },
  });
}
