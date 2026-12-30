// Virtualized rows reuse DOM nodes. Compute speaker gaps and bubble groups in final page order
// after adding the outbox and captions so rows paint with their spacing on the first commit.
import type { BotRowRhythm, MessagesTimelineRow } from "./messages-timeline/types.ts";

type RowsFilter = (rows: MessagesTimelineRow[]) => MessagesTimelineRow[];
const NO_BASE = {};
const NO_BREAKS: ReadonlySet<string> = new Set();
const composed = new WeakMap<object, WeakMap<ReadonlySet<string>, RowsFilter>>();

/** The surface's row filter followed by the rhythm pass, one function per (filter, breaks) pair: the timeline re-derives
 * its rows only when one of them changes. */
export function botChatRhythmFilter(base: RowsFilter | undefined, groupBreakIds: ReadonlySet<string> = NO_BREAKS): RowsFilter {
  let byBreaks = composed.get(base ?? NO_BASE);
  if (byBreaks === undefined) {
    byBreaks = new WeakMap();
    composed.set(base ?? NO_BASE, byBreaks);
  }
  let filter = byBreaks.get(groupBreakIds);
  if (filter === undefined) {
    filter = (rows) => withBotChatRhythm(base ? base(rows) : rows, groupBreakIds);
    byBreaks.set(groupBreakIds, filter);
  }
  return filter;
}

type Group = { readonly bubbles: number[]; pendingMeta: number[]; readonly hiddenMeta: number[] };

// Unread dividers start new bubble groups. Preserve unchanged row and array identities.
export function withBotChatRhythm(rows: MessagesTimelineRow[], groupBreakIds: ReadonlySet<string>): MessagesTimelineRow[] {
  const gap: Array<BotRowRhythm["gap"]> = [];
  const group: Array<BotRowRhythm["group"]> = [];
  const metaHidden: boolean[] = [];
  let previous: MessagesTimelineRow | null = null;
  let current: Group | null = null;
  const flush = () => {
    if (current === null) return;
    const { bubbles, hiddenMeta } = current;
    bubbles.forEach((index, i) => {
      group[index] = bubbles.length === 1 ? "single" : i === 0 ? "first" : i === bubbles.length - 1 ? "last" : "middle";
    });
    for (const index of hiddenMeta) metaHidden[index] = true;
    current = null;
  };
  rows.forEach((row, index) => {
    if (row.kind === "assistant-meta") {
      current?.pendingMeta.push(index);
      return;
    }
    // The gap above a bubble says who spoke before it; an answer's meta row is not a speaker.
    if (row.kind === "message") {
      gap[index] = previous?.kind === "message" && previous.message.role === row.message.role ? "tight" : "speaker";
    }
    previous = row;
    if (row.kind === "message" && row.message.role === "assistant") {
      if (groupBreakIds.has(row.message.id)) flush();
      if (current === null) {
        current = { bubbles: [index], pendingMeta: [], hiddenMeta: [] };
      } else {
        // Meta rows between two bubbles of one group stay hidden; the group's last meta row shows.
        current.hiddenMeta.push(...current.pendingMeta);
        current.pendingMeta = [];
        current.bubbles.push(index);
      }
      return;
    }
    flush();
  });
  flush();

  let changed = false;
  const out = rows.map((row, index) => {
    const next = rhythmOf(gap[index], group[index], metaHidden[index] === true);
    if (sameRhythm(row.botRhythm, next)) return row;
    changed = true;
    if (next === undefined) {
      const { botRhythm: _dropped, ...rest } = row;
      return rest as MessagesTimelineRow;
    }
    return { ...row, botRhythm: next };
  });
  return changed ? out : rows;
}

function rhythmOf(gap: BotRowRhythm["gap"], group: BotRowRhythm["group"], metaHidden: boolean): BotRowRhythm | undefined {
  if (gap === undefined && group === undefined && !metaHidden) return undefined;
  return { ...(gap ? { gap } : {}), ...(group ? { group } : {}), ...(metaHidden ? { metaHidden: true as const } : {}) };
}

function sameRhythm(a: BotRowRhythm | undefined, b: BotRowRhythm | undefined): boolean {
  return a?.gap === b?.gap && a?.group === b?.group && a?.metaHidden === b?.metaHidden;
}
