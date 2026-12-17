import type { BotWorkTask, HomeCurrentOpenableLink } from "@goat2/client-runtime/goatBot";
import type { BotThreadRow, ChannelTaskId, EnvironmentId, ThreadId } from "@goat2/contracts";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { fallbackTranslate } from "../../i18n/safeGT";
import { message } from "./mobileBotHomeItems";
import { mobileBotTaskListItems, type MobileBotHomeItem } from "./MobileBotTaskList";
import { mobileBotWorkDetails } from "./mobileBotWorkDetails";

type DetailProps = Parameters<typeof mobileBotWorkDetails>[0];
type Input = Omit<Parameters<typeof mobileBotTaskListItems>[0], "details"> & {
  readonly loading: boolean;
  readonly showList: boolean;
  readonly detailWork: { readonly inProgress: ReadonlyArray<BotWorkTask>; readonly done: ReadonlyArray<BotWorkTask> } | null;
  readonly detailRows: ReadonlyArray<BotThreadRow>;
  readonly detailOpenable: boolean;
  readonly detailSupported: boolean;
  readonly detailError: DetailProps["error"];
  readonly detailPending: boolean;
  readonly detailGroups: ReadonlyArray<{ readonly taskId: ChannelTaskId; readonly children: ReadonlyArray<unknown> }>;
  readonly detailLinks: (id: ChannelTaskId) => ReadonlyArray<HomeCurrentOpenableLink> | null;
  readonly detailOpenThread: (thread: { environmentId: EnvironmentId; id: ThreadId }) => void;
};

export function mobileBotTaskSectionItems(input: Input): readonly MobileBotHomeItem[] {
  const items: MobileBotHomeItem[] = [];
  const gt = input.gt ?? fallbackTranslate;
  if (input.loading) items.push(message("tasks-loading", <PerceivedLatencySkeleton variant="bot-hub" label={gt("Loading tasks…")} />));
  if (input.showList) items.push(...mobileBotTaskListItems({
    ...input,
    details: (id) => {
      const entry = input.detailWork && [...input.detailWork.inProgress, ...input.detailWork.done].find((item) => item.row.task.taskId === id);
      return entry ? mobileBotWorkDetails({
        entry, rows: input.detailRows, openable: input.detailOpenable, supported: input.detailSupported,
        error: input.detailError, pending: input.detailPending,
        groupChildren: input.detailGroups.find((group) => group.taskId === id)?.children.length ?? null,
        currentLinks: input.detailLinks(id), openThread: input.detailOpenThread,
      }) : [];
    },
  }));
  return items;
}
