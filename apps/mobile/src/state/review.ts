import { createReviewEnvironmentAtoms } from "@goat2/client-runtime/state/review";
import type { EnvironmentId, ReviewDiffPreviewSource } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { Atom } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { boundedAtomFamily } from "../lib/boundedAtomFamily";
import { createReviewAnswers } from "./reviewAnswers";

const EMPTY_GIT_SECTIONS = Object.freeze<ReadonlyArray<ReviewDiffPreviewSource>>([]);
const MAX_WORKTREES = 16;

// The last answered preview per worktree, so review keeps showing git sections while the live
// query is not mounted. useReviewSections still hides them unless the session grants file reads.
const gitSections = createReviewAnswers<ReadonlyArray<ReviewDiffPreviewSource>>({
  label: "mobile:review:git-sections",
  maxEntries: MAX_WORKTREES,
  characters: (sources) => sources.reduce((total, source) => total + source.diff.length, 0),
});
const lastGitSectionsFamily = boundedAtomFamily(MAX_WORKTREES, (key: string) =>
  Atom.make((get) => get(gitSections.answersAtom).get(key) ?? EMPTY_GIT_SECTIONS).pipe(
    Atom.withLabel(`mobile:review:git-sections:${key}`),
  ),
);

const worktreeKey = (environmentId: EnvironmentId, cwd: string, threadId?: string) =>
  JSON.stringify([environmentId, cwd, threadId ?? null]);

export function lastReviewGitSectionsAtom(environmentId: EnvironmentId, cwd: string, threadId?: string) {
  return lastGitSectionsFamily(worktreeKey(environmentId, cwd, threadId));
}

export const reviewEnvironment = createReviewEnvironmentAtoms(connectionAtomRuntime, {
  onDiffPreviewAnswer: (target, value, registry) =>
    Effect.sync(() =>
      gitSections.record(
        registry,
        worktreeKey(target.environmentId, target.input.cwd, (target.input as { threadId?: string }).threadId),
        value.sources,
      ),
    ),
});
