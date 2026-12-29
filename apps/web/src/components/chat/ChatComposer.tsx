// Side chat presentation needs only part of the composer API. The UI lives in V1ThreadComposer.
import type { ChatAttachment as ContractChatAttachment, ModelSelection } from "@goat2/contracts";
import type { ComposerHandle } from "../../composerHandleContext";

export interface ComposerForkCommand {
  readonly description: string;
  readonly run: () => void;
}

export interface ChatComposerHandle extends ComposerHandle {
  readonly isModelPickerOpen: () => boolean;
  readonly getPromptText?: () => string;
}

export interface ChatComposerProps {
  multipleModelSelections: ReadonlyArray<ModelSelection> | null;
  onUsageLimitsCommand?: (() => void) | undefined;
  forkCommand?: ComposerForkCommand | undefined;
  hasPreparingImages?: boolean | undefined;
  activePendingProgress: {
    questionIndex: number;
    isLastQuestion: boolean;
    canAdvance: boolean;
    customAnswer: string;
    activeQuestion: {
      id: string;
      options: ReadonlyArray<unknown>;
      initialAnswer?: string | undefined;
      multiSelect?: boolean | undefined;
      allowCustomAnswer?: boolean | undefined;
    } | null;
  } | null;
  editingQueuedAttachments: ReadonlyArray<{
    readonly attachment: ContractChatAttachment;
    readonly url: string | null;
  }> | null;
}
