// The sidebar's cards with the native work that runs in the threads this client has open. The host's card counts child
// threads only, so a thread whose workflow or subagent goes on after its turn would read as done.
import { liveWorkTasks, type LiveWorkTask } from "@goat2/client/runtime/state/liveWork";
import { changedCardKeys, publishCardRevision } from "../host/cardRevisions.ts";
import type { HostState } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";

type Cards = Readonly<Record<string, ThreadCard>>;
export type LiveWorkCard = ThreadCard & { readonly liveWork?: ReadonlyArray<LiveWorkTask> };

/** One reader per list: unchanged cards and work give the same objects, so progress alone redraws no row. */
export function createLiveWorkCards(): (state: Pick<HostState, "cards" | "threads">) => Cards {
  // The host's map and the one shown for it. The shown map names its changed keys like the host's does, so the list
  // does not compare every card again.
  let source: Cards | null = null;
  let shown: Cards | null = null;
  let signature = "";
  let drawn = new Map<string, { readonly card: ThreadCard; readonly work: string; readonly value: LiveWorkCard }>();
  return (state) => {
    const work: Array<readonly [string, ReadonlyArray<LiveWorkTask>, string]> = [];
    for (const key in state.threads) {
      const view = state.threads[key];
      if (!view || (!view.liveWork && !view.endingWork) || state.cards[key] === undefined) continue;
      const tasks = liveWorkTasks(view);
      if (tasks.length === 0) continue;
      work.push([key, tasks, JSON.stringify(tasks)]);
    }
    if (work.length === 0) {
      drawn = new Map();
      signature = "";
      source = state.cards;
      shown = state.cards;
      return state.cards;
    }
    const next = work.map(([key, , text]) => key + text).join("\n");
    if (shown && source === state.cards && next === signature) return shown;
    const cards: Record<string, ThreadCard> = { ...state.cards };
    const values: typeof drawn = new Map();
    for (const [key, tasks, text] of work) {
      const card = state.cards[key];
      if (!card) continue;
      const known = drawn.get(key);
      const entry = known?.card === card && known.work === text ? known : { card, work: text, value: { ...card, liveWork: tasks } };
      values.set(key, entry);
      cards[key] = entry.value;
    }
    if (shown && source) {
      const moved = source === state.cards ? [] : changedCardKeys(source, state.cards);
      const redrawn = [...new Set([...drawn.keys(), ...values.keys()])].filter((key) => drawn.get(key) !== values.get(key));
      publishCardRevision(shown, cards, moved === null ? null : new Set([...moved, ...redrawn]));
    }
    source = state.cards;
    signature = next;
    drawn = values;
    shown = cards;
    return cards;
  };
}
