import { createReviewEnvironmentAtoms } from "@goat2/client-runtime/state/review";
import type { EnvironmentId, ReviewDiffPreviewSource } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { Atom } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";

const EMPTY_GIT_SECTIONS = Object.freeze<ReadonlyArray<ReviewDiffPreviewSource>>([]);

// The last answered preview per worktree, so review keeps showing git sections while the live
// query is not mounted. useReviewSections still hides them unless the session grants file reads.
const lastGitSectionsFamily = Atom.family((key: string) =>
  Atom.make(EMPTY_GIT_SECTIONS).pipe(
    Atom.keepAlive,
    Atom.withLabel(`mobile:review:git-sections:${key}`),
  ),
);

export function lastReviewGitSectionsAtom(environmentId: EnvironmentId, cwd: string, threadId?: string) {
  return lastGitSectionsFamily(JSON.stringify([environmentId, cwd, threadId ?? null]));
}

export const reviewEnvironment = createReviewEnvironmentAtoms(connectionAtomRuntime, {
  onDiffPreviewAnswer: (target, value, registry) =>
    Effect.sync(() =>
      registry.set(
        lastReviewGitSectionsAtom(target.environmentId, target.input.cwd, (target.input as { threadId?: string }).threadId),
        value.sources,
      ),
    ),
});
