export interface RailSlot {
  readonly index: number;
  readonly name: string;
  readonly shortcut: string | null;
}

/** The jump slot of each rail icon that has one (jumpable), counted top to bottom in the rail's order. */
export function railSlots(order: readonly string[], jumpable: readonly string[], shortcuts: readonly (string | null)[]) {
  const ids = new Set(jumpable);
  const index = new Map(order.filter((id) => ids.has(id)).map((id, at) => [id, at]));
  return (id: string, name: string): RailSlot => {
    const at = index.get(id) ?? 0;
    return { index: at, name, shortcut: shortcuts[at] ?? null };
  };
}
