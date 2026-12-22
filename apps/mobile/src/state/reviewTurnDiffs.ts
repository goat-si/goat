import type { EnvironmentId, OrchestrationGetTurnDiffResult, ThreadId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { Atom, type AtomRegistry } from "effect/reactivity";

import { boundedAtomFamily } from "../lib/boundedAtomFamily";
import { createReviewAnswers } from "./reviewAnswers";

type TurnDiffs = Readonly<Record<number, string>>;
interface TurnDiff {
  readonly threadKey: string;
  readonly turn: number;
  readonly diff: string;
}

// The last answered diff of each single turn, so review keeps showing turns it already loaded
// while the environment is disconnected and no turn query is mounted.
const turnDiffs = createReviewAnswers<TurnDiff>({
  label: "mobile:review:turn-diffs",
  maxEntries: 64,
  characters: ({ diff }) => diff.length,
});

const sameTurnDiffs = (left: TurnDiffs, right: TurnDiffs) => {
  const turns = Object.keys(left);
  return (
    turns.length === Object.keys(right).length &&
    turns.every((turn) => left[Number(turn)] === right[Number(turn)])
  );
};

// One thread's turns, keyed by turn count.
const lastTurnDiffsFamily = boundedAtomFamily(16, (threadKey: string) =>
  Atom.make((get): TurnDiffs => {
    const diffs: Record<number, string> = {};
    for (const held of get(turnDiffs.answersAtom).values()) {
      if (held.threadKey === threadKey) diffs[held.turn] = held.diff;
    }
    return diffs;
  }).pipe(
    Atom.withEquality(sameTurnDiffs),
    Atom.withLabel(`mobile:review:turn-diffs:${threadKey}`),
  ),
);

const reviewThreadKey = (environmentId: EnvironmentId, threadId: ThreadId) =>
  JSON.stringify([environmentId, threadId]);

export function lastReviewTurnDiffsAtom(environmentId: EnvironmentId, threadId: ThreadId) {
  return lastTurnDiffsFamily(reviewThreadKey(environmentId, threadId));
}

export const recordReviewTurnDiffAnswer = (
  target: {
    readonly environmentId: EnvironmentId;
    readonly input: { readonly ignoreWhitespace?: boolean };
  },
  value: OrchestrationGetTurnDiffResult,
  registry: AtomRegistry.AtomRegistry,
) =>
  Effect.sync(() => {
    // Review shows one turn with whitespace changes; other ranges and whitespace-ignoring
    // reads are not what a review section displays.
    if (target.input.ignoreWhitespace === true || value.fromTurnCount !== value.toTurnCount - 1) {
      return;
    }
    const threadKey = reviewThreadKey(target.environmentId, value.threadId);
    turnDiffs.record(registry, JSON.stringify([threadKey, value.toTurnCount]), {
      threadKey,
      turn: value.toTurnCount,
      diff: value.diff,
    });
  });
