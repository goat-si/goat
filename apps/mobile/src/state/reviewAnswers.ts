import { Atom, type AtomRegistry } from "effect/reactivity";

/** Diff text one store of last review answers holds, in characters; the newest answer stays even when larger. */
export const MAX_REVIEW_ANSWER_CHARACTERS = 4 * 1024 * 1024;

/**
 * The last review answers, kept while no query is mounted so a disconnected review still shows them.
 * One capped map instead of a kept-alive atom per thread or worktree: Atom.family never forgets a key on
 * Hermes, so every diff opened in a session stayed in memory. Map order is recency order.
 */
export function createReviewAnswers<Value>(options: {
  readonly label: string;
  readonly maxEntries: number;
  readonly characters: (value: Value) => number;
}) {
  const answersAtom = Atom.make<ReadonlyMap<string, Value>>(new Map()).pipe(
    Atom.keepAlive,
    Atom.withLabel(options.label),
  );
  const record = (registry: AtomRegistry.AtomRegistry, key: string, value: Value): void => {
    const next = new Map(registry.get(answersAtom));
    next.delete(key);
    next.set(key, value);
    let characters = 0;
    for (const held of next.values()) characters += options.characters(held);
    for (const [oldestKey, oldest] of next) {
      const fits = next.size <= options.maxEntries && characters <= MAX_REVIEW_ANSWER_CHARACTERS;
      if (fits || next.size === 1) break;
      next.delete(oldestKey);
      characters -= options.characters(oldest);
    }
    registry.set(answersAtom, next);
  };
  return { answersAtom, record };
}
