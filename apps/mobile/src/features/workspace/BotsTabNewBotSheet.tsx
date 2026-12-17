import type { EnvironmentId, ModelSelection } from "@goat2/contracts";
import { useState } from "react";

import { MobileBotCreationForm, type NewBotCallbacks } from "../goat-bot/MobileBotCreationForm";
import { MobileNewBotModel } from "../goat-bot/MobileNewBotModel";
import { useMobileBotAvatarActions } from "../goat-bot/useMobileBotAvatarActions";
import { useBotCreationMachine } from "../goat-bot/useBotCreationMachine";
import { useMobileGoatBotColorEditable } from "../goat-bot/useMobileGoatBotMemberModel";

/** The Bots tab adds profile styling, avatar actions and the selected machine's models. */
export function BotsTabNewBotSheet(
  props: NewBotCallbacks & {
    readonly environmentId: EnvironmentId;
    readonly mainName: string;
  },
) {
  const target = useBotCreationMachine();
  const { environmentId } = target;
  const colorEditable = useMobileGoatBotColorEditable(environmentId);
  const avatarActions = useMobileBotAvatarActions(environmentId);
  const [selection, select] = useState<{ id: EnvironmentId; model: ModelSelection | null } | null>(
    null,
  );
  const model = selection?.id === environmentId ? selection.model : null;
  return (
    <MobileBotCreationForm
      {...props}
      target={target}
      model={model}
      colorEditable={colorEditable}
      avatarActions={avatarActions}
    >
      {environmentId !== null ? (
        <MobileNewBotModel
          environmentId={environmentId}
          model={model}
          onChange={(model) => select({ id: environmentId, model })}
          mainName={environmentId === props.environmentId ? props.mainName : "GOAT Bot"}
        />
      ) : null}
    </MobileBotCreationForm>
  );
}
