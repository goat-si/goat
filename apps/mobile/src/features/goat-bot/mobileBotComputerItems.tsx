import type { BotId, EnvironmentId } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import { MobileBotComputer } from "./MobileBotComputer";
import { MobileBotConnectedComputers } from "./MobileBotConnectedComputers";
import { sectionLabel } from "./MobileBotFollowedThread";
import { carded, type MobileBotHomeItem } from "./MobileBotTaskList";

/**
 * Home's two computer sections, kept apart: the computers this bot can work on, with how each can
 * be reached now, then this bot's running work under the computer each task runs on.
 */
export function mobileBotComputerItems(
  props: {
    readonly environmentId: EnvironmentId | null;
    readonly connected: boolean;
    readonly botId: BotId | null;
    readonly botName: string;
    readonly workKey: string;
    readonly onManage?: (() => void) | undefined;
    readonly onPair?: (() => void) | undefined;
  },
  gt: SafeGTFn,
): MobileBotHomeItem[] {
  return [
    sectionLabel("computers-label", gt("Connected computers")),
    ...carded([
      {
        key: "computers",
        render: () => (
          <MobileBotConnectedComputers
            environmentId={props.environmentId}
            botName={props.botName}
            onManage={props.onManage}
            onPair={props.onPair}
          />
        ),
      },
    ]),
    sectionLabel("machines-label", gt("{botName}'s active work", { botName: props.botName })),
    ...carded([
      {
        key: "machines",
        render: () => (
          <MobileBotComputer
            environmentId={props.environmentId}
            connected={props.connected}
            botId={props.botId}
            botName={props.botName}
            workKey={props.workKey}
          />
        ),
      },
    ]),
  ];
}
