import type { BotProfile, EnvironmentId, ModelSelection } from "@goat2/contracts";
import { generatedBotName } from "@goat2/client/goat-bot-names";
import { useRef, useState, type ReactNode } from "react";
import { uuidv4 } from "../../lib/uuid";
import { MobileBotProfileSheet } from "./MobileBotProfileSheet";
import type { MobileBotAvatarActions } from "./useMobileBotAvatarActions";
import { useBotCreationMachine } from "./useBotCreationMachine";

export interface NewBotCallbacks {
  readonly takenNames: ReadonlyArray<Pick<BotProfile, "name">>;
  readonly openIfStillHere: (target: EnvironmentId) => (bot: BotProfile) => void;
  readonly onClose: () => void;
}

// The roster offers a quick create with the target's own inherited model.
export function RosterNewBotSheet(props: NewBotCallbacks) {
  const target = useBotCreationMachine();
  return <MobileBotCreationForm {...props} target={target} model={null} />;
}

/** Keep the idempotency key for retries of the same payload on the same socket. */
export function MobileBotCreationForm(
  props: NewBotCallbacks & {
    readonly target: ReturnType<typeof useBotCreationMachine>;
    readonly model: ModelSelection | null;
    readonly colorEditable?: boolean;
    readonly avatarActions?: MobileBotAvatarActions | undefined;
    readonly children?: ReactNode;
  },
) {
  const { environmentId, manage, row } = props.target;
  const { model, colorEditable, avatarActions } = props;
  const [initial] = useState(() => ({
    name: generatedBotName(props.takenNames),
    avatar: null,
    purpose: "",
  }));

  // The last payload sent and its request id; the create under way, so a second press joins it.
  const attempt = useRef<{ readonly key: string; readonly id: string } | null>(null);
  const pending = useRef<Promise<string | null> | null>(null);
  return (
    <MobileBotProfileSheet
      mode="create"
      initial={initial}
      machineRow={row}
      canSubmit={environmentId !== null && manage.canCreate}
      unavailableReason={
        environmentId === null || manage.connected ? undefined : manage.offlineReason
      }
      colorEditable={colorEditable}
      avatarActions={avatarActions}
      onClose={props.onClose}
      onSubmit={(changes) => {
        if (pending.current !== null) return pending.current;
        if (!environmentId) return Promise.resolve(manage.offlineReason);
        const key = JSON.stringify([environmentId, changes, model]);
        if (attempt.current?.key !== key) attempt.current = { key, id: uuidv4() };
        const open = props.openIfStillHere(environmentId);
        const sent = manage.create(changes, model, attempt.current.id).then(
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
      {props.children}
    </MobileBotProfileSheet>
  );
}
