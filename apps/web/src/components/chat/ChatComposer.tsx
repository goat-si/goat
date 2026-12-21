// Seam (P3-T wp5b) for v1 apps/web/src/components/chat/ChatComposer.tsx @916b5ccc1b2: the lifted
// composerSideChatPresentation.ts reads five of ChatComposerProps' fields, declared here with v1's types
// (ChatComposer.tsx:336, 364-365, 374-387, 444-447; ComposerForkCommand is hooks/useForkThread.ts:300-303). GOAT 2's
// composer is seam goat2/composer/V1ThreadComposer.tsx. Listed in docs/PROVENANCE.md (v1 bridge table).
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
