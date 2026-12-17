import {
  botTaskWait,
  goatBotTaskWait,
  type BotWorkTask,
} from "@goat2/client-runtime/goatBot";
import type { ChannelTask, ChannelTaskChip, ChannelTaskId } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import { localizedTaskStatus, localizedTaskWait } from "./mobileBotTaskCopy";

/** The newest chip of each task in the bot's conversation. */
export type MobileTaskChips = ReadonlyMap<ChannelTaskId, ChannelTaskChip>;

export const NO_TASK_CHIPS: MobileTaskChips = new Map();

/**
 * What a listed task says, in the person's language: what it waits on the person for, as the face
 * reads it, else its status.
 */
export function mobileBotTaskStatus(
  row: BotWorkTask["row"],
  chips: MobileTaskChips,
  gt: SafeGTFn,
): string {
  const wait = botTaskWait(row, chips.get(row.task.taskId));
  return wait !== null
    ? localizedTaskWait(wait, gt)
    : localizedTaskStatus(row.task.status, Boolean(row.view.doneAt), gt);
}

/** The same for a task known only by its summary, with no view state to say it was marked done. */
export function mobileTaskSummaryStatus(
  task: Pick<ChannelTask, "taskId" | "status">,
  chips: MobileTaskChips,
  gt: SafeGTFn,
): string {
  const chip = chips.get(task.taskId);
  const wait = goatBotTaskWait({
    status: task.status,
    openQuestionCount: chip?.openQuestionCount ?? 0,
    observed: chip?.observed,
  });
  return wait !== null ? localizedTaskWait(wait, gt) : localizedTaskStatus(task.status, false, gt);
}
