import { threadKey } from "../host/threadIdentity.ts";
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import type { HostClient } from "../host/client.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { createV1ThreadChipInsertion, type V1ComposerEditorHandle, type V1DroppedThreadContextRef } from "../surfaces.ts";

/** Thread chips dropped on a composer go into its editor as thread context, except the composer's own thread (`self`). */
export function insertDroppedThreadContext(
  client: Pick<HostClient, "getSnapshot">,
  self: { readonly id: string; readonly machine?: MachineRef | undefined } | null,
  inputRef: { readonly current: V1ComposerEditorHandle | null },
  refs: ReadonlyArray<V1DroppedThreadContextRef>,
): void {
  const cards = client.getSnapshot().state.cards;
  const activeHost = self?.machine?.nodeId;
  const chips = refs
    .filter((ref) => {
      const id = ref.threadId.trim();
      const host = ref.environmentId?.trim();
      const remoteHost = host && host !== "goat2-local" ? host : undefined;
      // No agent can read a cloud session by its row.
      return id.length > 0 && cloudRefOfRow(id) === null && !(id === self?.id && remoteHost === activeHost);
    })
    .map((ref) => {
      const host = ref.environmentId?.trim();
      const remoteHost = host && host !== "goat2-local" ? host : undefined;
      const targetCard = remoteHost ? cards[threadKey(ref.threadId, { nodeId: remoteHost })] : cards[ref.threadId];
      const title = ref.title?.trim() || targetCard?.title || ref.threadId;
      const machine = remoteHost ? (targetCard?.machine ?? { nodeId: remoteHost, name: remoteHost }) : undefined;
      return createV1ThreadChipInsertion(ref.threadId, title, machine);
    });
  if (chips.length > 0) inputRef.current?.insertChips(chips);
}
