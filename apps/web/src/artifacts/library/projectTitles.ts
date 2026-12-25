// Titles for projects the host does not list, above all those on other machines: the threads it shows from there name them.
import { cardProjectLabel, type MachineRef, type ThreadCard } from "@goat2/contracts-rs";

type Cards = Readonly<Record<string, ThreadCard>>;

const titles = new WeakMap<Cards, ReadonlyMap<string, string>>();

export function projectTitleOfThreads(cards: Cards, machine: MachineRef | null, projectId: string): string | null {
  let known = titles.get(cards);
  if (!known) {
    const found = new Map<string, string>();
    for (const card of Object.values(cards)) {
      const title = card.projectId ? cardProjectLabel(card) : "";
      if (title) found.set((card.machine?.nodeId ?? "") + "\u0000" + String(card.projectId), title);
    }
    titles.set(cards, (known = found));
  }
  return known.get((machine?.nodeId ?? "") + "\u0000" + projectId) ?? null;
}
