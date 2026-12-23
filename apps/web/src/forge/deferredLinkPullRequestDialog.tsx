// The link pull request dialog opens from one command palette item, so it is its own chunk (deferredDialog.ts). Import the
// host and the opener from here; components/pullRequest/LinkPullRequestDialog.tsx is the chunk.
import type { ScopedThreadRef } from "@goat2/contracts";
import { useSyncExternalStore } from "react";
import type { LinkPullRequestDialogProps } from "../components/pullRequest/LinkPullRequestDialog.tsx";
import { deferredDialog } from "../deferredDialog.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { effectiveThreadCwd } from "../host/threadCwd.ts";
import { findThreadCard } from "../host/threadIdentity.ts";
import { usePalettePort } from "../palette/palettePort.ts";
import { useForgePort } from "./forgePort.ts";

export const DeferredLinkPullRequestDialog = deferredDialog<LinkPullRequestDialogProps>(
  () => import("../components/pullRequest/LinkPullRequestDialog.tsx").then((m) => m.LinkPullRequestDialog),
  (props) => props.open,
  (props) => props.onOpenChange(false),
);

// Hosted next to the command palette so it survives palette dismissal (v1 hosts it in ChatView).
let openThreadRef: ScopedThreadRef | null = null;
const listeners = new Set<() => void>();

function setOpenThreadRef(next: ScopedThreadRef | null): void {
  openThreadRef = next;
  for (const listener of Array.from(listeners)) listener();
}

function subscribeOpenThreadRef(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function openLinkPullRequestDialog(threadRef: ScopedThreadRef): void {
  setOpenThreadRef(threadRef);
}

export function LinkPullRequestDialogHost() {
  const threadRef = useSyncExternalStore(subscribeOpenThreadRef, () => openThreadRef, () => null);
  const client = useOptionalHostClient();
  const { enabled } = useForgePort(client);
  const palettePort = usePalettePort();
  if (threadRef === null || !enabled) return null;
  const card =
    palettePort?.cards()[threadRef.threadId] ??
    (client ? findThreadCard(client.getSnapshot().state.cards, threadRef.threadId) : undefined);
  return (
    <DeferredLinkPullRequestDialog
      open
      threadRef={threadRef}
      cwd={card ? effectiveThreadCwd(card) || null : null}
      onOpenChange={(open) => {
        if (!open) setOpenThreadRef(null);
      }}
    />
  );
}
