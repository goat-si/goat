// Seam (lane F): replaces v1 apps/web/src/state/decisionInbox.ts @916b5cc. v1's decision inbox gathers human handoffs across environments from its decision feed. GOAT 2 has no handoffs: its
// approvals, questions and bot decisions come from the thread's request.opened lines and dock through the composer
// panels (seam/goat2/dock). So the open-handoffs list is empty and the feed is never away.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { EnvironmentId, Handoff, ScopedThreadRef } from "@goat/contracts";
import { Atom } from "effect/reactivity";

const NONE = Atom.make<ReadonlyArray<Handoff>>([]).pipe(Atom.withLabel("goat2-no-handoffs"));
const NOT_AWAY = Atom.make(false).pipe(Atom.withLabel("goat2-feed-not-away"));

export const decisionInbox = {
  openApprovalsAtom: (_ref: ScopedThreadRef): Atom.Atom<ReadonlyArray<Handoff>> => NONE,
  feedAwayAtom: (_environmentId: EnvironmentId): Atom.Atom<boolean> => NOT_AWAY,
};
