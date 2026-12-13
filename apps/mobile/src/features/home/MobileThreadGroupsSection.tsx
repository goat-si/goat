// Mobile ThreadGroup collapsible sections and inline Orchestration Board (P15-6).
// Uses Uniwind semantic tokens only (neutral ink primaries, 44pt touch targets, zero raw colors).
import { useState } from "react";
import { Pressable, View } from "react-native";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { localizeThreadGroupRole, localizeThreadStatus } from "../../components/ui/statusLabels";
import { useSafeGT } from "../../i18n/safeGT";

export interface MobileThreadGroupMember {
  readonly machineId: string;
  readonly threadId: string;
  readonly role: string;
}

export interface MobileThreadGroup {
  readonly groupId: string;
  readonly ownerMachine: string;
  readonly title?: string | null;
  readonly members: readonly MobileThreadGroupMember[];
}

export interface MobileThreadGroupCard {
  readonly id: string;
  readonly title?: string | null;
  readonly status?: string;
  readonly machine?: { readonly nodeId: string } | null;
}

export interface MobileThreadGroupsSectionProps {
  readonly groups: readonly MobileThreadGroup[];
  readonly cards: readonly MobileThreadGroupCard[];
  readonly onOpenThread: (threadId: string) => void;
  readonly onForceStop?: (params: {
    readonly threadId: string;
    readonly host?: string;
    readonly reason?: string;
  }) => Promise<void> | void;
}

export function MobileThreadGroupsSection({
  groups,
  cards,
  onOpenThread,
  onForceStop,
}: MobileThreadGroupsSectionProps) {
  const gt = useSafeGT();
  const [collapsed, setCollapsed] = useState<Readonly<Record<string, boolean>>>({});
  const [boardGroupId, setBoardGroupId] = useState<string | null>(null);
  const [stoppingId, setStoppingId] = useState<string | null>(null);

  if (groups.length === 0) return null;

  const toggleGroup = (id: string) => {
    setCollapsed((prev) => ({ ...prev, [id]: !prev[id] }));
  };

  const handleForceStop = async (threadId: string, machineId: string, ownerMachine: string) => {
    if (!onForceStop) return;
    setStoppingId(threadId);
    const params = {
      threadId,
      ...(machineId !== ownerMachine ? { host: machineId } : {}),
      reason: "Stopped from mobile Orchestration Board",
    };
    try {
      await onForceStop(params);
    } catch (err: unknown) {
      setStoppingId(null);
      throw err;
    }
    setStoppingId(null);
  };

  return (
    <View testID="mobile-thread-groups" className="gap-3">
      <Text className="text-xs font-medium uppercase tracking-wider text-foreground-muted">
        {gt("Thread groups")}
      </Text>
      {groups.map((group) => {
        const isCollapsed = collapsed[group.groupId] === true;
        const cardByKey = new Map<string, MobileThreadGroupCard>();
        for (const c of cards) {
          cardByKey.set(`${c.machine?.nodeId ?? group.ownerMachine}:${c.id}`, c);
        }
        const byMachine = new Map<string, Array<{ member: MobileThreadGroupMember; card: MobileThreadGroupCard | undefined }>>();
        let runningCount = 0;
        for (const member of group.members) {
          const card = cardByKey.get(`${member.machineId}:${member.threadId}`);
          if (card?.status === "running") runningCount += 1;
          let list = byMachine.get(member.machineId);
          if (!list) {
            list = [];
            byMachine.set(member.machineId, list);
          }
          list.push({ member, card });
        }
        const machines = [...byMachine.entries()].map(([machineId, members]) => ({ machineId, members }));
        const showBoard = boardGroupId === group.groupId;
        const label = group.title?.trim() || gt("Thread group ({count})", { count: group.members.length });

        return (
          <View
            key={group.groupId}
            testID={"mobile-thread-group-" + group.groupId}
            className="gap-2.5 rounded-2xl border border-border bg-card px-4 py-3"
          >
            <View className="flex-row items-center justify-between gap-2">
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ expanded: !isCollapsed }}
                testID={"mobile-thread-group-toggle-" + group.groupId}
                onPress={() => toggleGroup(group.groupId)}
                className="min-h-11 flex-1 flex-row items-center gap-2"
              >
                <SymbolView
                  name={isCollapsed ? "chevron.right" : "chevron.down"}
                  size={12}
                  tintColorClassName="accent-icon-muted"
                />
                <View className="min-w-0 flex-1">
                  <Text numberOfLines={1} className="text-sm font-semibold text-foreground">
                    {label}
                  </Text>
                  <Text className="text-xs text-foreground-muted">
                    {runningCount > 0
                      ? gt("{total} threads · {running} running", {
                          total: group.members.length,
                          running: runningCount,
                        })
                      : gt("{total} threads", { total: group.members.length })}
                  </Text>
                </View>
              </Pressable>
              <Pressable
                accessibilityRole="button"
                accessibilityState={{ selected: showBoard }}
                testID={"mobile-thread-group-board-btn-" + group.groupId}
                onPress={() => setBoardGroupId(showBoard ? null : group.groupId)}
                className={
                  showBoard
                    ? "min-h-11 items-center justify-center rounded-full bg-foreground px-3 py-1.5"
                    : "min-h-11 items-center justify-center rounded-full border border-border bg-grouped-card px-3 py-1.5"
                }
              >
                <Text
                  className={
                    showBoard
                      ? "text-xs font-medium text-screen"
                      : "text-xs font-medium text-foreground"
                  }
                >
                  {gt("Board")}
                </Text>
              </Pressable>
            </View>

            {!isCollapsed ? (
              <View className="gap-2 border-t border-border pt-2">
                {machines.map(({ machineId, members }) => (
                  <View key={machineId} className="gap-1.5">
                    {machines.length > 1 ? (
                      <Text className="text-xs font-medium text-foreground-muted">{machineId}</Text>
                    ) : null}
                    {members.map(({ member, card }) => {
                      const title = card?.title?.trim() || gt("Untitled thread");
                      const isRunning = card?.status === "running";
                      const roleLabel = localizeThreadGroupRole(member.role, gt);
                      const statusLabel = localizeThreadStatus(card?.status ?? "idle", gt);
                      return (
                        <View
                          key={member.threadId}
                          testID={"mobile-thread-group-member-" + member.threadId}
                          className="flex-row items-center justify-between gap-2 rounded-xl bg-grouped-card px-3 py-2"
                        >
                          <Pressable
                            accessibilityRole="button"
                            onPress={() => onOpenThread(member.threadId)}
                            className="min-h-11 min-w-0 flex-1 justify-center"
                          >
                            <Text numberOfLines={1} className="text-sm font-medium text-foreground">
                              {title}
                            </Text>
                            <Text className="text-xs text-foreground-muted">
                              {roleLabel} · {statusLabel}
                            </Text>
                          </Pressable>
                          {showBoard && onForceStop && isRunning ? (
                            <Pressable
                              accessibilityRole="button"
                              disabled={stoppingId === member.threadId}
                              testID={"mobile-thread-group-force-stop-" + member.threadId}
                              onPress={() =>
                                void handleForceStop(
                                  member.threadId,
                                  member.machineId,
                                  group.ownerMachine,
                                )
                              }
                              className="min-h-11 items-center justify-center rounded-full border border-border bg-card px-3 py-1.5"
                            >
                              <Text className="text-xs font-medium text-danger-foreground">
                                {stoppingId === member.threadId ? gt("Stopping…") : gt("Force stop")}
                              </Text>
                            </Pressable>
                          ) : null}
                        </View>
                      );
                    })}
                  </View>
                ))}
              </View>
            ) : null}
          </View>
        );
      })}
    </View>
  );
}
