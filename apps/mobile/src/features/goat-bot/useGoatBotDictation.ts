import type { EnvironmentId, ThreadId } from "@goat/contracts";
import { useEffect, useState } from "react";

import type { ComposerEditorSelection } from "../../components/ComposerEditor";
import { useVoiceInputController } from "../voice-input/useVoiceInputController";
import { resolveVoiceComposerPresentation } from "../voice-input/voiceInputPresentation";

/** Whose dictation the chat's mic starts, and where its speech may be transcribed. */
export interface GoatBotVoiceTarget {
  /** One per chat and task, so another composer's recording never lands in this box. */
  readonly ownerKey: string;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
}

/**
 * The words in the box as dictation reads them. Voice input checks, when its transcript is ready,
 * that the draft it started from is still the one in the box; this keeps that draft and tells it
 * of every change, as a coding thread's draft store does.
 */
class GoatBotDictationDraft {
  private text: string;
  private readonly listeners = new Set<() => void>();
  constructor(text: string) {
    this.text = text;
  }
  readonly read = () => this.text;
  readonly subscribe = (onChange: () => void) => {
    this.listeners.add(onChange);
    return () => {
      this.listeners.delete(onChange);
    };
  };
  write(text: string) {
    if (text === this.text) return;
    this.text = text;
    for (const listener of this.listeners) listener();
  }
}

/**
 * The bot chat's dictation, wired as a coding thread's composer wires it (ThreadComposer): the
 * transcript goes into the box at the caret, and while it records or transcribes the box is frozen
 * and Send is off.
 */
export function useGoatBotDictation(input: {
  readonly target: GoatBotVoiceTarget | null;
  readonly label: string;
  readonly text: string;
  readonly editable: boolean;
  readonly onChangeText: (text: string) => void;
}) {
  const [draft] = useState(() => new GoatBotDictationDraft(input.text));
  useEffect(() => draft.write(input.text), [draft, input.text]);
  const [selection, setSelection] = useState<ComposerEditorSelection>(() => ({
    start: input.text.length,
    end: input.text.length,
  }));
  const voice = useVoiceInputController({
    ownerKey: input.target?.ownerKey ?? null,
    environmentId: input.target?.environmentId ?? null,
    threadId: input.target?.threadId ?? null,
    label: input.label,
    readDraftMessage: draft.read,
    subscribeToDraftChanges: draft.subscribe,
    selection,
    disabled: input.target === null || !input.editable,
    hidden: input.target === null,
    onChangeDraftMessage: input.onChangeText,
    onChangeSelection: setSelection,
  });
  const presentation = resolveVoiceComposerPresentation(voice.state, voice.elapsedSeconds);
  return {
    voice,
    presentation,
    /** Recording, transcribing or showing an error: the toolbar shows dictation instead. */
    presented: presentation.statusLabel !== null,
    onSelectionChange: setSelection,
  };
}

