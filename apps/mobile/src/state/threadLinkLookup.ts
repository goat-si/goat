import { useAtomValue } from "@effect/atom-react";
import {
  createThreadLineageLookup,
  MAX_LINEAGE_LOOKUP_IDS,
  THREAD_LINK_LOOKUP_CACHE,
  type LineageResolution,
} from "@goat2/client-runtime/state/thread-lineage-lookup";
import { AuthOrchestrationReadScope, type EnvironmentId } from "@goat2/contracts";
import { threadLinkIds } from "@goat2/shared/threadLinks";
import { Atom } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { useEnvironmentScope } from "./session";
import { environmentShell } from "./shell";
import { environmentThreadShells } from "./threads";

const lookup = createThreadLineageLookup(
  connectionAtomRuntime,
  environmentShell.stateValueAtom,
  THREAD_LINK_LOOKUP_CACHE,
);
const EMPTY: LineageResolution = { checked: new Set(), titles: {}, projectIds: {} };
const EMPTY_ATOM = Atom.make(EMPTY).pipe(Atom.withLabel("mobile-thread-link-lookup:empty"));
const EMPTY_HELD_IDS: ReadonlySet<string> = new Set();
const NO_HELD_IDS_ATOM = Atom.make(EMPTY_HELD_IDS).pipe(
  Atom.withLabel("mobile-thread-link-lookup:no-held-ids"),
);

const heldThreadIdSetAtom = Atom.family((environmentId: EnvironmentId) => {
  let previous: ReadonlySet<string> = EMPTY_HELD_IDS;
  return Atom.make((get): ReadonlySet<string> => {
    const held = get(environmentThreadShells.environmentThreadRefsAtom(environmentId));
    if (held.length === 0) {
      previous = EMPTY_HELD_IDS;
      return previous;
    }
    if (held.length === previous.size) {
      let unchanged = true;
      for (const ref of held) {
        if (!previous.has(ref.threadId)) {
          unchanged = false;
          break;
        }
      }
      if (unchanged) return previous;
    }
    const next = new Set<string>();
    for (const ref of held) next.add(ref.threadId);
    previous = next;
    return previous;
  }).pipe(Atom.withLabel(`mobile-thread-link-held-ids:${environmentId}`));
});

/**
 * The titles and projects of the threads a message links that this client holds no shell for:
 * one paged read per message, shared by its labels and its chip icons.
 */
export function useThreadLinkLookup(
  environmentId: EnvironmentId,
  markdown: string,
  options?: { readonly disabled?: boolean },
): LineageResolution {
  const linked = options?.disabled ? [] : threadLinkIds(markdown);
  const canRead = useEnvironmentScope(environmentId, AuthOrchestrationReadScope);
  const heldIds = useAtomValue(
    linked.length === 0 ? NO_HELD_IDS_ATOM : heldThreadIdSetAtom(environmentId),
  );
  const ids = linked
    .filter((threadId) => !heldIds.has(threadId))
    .sort()
    .slice(0, MAX_LINEAGE_LOOKUP_IDS);
  const anchor = ids[0];
  return useAtomValue(
    canRead && anchor !== undefined ? lookup.resolution(environmentId, anchor, ids) : EMPTY_ATOM,
  );
}
