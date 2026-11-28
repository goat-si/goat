// The needs-you dock in GOAT 2's composers (structure/70): wraps @v1/surfaces useV1RequestDock with the host client.
// The drawer and v1's primary actions render inside a V1Boundary (display: contents), so v1's CSS applies only to them.
import type { ReactNode } from "react";
import { V1Boundary, useV1RequestDock } from "@v1/surfaces";
import { useClient } from "../host/HostProvider.tsx";
import type { RequestOpened, TurnItem } from "../host/wire.ts";

export interface ComposerDock {
  readonly drawer: ReactNode;
  readonly primary: ReactNode;
  readonly placeholder: string | null;
  readonly inputDisabled: boolean;
  readonly error: string | null;
  /** Send from the composer: the dock answers first; true when the draft should still go out as a message. */
  readonly beforeSend: () => Promise<boolean>;
}

export function useComposerDock(input: {
  threadId: string | null;
  openRequests: ReadonlyArray<RequestOpened>;
  requestItems: Readonly<Record<string, TurnItem>>;
  draft: string;
  setDraft: (text: string) => void;
}): ComposerDock {
  const client = useClient();
  const dock = useV1RequestDock({
    threadId: input.threadId,
    openRequests: input.openRequests,
    requestItems: input.requestItems,
    draft: input.draft,
    setDraft: input.setDraft,
    resolve: async (body) => {
      if (!input.threadId) return "This thread has no host thread yet.";
      const r = await client.command({ type: "resolve_request", threadId: input.threadId, ...body });
      return r.ok ? null : (r.error?.message ?? "The host did not take this answer.");
    },
  });
  const wrap = (node: ReactNode) => (node ? <V1Boundary style={{ display: "contents" }}>{node}</V1Boundary> : null);
  // The drawer fills the composer frame (board 2TLS-3), so v1's attachment inset is 0 (seam dock.css drops its tuck).
  const drawer = dock.drawer ? (
    <V1Boundary data-goat2-dock="" style={{ display: "contents", ["--chat-composer-drawer-inset" as string]: "0px" }}>{dock.drawer}</V1Boundary>
  ) : null;
  return {
    drawer,
    primary: wrap(dock.primary),
    placeholder: dock.placeholder,
    inputDisabled: dock.inputDisabled,
    error: dock.error,
    beforeSend: () => (dock.active ? dock.submit() : Promise.resolve(true)),
  };
}
