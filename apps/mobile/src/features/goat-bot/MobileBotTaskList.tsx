import {
  botHomeWork,
  type BotHomeWork,
  type BotSnoozeFoldContinuation,
  type GoatBotTaskCard,
} from "@goat2/client-runtime/goatBot";
import type {
  BotThreadRow,
  ChannelTaskId,
  ChannelUpdateTaskViewInput,
  EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import type { ReactNode } from "react";
import { Pressable, Text } from "react-native";

import { GoatBotTaskRow } from "./GoatBotTaskRow";
import { MobileBotPanelEmpty } from "./MobileBotPanelEmpty";
import { MobileBotRowMenu } from "./MobileBotRowMenu";
import type { MobileTaskChips } from "./mobileBotTaskStatus";
import { MobileBotWorkRow } from "./MobileBotWorkRow";
import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

type ThreadSelection = { readonly environmentId: EnvironmentId; readonly id: ThreadId };
type TaskRow = Extract<BotThreadRow, { kind: "task" }>;

/** Compact finished-task cutoff matching web BotOverviewTasks (`BOT_TASKS_DONE_LIMIT = 2`, #4820). */
export const MOBILE_COLLAPSED_FINISHED = 2;

/** Whether a task's row sits behind Show more under the mobile compact finished cutoff. */
export function isMobileWorkRowCollapsed(
  rows: ReadonlyArray<BotThreadRow>,
  environmentId: EnvironmentId,
  remoteWork: Parameters<typeof botHomeWork>[3],
  taskId: ChannelTaskId,
  chips: MobileTaskChips,
): boolean {
  return botHomeWork(rows, [], environmentId, remoteWork, chips)
    .finished.slice(MOBILE_COLLAPSED_FINISHED)
    .some((task) => task.row.task.taskId === taskId);
}
/** One entry of the bot's Home list, which mounts only the entries near the screen. */
export interface MobileBotHomeItem {
  readonly key: string;
  readonly card?: "only" | "first" | "middle" | "last";
  /** Builds the entry when the list mounts it, so off-screen entries cost nothing. */
  readonly render: () => ReactNode;
}

/**
 * The only list of the work a bot started, as Home list entries: its tasks with their state and
 * actions, coding threads no listed task owns, and tasks the conversation still shows that the
 * server no longer lists.
 */
export function mobileBotTaskListItems(props: {
  readonly botName: string;
  readonly work: BotHomeWork;
  /** The conversation's newest task chips, which say what a running task's worker asks. */
  readonly chips: MobileTaskChips;
  /** Home is shown and the app active: rows' times follow the clock only then. */
  readonly ticking: boolean;
  readonly showAllFinished: boolean;
  readonly snoozed?: ReadonlyArray<TaskRow>;
  readonly snoozedContinuation?: BotSnoozeFoldContinuation | undefined;
  readonly snoozedLimitReached?: boolean | undefined;
  readonly activeSnoozes?: ReadonlySet<ChannelTaskId> | undefined;
  readonly retrySnoozeCheck?: (() => void) | undefined;
  readonly uncheckedSnoozes?: ReadonlySet<ChannelTaskId> | undefined;
  readonly showSnoozed?: boolean;
  readonly onToggleSnoozed?: () => void;
  readonly onToggleFinished: () => void;
  readonly expanded: ReadonlySet<ChannelTaskId>;
  readonly onToggleExpanded: (id: ChannelTaskId) => void;
  readonly details: (id: ChannelTaskId) => ReadonlyArray<MobileBotHomeItem>;
  readonly canUpdate: boolean;
  /** A row opens its peek only while the list can be read; offline rows stay listed but closed. */
  readonly openable?: boolean;
  readonly rows: ReadonlyArray<BotThreadRow>;
  /** Task cards in the conversation; ones the list lacks show under "Earlier in chat". */
  readonly chatTasks: ReadonlyArray<GoatBotTaskCard>;
  /** A listed task opens its peek on the bot's home. */
  readonly onPeekTask: (id: ChannelTaskId) => void;
  readonly onOpenBoard?: ((input: { taskId: ChannelTaskId; worker: { environmentId: EnvironmentId; threadId: ThreadId }; title: string }) => void) | undefined;
  /** A task only the conversation still shows, or an older one, opens its own screen. */
  readonly onOpenTask: (id: ChannelTaskId, title?: string) => void;
  readonly onOpenThread: (thread: ThreadSelection) => void;
  readonly onUpdate: (input: ChannelUpdateTaskViewInput) => void;
  /** The last read failed: an empty list then says nothing about whether work exists. */
  readonly failed?: boolean;
  /** Older work read behind Show more; absent where Home does not walk history. */
  readonly history?: MobileBotHomeHistory | undefined;
  readonly gt?: SafeGTFn;
}): ReadonlyArray<MobileBotHomeItem> {
  const gt = props.gt ?? fallbackTranslate;
  const history = props.history;
  const listed = new Set(
    [...props.work.running, ...props.work.waiting, ...props.work.finished].map((entry) =>
      String(entry.row.task.taskId),
    ),
  );
  const others = props.rows.filter(
    (row): row is Extract<BotThreadRow, { kind: "coding" }> =>
      row.kind === "coding" && !listed.has(String(row.taskId)),
  );
  const snoozed = props.snoozed ?? [];
  const snoozedIds = new Set(snoozed.map((row) => String(row.task.taskId)));
  const earlier = props.chatTasks.filter(
    (card) =>
      !listed.has(card.key) &&
      !snoozedIds.has(card.key) &&
      !props.activeSnoozes?.has(card.key as ChannelTaskId) &&
      !props.uncheckedSnoozes?.has(card.key as ChannelTaskId),
  );
  const retrySnoozeCheck = props.retrySnoozeCheck;
  const snoozeFailure: MobileBotHomeItem[] =
    retrySnoozeCheck === undefined
      ? []
      : [
          {
            key: "snooze-check-failed",
            render: () => (
              <>
                <Text accessibilityLiveRegion="polite" className="text-foreground-muted">
                  {gt("Couldn't check snoozed work.")}
                </Text>
                <Pressable
                  accessibilityRole="button"
                  onPress={retrySnoozeCheck}
                  className="min-h-[44px] justify-center"
                >
                  <Text className="text-foreground">{gt("Try again")}</Text>
                </Pressable>
              </>
            ),
          },
        ];
  if (listed.size + others.length + earlier.length + snoozed.length === 0) {
    if (snoozeFailure.length > 0) return [...snoozeFailure, ...historyTail(props, 0, gt)];
    if (props.failed) return [];
    return [
      {
        key: "tasks-empty",
        render: () => (
          <MobileBotPanelEmpty
            title={gt("No recent tasks")}
            next={
              history?.supported
                ? gt("Ask {botName} in chat to start work.", { botName: props.botName })
                : gt(
                    "Ask {botName} in chat to start work. Unpinned tasks that finished more than three days ago aren't listed here.",
                    { botName: props.botName },
                  )
            }
          />
        ),
      },
      // Older work can still be read behind Show more when nothing recent is listed.
      ...historyTail(props, 0, gt),
    ];
  }
  const act = (row: TaskRow, action: string) => {
    if (action === "pin") props.onUpdate({ taskId: row.task.taskId, pinned: !row.view.pinnedAt });
    if (action === "done") props.onUpdate({ taskId: row.task.taskId, done: !row.view.doneAt });
    if (action === "read")
      props.onUpdate({ taskId: row.task.taskId, readThrough: row.lastActivityAt });
  };
  const openable = props.openable ?? true;
  // A row the current list does not hold came from older work: it offers Show work, Open and Pin.
  const older = (row: TaskRow) =>
    history?.supported === true && !history.currentTaskIds.has(row.task.taskId);
  // The row menu and the open control's assistive actions offer the same choices.
  const actions = (row: TaskRow, worker: TaskRow["worker"]) => [
    { id: "work", title: props.expanded.has(row.task.taskId) ? gt("Hide work") : gt("Show work") },
    ...(older(row)
      ? openable
        ? [
            { id: "open", title: gt("Open") },
            { id: "pin", title: gt("Pin"), attributes: { disabled: !props.canUpdate } },
          ]
        : []
      : props.canUpdate
        ? [
            { id: "pin", title: row.view.pinnedAt ? gt("Unpin") : gt("Pin") },
            { id: "done", title: row.view.doneAt ? gt("Reopen") : gt("Mark done") },
            ...(row.unread ? [{ id: "read", title: gt("Mark read") }] : []),
          ]
        : []),
    ...(openable && worker && props.onOpenBoard ? [{ id: "board", title: gt("Board") }] : []),
  ];
  const choose = (row: TaskRow, worker: TaskRow["worker"], id: string) => {
    if (id === "board" && openable && worker && props.onOpenBoard) {
      props.onOpenBoard({ taskId: row.task.taskId, worker: { environmentId: worker.environmentId, threadId: worker.threadId }, title: row.task.title });
      return;
    }
    if (id === "work") props.onToggleExpanded(row.task.taskId);
    else if (older(row)) {
      if (id === "open" && openable) props.onOpenTask(row.task.taskId, row.task.title);
      // Pinning an older task only refreshes the list; the pinned task then comes from it.
      if (id === "pin" && props.canUpdate)
        props.onUpdate({ taskId: row.task.taskId, pinned: true });
    } else if (props.canUpdate) act(row, id);
  };
  const label = (key: string, text: string): MobileBotHomeItem => ({
    key,
    render: () => <Text className="pt-1.5 text-xs font-medium text-foreground-muted">{text}</Text>,
  });
  const items: MobileBotHomeItem[] = [];
  for (const [section, tasks] of [
    ["running", props.work.running],
    ["waiting", props.work.waiting],
    [
      "finished",
      props.showAllFinished
        ? props.work.finished
        : props.work.finished.slice(0, MOBILE_COLLAPSED_FINISHED),
    ],
  ] as const) {
    for (const { row, remote } of tasks) {
      const codingRow = props.rows.find(
        (entry): entry is Extract<BotThreadRow, { kind: "coding" }> =>
          entry.kind === "coding" &&
          entry.taskId === row.task.taskId &&
          (entry.workKind === "coding" || entry.workKind === "chore"),
      );
      const worker = row.worker ?? props.rows.find((entry): entry is Extract<BotThreadRow, { kind: "coding" }> => entry.kind === "coding" && entry.taskId === row.task.taskId);
      const workKind = codingRow?.workKind ?? null;
      const remoteHosts = [...new Set(remote.map((entry) => entry.host).filter(Boolean))];
      items.push({
        key: JSON.stringify(["task", row.task.taskId]),
        render: () => (
          <MobileBotRowMenu
            label={gt("Actions for {title}", { title: row.task.title })}
            title={row.task.title}
            actions={actions(row, worker)}
            onSelect={(id) => choose(row, worker, id)}
            row={
              <MobileBotWorkRow
                row={row}
                section={section}
                chips={props.chips}
                ticking={props.ticking}
                openable={openable}
                workKind={workKind}
                remoteHosts={remoteHosts}
                actions={actions(row, worker)
                  .filter(
                    (action) => !("attributes" in action && action.attributes?.disabled === true),
                  )
                  .map((action) => ({ name: action.id, label: action.title }))}
                onAction={(name) => choose(row, worker, name)}
                onPress={() => props.onPeekTask(row.task.taskId)}
              />
            }
          />
        ),
      });
      // Only older work's note is true: a current task's omitted threads have no Home link, so
      // Threads keeps them, and the note goes once the task is current again.
      if (
        history?.launchesTruncated.has(row.task.taskId) &&
        !(history.currentEligible === true && history.currentTaskIds.has(row.task.taskId))
      )
        items.push({
          key: JSON.stringify(["task-truncated", row.task.taskId]),
          render: () => (
            <Text className="pb-2 pl-6 text-xs text-foreground-muted">
              {gt("Some threads are listed in Threads.")}
            </Text>
          ),
        });
      if (props.expanded.has(row.task.taskId)) items.push(...props.details(row.task.taskId));
    }
  }
  if (snoozed.length > 0) {
    items.push({
      key: "tasks-snoozed",
      render: () => (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ expanded: props.showSnoozed }}
          onPress={props.onToggleSnoozed}
          className="min-h-[44px] justify-center"
        >
          <Text className="font-semibold text-foreground">{gt("Snoozed")}</Text>
        </Pressable>
      ),
    });
    if (props.showSnoozed)
      for (const row of snoozed)
        items.push({
          key: JSON.stringify(["snoozed", row.task.taskId]),
          render: () => (
            <Pressable
              accessibilityRole="button"
              accessibilityState={{ disabled: !openable }}
              disabled={!openable}
              onPress={() => props.onOpenTask(row.task.taskId, row.task.title)}
              className="min-h-[44px] justify-center"
            >
              <Text numberOfLines={1} className="text-foreground">
                {row.task.title}
              </Text>
            </Pressable>
          ),
        });
    const continuation = props.snoozedContinuation;
    if (props.showSnoozed && props.snoozedLimitReached)
      items.push(label("snoozed-limit", gt("Snoozed work limit reached.")));
    if (props.showSnoozed && continuation) {
      if (continuation.failed)
        items.push(label("snoozed-failed", gt("Couldn't load snoozed work.")));
      items.push({
        key: "snoozed-more",
        render: () => (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Show more snoozed tasks")}
            accessibilityState={{ busy: continuation.loading }}
            disabled={continuation.loading}
            onPress={continuation.loadMore}
            className="min-h-[44px] items-center justify-center"
          >
            <Text className="text-foreground">{gt("Show more")}</Text>
          </Pressable>
        ),
      });
    }
  }
  items.push(...historyTail(props, props.work.finished.length, gt));
  if (others.length > 0) items.push(label("section:other", gt("Other threads")));
  for (const row of others) {
    const threadTitle = row.title || gt("GOAT thread");
    items.push({
      key: JSON.stringify(["thread", row.environmentId, row.threadId]),
      render: () => (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={gt("GOAT thread: {title}", { title: threadTitle })}
          accessibilityState={{ disabled: !openable }}
          disabled={!openable}
          className="min-h-[44px] justify-center"
          onPress={() => props.onOpenThread({ environmentId: row.environmentId, id: row.threadId })}
        >
          <Text numberOfLines={1} className="text-foreground">
            {threadTitle}
          </Text>
        </Pressable>
      ),
    });
  }
  items.push(...snoozeFailure);
  if (earlier.length > 0) items.push(label("section:earlier", gt("Earlier in chat")));
  for (const card of earlier) {
    items.push({
      key: JSON.stringify(["earlier", card.key]),
      render: () => (
        <GoatBotTaskRow
          card={card}
          disabled={!openable}
          onSelectThread={(thread) =>
            props.onOpenThread({ environmentId: thread.environmentId, id: thread.id })
          }
          onOpenTask={() => props.onOpenTask(card.key as ChannelTaskId)}
        />
      ),
    });
  }
  return items;
}

export function carded(items: ReadonlyArray<MobileBotHomeItem>): MobileBotHomeItem[] {
  return items.map((item, index) => ({
    ...item,
    card:
      items.length === 1
        ? "only"
        : index === 0
          ? "first"
          : index === items.length - 1
            ? "last"
            : "middle",
  }));
}

/** What Home's older-work walk tells the list. */
export interface MobileBotHomeHistory {
  readonly supported: boolean;
  readonly currentTaskIds: ReadonlySet<ChannelTaskId>;
  readonly launchesTruncated: ReadonlySet<ChannelTaskId>;
  /** The bot's current list is read through Home's shared value, which links its tasks' threads. */
  readonly currentEligible?: boolean;
  readonly hasMore: boolean;
  readonly loading: boolean;
  readonly incomplete: boolean;
  readonly failed: boolean;
  readonly onLoadMore: () => void;
}

/**
 * The two older-work notices, then one Show more entry: it reads older work while history can
 * continue, and otherwise shows or hides finished tasks past the first two. The entry keeps one
 * key either way, so the row a person pressed stays the same row.
 */
function historyTail(
  props: {
    readonly history?: MobileBotHomeHistory | undefined;
    readonly showAllFinished: boolean;
    readonly onToggleFinished: () => void;
  },
  finished: number,
  gt: SafeGTFn,
): MobileBotHomeItem[] {
  const history = props.history;
  const items: MobileBotHomeItem[] = [];
  if (history?.incomplete)
    items.push({
      key: "history-incomplete",
      render: () => (
        <Text className="py-2 text-xs text-foreground-muted">{gt("Older work may be missing")}</Text>
      ),
    });
  if (history?.failed)
    items.push({
      key: "history-failed",
      render: () => (
        <Text className="py-2 text-xs text-foreground-muted">{gt("Couldn't load older work.")}</Text>
      ),
    });
  const continues = history?.hasMore === true;
  if (continues || finished > MOBILE_COLLAPSED_FINISHED)
    items.push({
      key: "finished-toggle",
      render: () => (
        <Pressable
          accessibilityRole="button"
          accessibilityState={{ busy: continues && history?.loading === true }}
          onPress={() => {
            if (!continues) return props.onToggleFinished();
            if (history?.loading) return;
            if (!props.showAllFinished) props.onToggleFinished();
            history?.onLoadMore();
          }}
          className="min-h-[44px] items-center justify-center"
        >
          <Text className="text-foreground">
            {continues || !props.showAllFinished ? gt("Show more") : gt("Show less")}
          </Text>
        </Pressable>
      ),
    });
  return items;
}
