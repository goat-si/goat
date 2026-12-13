import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useEffect, useRef, useState } from "react";

import type { ComposerEditorSelection } from "../../components/ComposerEditor";
import { useSafeGT } from "../../i18n/safeGT";
import { useVoiceInputController } from "../voice-input/useVoiceInputController";
import { resolveVoiceComposerPresentation } from "../voice-input/voiceInputPresentation";

/** Whose dictation the chat's mic starts, and where its speech may be transcribed. */
export interface GoatBotVoiceTarget {
  /** One per chat and task, so another composer's recording never lands in this box. */
  readonly botId?: string;
  readonly liveDisabled?: boolean;
  readonly ownerKey: string;
  readonly environmentId: EnvironmentId | null;
  readonly threadId: ThreadId | null;
}

/**
 * The words in the box as dictation reads them, scoped to the active owner and mounted composer.
 * Voice input checks, when its transcript is ready, that the draft it started from is still the
 * one in the box; once the owner changes or the composer unmounts, reads return null and late
 * transcripts are dropped so speech from one bot can never land in another bot's chat.
 */
class GoatBotDictationDraft {
  private ownerKey: string | null;
  private text: string;
  private mounted = true;
  private readonly listeners = new Set<() => void>();

  constructor(ownerKey: string | null, text: string) {
    this.ownerKey = ownerKey;
    this.text = text;
  }

  readonly subscribe = (onChange: () => void) => {
    this.listeners.add(onChange);
    return () => {
      this.listeners.delete(onChange);
    };
  };

  readFor(expectedOwnerKey: string | null): string | null {
    if (!this.mounted || expectedOwnerKey === null || this.ownerKey !== expectedOwnerKey) {
      return null;
    }
    return this.text;
  }

  canCommit(expectedOwnerKey: string | null): boolean {
    return this.mounted && expectedOwnerKey !== null && this.ownerKey === expectedOwnerKey;
  }

  sync(ownerKey: string | null, text: string): void {
    const changed = ownerKey !== this.ownerKey || text !== this.text;
    this.ownerKey = ownerKey;
    this.text = text;
    if (!changed) return;
    for (const listener of this.listeners) listener();
  }

  mount(): void {
    this.mounted = true;
  }

  unmount(): void {
    this.mounted = false;
    this.ownerKey = null;
    for (const listener of this.listeners) listener();
  }
}

/**
 * The bot chat's dictation, wired as a coding thread's composer wires it (ThreadComposer): the
 * transcript goes into the box at the caret, and while it records or transcribes the box is frozen
 * and Send is off. Switching bots or unmounting cancels active dictation and rejects late writes.
 */
export function useGoatBotDictation(input: {
  readonly target: GoatBotVoiceTarget | null;
  readonly label: string;
  readonly text: string;
  readonly editable: boolean;
  readonly onChangeText: (text: string) => void;
}) {
  const ownerKey = input.target?.ownerKey ?? null;
  const [draft] = useState(() => new GoatBotDictationDraft(ownerKey, input.text));
  useEffect(() => {
    draft.mount();
    return () => {
      draft.unmount();
    };
  }, [draft]);
  useEffect(() => {
    draft.sync(ownerKey, input.text);
  }, [draft, ownerKey, input.text]);
  const [selectionState, setSelectionState] = useState<{
    readonly ownerKey: string | null;
    readonly selection: ComposerEditorSelection;
  }>(() => ({
    ownerKey,
    selection: { start: input.text.length, end: input.text.length },
  }));
  const selection: ComposerEditorSelection =
    selectionState.ownerKey === ownerKey
      ? selectionState.selection
      : { start: input.text.length, end: input.text.length };
  const onSelectionChange = (next: ComposerEditorSelection) => {
    setSelectionState({ ownerKey, selection: next });
  };
  const readDraftMessage = () => draft.readFor(ownerKey);
  const onChangeDraftMessage = (nextText: string) => {
    if (!draft.canCommit(ownerKey)) return;
    input.onChangeText(nextText);
  };
  const voice = useVoiceInputController({
    ownerKey,
    environmentId: input.target?.environmentId ?? null,
    threadId: input.target?.threadId ?? null,
    label: input.label,
    readDraftMessage,
    subscribeToDraftChanges: draft.subscribe,
    selection,
    disabled: input.target === null || !input.editable,
    hidden: input.target === null,
    onChangeDraftMessage,
    onChangeSelection: onSelectionChange,
  });
  // Keep latest busy/cancel in a ref updated only in effects (React Compiler clean), so switching
  // away from an active owner or unmounting cancels that owner's dictation without cancelling
  // unrelated global sessions when idle.
  const activeSession = useRef<{ busy: boolean; cancel: () => void }>({
    busy: false,
    cancel: () => {},
  });
  useEffect(() => {
    activeSession.current = { busy: voice.isBusy, cancel: voice.cancel };
  }, [voice.isBusy, voice.cancel]);
  useEffect(() => {
    if (ownerKey === null) return;
    return () => {
      if (activeSession.current.busy) activeSession.current.cancel();
    };
  }, [ownerKey]);

  const gt = useSafeGT();
  const presentation = resolveVoiceComposerPresentation(voice.state, voice.elapsedSeconds, gt);
  return {
    voice,
    presentation,
    /** Recording, transcribing or showing an error: the toolbar shows dictation instead. */
    presented: presentation.statusLabel !== null,
    onSelectionChange,
  };
}
