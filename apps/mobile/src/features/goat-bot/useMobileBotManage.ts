import { useAtomValue } from "@effect/atom-react";
import { botManageFailure } from "@goat2/client-runtime/goatBot";
import type { BotProfileValues } from "@goat2/client-runtime/state/channels";
import { runAtomCommand, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import {
  AuthSettingsWriteScope,
  type BotProfile,
  type ChannelBotResult,
  type ChannelCreateBotInput,
  type EnvironmentId,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";
import { rememberExecutionMachine } from "../../state/lastExecutionMachine";
import { useSafeGT } from "../../i18n/safeGT";
import { Alert } from "react-native";

import { appAtomRegistry } from "../../state/atom-registry";
import { channelEnvironment } from "../../state/channels";
import { useEnvironmentScope } from "../../state/session";
import { goatBotComputerConnectedNow, useGoatBotComputerConnected } from "./goatBotComputerLink";

const NO_PERMISSION = Atom.make(false);

/**
 * Create, edit, hide, delete and restore bots on the GOAT Bot computer, with what to show on
 * failure. None of them is offered or sent while that computer is offline.
 */
export function useMobileBotManage(
  environmentId: EnvironmentId | null,
  botName = "GOAT Bot",
  primary: EnvironmentId | null = environmentId,
) {
  const gt = useSafeGT();
  const connected = useGoatBotComputerConnected(environmentId);
  const mayCreate = useAtomValue(
    environmentId === null
      ? NO_PERMISSION
      : channelEnvironment.createBot.permissionAtom(environmentId),
  );
  const mayConfigure = useEnvironmentScope(environmentId, AuthSettingsWriteScope);
  const mayManage = useAtomValue(
    environmentId === null
      ? NO_PERMISSION
      : channelEnvironment.setBotHidden.permissionAtom(environmentId),
  );
  const mayEdit = useAtomValue(
    environmentId === null
      ? NO_PERMISSION
      : channelEnvironment.updateBot.permissionAtom(environmentId),
  );
  const offline = `${botName}'s computer isn't connected.`;
  const change = async (
    title: string,
    run: (environmentId: EnvironmentId) => Promise<{ readonly _tag: string }>,
  ) => {
    if (environmentId === null) return false;
    if (!goatBotComputerConnectedNow(environmentId)) {
      Alert.alert(title, offline);
      return false;
    }
    const result = await run(environmentId);
    if (result._tag === "Success") return true;
    Alert.alert(title, botManageFailure(squashAtomCommandFailure(result as never)));
    return false;
  };
  const createBot = async (input: ChannelCreateBotInput): Promise<ChannelBotResult | string> => {
    if (environmentId === null || !goatBotComputerConnectedNow(environmentId)) return offline;
    const result = await runAtomCommand(appAtomRegistry, channelEnvironment.createBot, {
      environmentId,
      input,
    });
    if (result._tag === "Success") rememberExecutionMachine(primary, environmentId);
    return result._tag === "Success"
      ? result.value
      : botManageFailure(squashAtomCommandFailure(result));
  };
  return {
    canCreate: mayCreate && connected,
    canUseTemplates: mayConfigure && mayCreate,
    createTemplate: createBot,
    canManage: mayManage && connected,
    canEdit: mayEdit && connected,
    /** This person may hide, delete and restore bots, connected or not; offline they wait. */
    mayManage,
    /** The bot's computer is connected; bot writes wait for it. */
    connected,
    /** Why a write is off while the computer is offline, in the words a failed one shows. */
    offlineReason: offline,
    /** Resolves to the new bot, or to the message to show in the sheet. */
    create: async (
      changes: Partial<BotProfileValues>,
      model: BotProfile["defaultModelSelection"],
      clientRequestId: string,
    ): Promise<BotProfile | string> => {
      const result = await createBot({
        clientRequestId,
        name: changes.name ?? "",
        avatar: changes.avatar ?? null,
        purpose: changes.purpose ?? "",
        defaultModelSelection: model,
        ...(changes.color == null ? {} : { color: changes.color }),
        ...(changes.avatarImageUrl ? { avatarImageUrl: changes.avatarImageUrl } : {}),
        ...(changes.avatarImageUrl && changes.avatarCrop ? { avatarCrop: changes.avatarCrop } : {}),
      });
      return typeof result === "string" ? result : result.bot;
    },
    /** Resolves to null when saved, else the message to show in the sheet. A model is sent only when given. */
    update: async (
      bot: BotProfile,
      changes: Partial<BotProfileValues> & { readonly defaultWorkMachineId?: string | null },
      model?: BotProfile["defaultModelSelection"],
    ) => {
      if (environmentId === null || !goatBotComputerConnectedNow(environmentId)) return offline;
      const result = await runAtomCommand(appAtomRegistry, channelEnvironment.updateBot, {
        environmentId,
        input: {
          botId: bot.botId,
          ...changes,
          ...(model === undefined ? {} : { defaultModelSelection: model }),
        },
      });
      if (result._tag === "Failure") {
        const error = squashAtomCommandFailure(result);
        if (
          changes.defaultWorkMachineId !== undefined &&
          error &&
          typeof error === "object" &&
          "deliverableProblem" in error &&
          typeof error.deliverableProblem === "string" &&
          error.deliverableProblem.startsWith("Update ")
        ) {
          return gt("Update {machine} to choose a default machine.", { machine: environmentId });
        }
        return botManageFailure(error);
      }
      if (
        changes.defaultWorkMachineId !== undefined &&
        (result.value.bot.defaultWorkMachineId ?? null) !== changes.defaultWorkMachineId
      ) {
        return gt("Update {machine} to choose a default machine.", { machine: environmentId });
      }
      return null;
    },
    /**
     * Keeps the bot apart from shared memory (USER.md, the shared MEMORY.md) or lets it share again;
     * its session picks the change up with its next message. Needs `goatBotMemoryIsolation`.
     * Resolves to null when saved, else the message to show.
     */
    setMemoryIsolation: async (bot: BotProfile, excluded: boolean) => {
      if (environmentId === null || !goatBotComputerConnectedNow(environmentId)) return offline;
      const result = await runAtomCommand(appAtomRegistry, channelEnvironment.updateBot, {
        environmentId,
        input: { botId: bot.botId, excludeSharedMemory: excluded },
      });
      return result._tag === "Success" ? null : botManageFailure(squashAtomCommandFailure(result));
    },
    hide: (bot: BotProfile, hidden: boolean) =>
      change(hidden ? `Couldn't hide ${bot.name}` : `Couldn't show ${bot.name}`, (id) =>
        runAtomCommand(appAtomRegistry, channelEnvironment.setBotHidden, {
          environmentId: id,
          input: { botId: bot.botId, hidden },
        }),
      ),
    remove: (bot: BotProfile) =>
      change(`Couldn't delete ${bot.name}`, (id) =>
        runAtomCommand(appAtomRegistry, channelEnvironment.deleteBot, {
          environmentId: id,
          input: { botId: bot.botId },
        }),
      ),
    restore: (bot: BotProfile) =>
      change(`Couldn't restore ${bot.name}`, (id) =>
        runAtomCommand(appAtomRegistry, channelEnvironment.restoreBot, {
          environmentId: id,
          input: { botId: bot.botId },
        }),
      ),
  };
}
