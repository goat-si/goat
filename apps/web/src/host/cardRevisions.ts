import type { ThreadCard } from "./wire.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
type Revision = { token: object; previous?: object; ids?: readonly string[] };
const revisions = new WeakMap<Cards, Revision>();

function revision(cards: Cards): Revision {
  let value = revisions.get(cards);
  if (!value) { value = { token: {} }; revisions.set(cards, value); }
  return value;
}

/** Record one publication without retaining its predecessor map. */
export function publishCardRevision(previous: Cards, next: Cards, ids: ReadonlySet<string> | null): void {
  if (previous === next || ids === null) {
    revisions.delete(next);
    return;
  }
  revisions.set(next, { token: {}, previous: revision(previous).token, ids: [...ids] });
}

/** Only direct immutable successors have an authoritative changed-key set. */
export function changedCardKeys(previous: Cards, next: Cards): readonly string[] | null {
  const old = revisions.get(previous), current = revisions.get(next);
  return old && current && current.previous === old.token ? current.ids ?? null : null;
}
