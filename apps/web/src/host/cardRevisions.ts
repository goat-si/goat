import type { ThreadCard } from "./wire.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
type Revision = { token: object; previous?: object; ids?: readonly string[] };
const revisions = new WeakMap<Cards, Revision>();

function revision(cards: Cards): Revision {
  let value = revisions.get(cards);
  if (!value) { value = { token: {} }; revisions.set(cards, value); }
  return value;
}

/** Identity and direct predecessor of this publication, without retaining either card map. */
export function cardRevision(cards: Cards): Readonly<Revision> {
  return revision(cards);
}

/** Record one publication without retaining its predecessor map. */
export function publishCardRevision(previous: Cards, next: Cards, ids: ReadonlySet<string> | null): void {
  if (previous === next || ids === null) {
    revisions.delete(next);
    return;
  }
  revisions.set(next, { token: {}, previous: revision(previous).token, ids: [...ids] });
}

/** A published replacement map cannot change in place while observed. Unversioned maps carry no such guarantee. */
export function isPublishedReplacement(cards: Cards): boolean {
  return revisions.get(cards)?.previous !== undefined;
}

/** Only direct immutable successors have an authoritative changed-key set. */
export function changedCardKeys(previous: Cards, next: Cards): readonly string[] | null {
  const old = revisions.get(previous), current = revisions.get(next);
  return old && current && current.previous === old.token ? current.ids ?? null : null;
}
