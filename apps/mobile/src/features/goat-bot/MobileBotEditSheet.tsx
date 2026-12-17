import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { decodeRemoteMachineThreadId } from "@goat2/client";
import { MachinePicker } from "../../components/ui/MachinePicker";
import { useExecutionCatalog } from "../../state/execution-machine/useExecutionMachine";
import { useExecutionMachineDefaultsSupported } from "./proactiveClient";
import { useState } from "react";
import { useAtomValue } from "@effect/atom-react";
import { environmentPresentations } from "../../state/presentation";

import { MobileBotProfileSheet } from "./MobileBotProfileSheet";
import { MobileNewBotModel } from "./MobileNewBotModel";
import { useMobileBotAvatarActions } from "./useMobileBotAvatarActions";
import type { useMobileBotManage } from "./useMobileBotManage";
import {
  useMobileGoatBotColorEditable,
  useMobileGoatBotMemberModelEditable,
} from "./useMobileGoatBotMemberModel";

/**
 * Edit bot: name, look, purpose, a member's colour and model. `draftName` starts the name field
 * from words typed elsewhere (the chat's name row) while changes still count against the bot.
 */
export function MobileBotEditSheet(props: {
  readonly bot: BotProfile;
  readonly environmentId: EnvironmentId;
  readonly manage: ReturnType<typeof useMobileBotManage>;
  readonly mainName: string;
  readonly draftName?: string | undefined;
  readonly onClose: () => void;
}) {
  const { bot, manage } = props;
  const presentationById = useAtomValue(environmentPresentations.presentationsAtom);
  const catalog = useExecutionCatalog(props.environmentId);
  const supported = useExecutionMachineDefaultsSupported(props.environmentId);
  const editable =
    supported &&
    bot.environmentId === props.environmentId &&
    decodeRemoteMachineThreadId(bot.sessionThreadId) === null;
  const [initialMachine] = useState(bot.defaultWorkMachineId ?? null);
  const [machine, setMachine] = useState(initialMachine);
  const changed = editable && machine !== initialMachine;
  const [initialModel] = useState(bot.defaultModelSelection ?? null);
  const [model, setModel] = useState<BotProfile["defaultModelSelection"]>(initialModel);
  // Both main and member bots can edit their model and color via updateBot when the host advertises it.
  const modelEditable = useMobileGoatBotMemberModelEditable(props.environmentId).editable;
  const colorEditable = useMobileGoatBotColorEditable(props.environmentId);
  const avatarActions = useMobileBotAvatarActions(props.environmentId, bot.sessionThreadId);
  const modelChanged = modelEditable && !sameModel(model, initialModel);
  return (
    <MobileBotProfileSheet
      mode="edit"
      isMainBot={bot.role === "main"}
      initial={bot}
      draftName={props.draftName}
      canSubmit={manage.canEdit}
      unavailableReason={manage.connected ? undefined : manage.offlineReason}
      extraChanged={modelChanged || changed}
      colorEditable={colorEditable}
      avatarActions={avatarActions}
      tools={
        presentationById.get(props.environmentId)?.serverConfig?.environment.capabilities
          .goatBotTools === true
          ? (bot.tools ?? null)
          : undefined
      }
      instructionsEditable={
        presentationById.get(props.environmentId)?.serverConfig?.environment.capabilities
          .goatBotInstructions === true
      }
      onClose={props.onClose}
      onSubmit={(changes) =>
        manage.update(
          bot,
          changed ? { ...changes, defaultWorkMachineId: machine } : changes,
          modelChanged ? model : undefined,
        )
      }
    >
      {editable ? (
        <MachinePicker
          mode="bot"
          value={machine}
          catalog={catalog}
          onChange={setMachine}
          disabled={!manage.canEdit}
        />
      ) : null}
      {modelEditable ? (
        <MobileNewBotModel
          environmentId={props.environmentId}
          model={model}
          onChange={setModel}
          mainName={props.mainName}
          isMainBot={bot.role === "main"}
          allowAutomatic={false}
        />
      ) : null}
    </MobileBotProfileSheet>
  );
}

function sameModel(
  left: BotProfile["defaultModelSelection"] | undefined,
  right: BotProfile["defaultModelSelection"] | undefined,
) {
  if (left == null || right == null) return (left ?? null) === (right ?? null);
  if (left.instanceId !== right.instanceId || left.model !== right.model) return false;
  const leftOptions = left.options ?? [];
  const rightOptions = right.options ?? [];
  if (leftOptions.length !== rightOptions.length) return false;
  return leftOptions.every((option) =>
    rightOptions.some(
      (candidate) => candidate.id === option.id && candidate.value === option.value,
    ),
  );
}
