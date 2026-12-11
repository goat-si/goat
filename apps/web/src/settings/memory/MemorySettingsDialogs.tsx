import type { MachineRef } from "@goat2/contracts-rs";
import type { MemoryEffectivePromptPreview } from "../../host/memory.ts";
import { ResetBotMemoryDialog } from "../bot/ResetBotMemoryDialog.tsx";
import { MemoryEffectivePromptDrawer } from "./MemoryEffectivePromptDrawer.tsx";
import { MemoryForgetDialog, type MemoryForgetDialogTarget } from "./MemoryForgetDialog.tsx";

export interface MemorySettingsDialogsProps {
  readonly forgetTarget: MemoryForgetDialogTarget | null;
  readonly forgetting: boolean;
  readonly forgetError: string | null;
  readonly forgetPurgeScope: Parameters<typeof MemoryForgetDialog>[0]["purgeScope"];
  readonly hasGitDir?: boolean | undefined;
  readonly onCancelForget: () => void;
  readonly onConfirmForget: Parameters<typeof MemoryForgetDialog>[0]["onConfirm"];
  readonly resetBotMemoryId: string | null;
  readonly resetBotName: string;
  readonly remoteMachine: MachineRef | null;
  readonly onCloseResetBotMemory: () => void;
  readonly onResetBotMemoryDone: () => void;
  readonly promptDrawerOpen: boolean;
  readonly promptLoading: boolean;
  readonly promptError: string | null;
  readonly promptPreview: MemoryEffectivePromptPreview | null;
  readonly promptBotId: string | null;
  readonly botsList: Parameters<typeof MemoryEffectivePromptDrawer>[0]["bots"];
  readonly onSelectPromptBot: (botId: string | null) => void;
  readonly onClosePromptDrawer: () => void;
}

export function MemorySettingsDialogs(props: MemorySettingsDialogsProps) {
  return (
    <>
      <MemoryForgetDialog
        target={props.forgetTarget}
        busy={props.forgetting}
        error={props.forgetError}
        purgeScope={props.forgetPurgeScope}
        hasGitDir={props.hasGitDir}
        onCancel={props.onCancelForget}
        onConfirm={props.onConfirmForget}
      />
      {props.resetBotMemoryId ? (
        <ResetBotMemoryDialog
          botId={props.resetBotMemoryId}
          botName={props.resetBotName}
          machine={props.remoteMachine}
          onClose={props.onCloseResetBotMemory}
          onReset={props.onResetBotMemoryDone}
        />
      ) : null}
      <MemoryEffectivePromptDrawer
        open={props.promptDrawerOpen}
        loading={props.promptLoading}
        error={props.promptError}
        preview={props.promptPreview}
        selectedBotId={props.promptBotId}
        bots={props.botsList}
        onSelectBot={props.onSelectPromptBot}
        onClose={props.onClosePromptDrawer}
      />
    </>
  );
}
