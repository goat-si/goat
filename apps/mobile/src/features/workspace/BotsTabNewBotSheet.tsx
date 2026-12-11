import type { BotProfile, EnvironmentId, ModelSelection } from "@goat2/contracts";
import { generatedBotName } from "@goat2/client/goat-bot-names";
import { useRef, useState } from "react";

import { uuidv4 } from "../../lib/uuid";
import { MobileBotProfileSheet } from "../goat-bot/MobileBotProfileSheet";
import { MobileNewBotModel } from "../goat-bot/MobileNewBotModel";
import { useMobileBotAvatarActions } from "../goat-bot/useMobileBotAvatarActions";
import type { useMobileBotManage } from "../goat-bot/useMobileBotManage";
import { useMobileGoatBotColorEditable } from "../goat-bot/useMobileGoatBotMemberModel";

/**
 * The Bots tab's New bot sheet: name, look, colour, purpose and model, sent through the roster's
 * create. The name starts as a generated one no bot holds yet, so Create works with no typing.
 * A retry of the same name, look and model keeps its request id, so a create that landed while its
 * answer was lost comes back as the same bot instead of a second one.
 */
export function BotsTabNewBotSheet(props: {
  readonly environmentId: EnvironmentId;
  readonly manage: ReturnType<typeof useMobileBotManage>;
  readonly mainName: string;
  /** Every bot the list holds, hidden and deleted included: their names are taken. */
  readonly takenNames: ReadonlyArray<Pick<BotProfile, "name">>;
  /** Called when Create is pressed; the returned callback gets the bot once the server answers. */
  readonly openIfStillHere: () => (bot: BotProfile) => void;
  readonly onClose: () => void;
}) {
  const colorEditable = useMobileGoatBotColorEditable(props.environmentId);
  const avatarActions = useMobileBotAvatarActions(props.environmentId);
  const [initial] = useState(() => ({
    name: generatedBotName(props.takenNames),
    avatar: null,
    purpose: "",
  }));
  const [model, setModel] = useState<ModelSelection | null>(null);
  // The last payload sent and its request id; the create under way, so a second press joins it.
  const attempt = useRef<{ readonly key: string; readonly id: string } | null>(null);
  const pending = useRef<Promise<string | null> | null>(null);
  return (
    <MobileBotProfileSheet
      mode="create"
      initial={initial}
      canSubmit={props.manage.canCreate}
      unavailableReason={props.manage.connected ? undefined : props.manage.offlineReason}
      colorEditable={colorEditable}
      avatarActions={avatarActions}
      onClose={props.onClose}
      onSubmit={(changes) => {
        if (pending.current !== null) return pending.current;
        const key = JSON.stringify([changes, model]);
        if (attempt.current?.key !== key) attempt.current = { key, id: uuidv4() };
        const open = props.openIfStillHere();
        const sent = props.manage.create(changes, model, attempt.current.id).then(
          (result) => {
            pending.current = null;
            if (typeof result === "string") return result;
            open(result);
            return null;
          },
          (error: unknown) => {
            pending.current = null;
            return error instanceof Error ? error.message : "Couldn't create a bot. Try again.";
          },
        );
        pending.current = sent;
        return sent;
      }}
    >
      <MobileNewBotModel
        environmentId={props.environmentId}
        model={model}
        onChange={setModel}
        mainName={props.mainName}
      />
    </MobileBotProfileSheet>
  );
}
