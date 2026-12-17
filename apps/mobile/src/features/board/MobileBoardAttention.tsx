import { useState } from "react";
import { Pressable, Text, View } from "react-native";
import type { BoardMemberRow, BoardPatch } from "../../connection/board-core";
import { useSafeGT } from "../../i18n/safeGT";
import type { MobileBoardWriteResult } from "./useMobileBoard";
import { memberLabel, mobileAttention, seqLabel, type MobileAttentionItem } from "./boardPresentation";

/**
 * What needs the person on this board. Each conversation can be resolved; items whose authors left the board or
 * reported done fold into a quiet group with one Clear all and never count as needing the person.
 */
export function MobileBoardAttention({
  patch,
  members,
  titles,
  canResolve,
  onResolve,
  onJump,
}: {
  readonly patch: BoardPatch;
  /** The board's members as the sheet shows them (thread keys scoped like `titles`). */
  readonly members?: ReadonlyArray<BoardMemberRow>;
  readonly titles?: Readonly<Record<string, string>>;
  /** Resolve is offered: the host accepts it, the board is writable and the person may operate the thread. */
  readonly canResolve: boolean;
  readonly onResolve: (eventIds: ReadonlyArray<string>) => Promise<MobileBoardWriteResult>;
  readonly onJump: (seq: number) => void;
}) {
  const gt = useSafeGT();
  const [pending, setPending] = useState<ReadonlySet<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [staleOpen, setStaleOpen] = useState(false);
  const items = mobileAttention(patch);
  const live = items.filter((entry) => !entry.stale);
  const stale = items.filter((entry) => entry.stale);
  const rows = members ?? patch.members;

  const resolve = async (targets: ReadonlyArray<MobileAttentionItem>, which: "all" | "stale") => {
    const roots = targets.map((entry) => entry.item.rootEventId);
    setPending((current) => new Set([...current, ...roots]));
    setError(null);
    const result = await onResolve(targets.flatMap((entry) => (which === "stale" ? entry.staleEventIds : entry.eventIds)));
    setPending((current) => new Set([...current].filter((root) => !roots.includes(root))));
    if (!result.ok) {
      setError(result.code === "forbidden"
        ? gt("Update GOAT on the machine that owns this board to clear items from here.")
        : gt("Couldn't clear this item. Try again."));
    }
  };

  const row = (entry: MobileAttentionItem) => {
    const item = entry.item;
    const last = item.entries[item.entries.length - 1];
    const event = patch.events.find((candidate) => candidate.eventId === last?.eventId);
    const seq = last?.seq ?? item.latestSeq;
    const author = entry.author;
    const member = author?.type === "member" ? rows.find((candidate) => candidate.memberId === author.memberId) : undefined;
    const name = author?.type === "member" ? memberLabel(member, author.memberId, member ? titles?.[member.threadKey] : undefined) : null;
    const busy = pending.has(item.rootEventId);
    return (
      <View key={item.rootEventId} className="gap-1">
        <View className="flex-row flex-wrap items-center gap-2">
          {name ? <Text className="shrink text-xs font-medium text-foreground">{name}</Text> : null}
          {entry.stale ? (
            <Text className="rounded border border-border px-2 text-xs text-foreground-muted">
              {entry.presence === "departed" ? gt("Left the board") : gt("Finished")}
            </Text>
          ) : null}
        </View>
        <View className="flex-row items-center gap-2">
          <Text className={entry.stale ? "flex-1 text-foreground-muted" : "flex-1 text-foreground"}>
            {event?.text ?? gt("This update is unavailable.")}
          </Text>
          <Pressable
            className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border px-2"
            accessibilityRole="button"
            accessibilityLabel={gt("Go to #{seq}", { seq })}
            onPress={() => onJump(seq)}
          >
            <Text style={{ fontVariant: ["tabular-nums"] }} className="text-xs text-foreground">
              {seqLabel(seq)}
            </Text>
          </Pressable>
          {canResolve ? (
            <Pressable
              className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border px-3"
              accessibilityRole="button"
              accessibilityState={{ disabled: busy, busy }}
              disabled={busy}
              testID={"board-resolve-" + item.rootEventId}
              onPress={() => void resolve([entry], "all")}
            >
              <Text className="text-xs text-foreground">{busy ? gt("Resolving…") : gt("Resolve")}</Text>
            </Pressable>
          ) : null}
        </View>
      </View>
    );
  };

  const clearing = stale.some((entry) => pending.has(entry.item.rootEventId));
  return (
    <View className="mx-4 mb-4 gap-2 rounded-lg border border-border bg-card p-4">
      <Text className="text-xs font-medium text-foreground-muted">{gt("Needs you")}</Text>
      {error ? <Text accessibilityRole="alert" className="text-xs text-foreground">{error}</Text> : null}
      {live.length === 0 ? <Text className="text-foreground-muted">{gt("Nothing needs your attention.")}</Text> : live.map(row)}
      {stale.length > 0 ? (
        <View className="gap-2 border-t border-border pt-2">
          <View className="flex-row items-center justify-between gap-2">
            <Pressable
              className="min-h-11 flex-1 justify-center"
              accessibilityRole="button"
              accessibilityState={{ expanded: staleOpen }}
              testID="board-stale-toggle"
              onPress={() => setStaleOpen((open) => !open)}
            >
              <Text className="text-xs text-foreground-muted">{gt("Left or finished · {count}", { count: stale.length })}</Text>
            </Pressable>
            {canResolve ? (
              <Pressable
                className="min-h-11 min-w-11 items-center justify-center rounded-full border border-border px-3"
                accessibilityRole="button"
                accessibilityState={{ disabled: clearing, busy: clearing }}
                disabled={clearing}
                testID="board-clear-stale"
                onPress={() => void resolve(stale, "stale")}
              >
                <Text className="text-xs text-foreground">{clearing ? gt("Resolving…") : gt("Clear all")}</Text>
              </Pressable>
            ) : null}
          </View>
          {staleOpen ? stale.map(row) : null}
        </View>
      ) : null}
    </View>
  );
}
