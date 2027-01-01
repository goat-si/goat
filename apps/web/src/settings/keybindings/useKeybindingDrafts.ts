// Unsaved edits to a shortcut: one draft per existing row, and one for a shortcut being added.
import { type KeyboardEvent, useReducer, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { useGT } from "gt-react";
import type { KeybindingCommand, KeybindingWhenNode, ServerUpsertKeybindingInput } from "@goat2/contracts";
import { parseKeybindingWhenExpression } from "@goat2/client/runtime/shared/keybindings";
import {
  keybindingConflictLabels,
  keybindingFromKeyboardEvent,
  type KeybindingRow,
  rowKeybindingTarget,
  whenAstToExpression,
} from "../../components/settings/KeybindingsSettings.logic";
import { isBareEscape } from "../../components/settings/keybindingsSearchEscape";
import { useKeybindingDisplayLabel } from "../../components/settings/useKeybindingDisplayLabel";

type KeybindingRowDraftState = {
  keyDraft: string;
  whenDraft: KeybindingWhenNode | undefined;
  isRecording: boolean;
  isWhenDraftValid: boolean;
};

function createKeybindingRowDraft(row: KeybindingRow): KeybindingRowDraftState {
  return {
    keyDraft: row.key,
    whenDraft: row.binding.whenAst,
    isRecording: false,
    isWhenDraftValid: true,
  };
}

function keybindingRowDraftReducer(
  state: KeybindingRowDraftState,
  patch: Partial<KeybindingRowDraftState>,
): KeybindingRowDraftState {
  return { ...state, ...patch };
}

/** Turns a key press in a shortcut field into a recorded shortcut, or into leaving the field on Escape. */
function captureShortcut(
  event: KeyboardEvent<HTMLInputElement>,
  {
    isRecording,
    onEscape,
    onCapture,
  }: {
    isRecording: boolean;
    onEscape: (field: HTMLInputElement) => void;
    onCapture: (key: string) => void;
  },
) {
  if (event.key === "Tab" && !isRecording) return;
  event.preventDefault();
  // An unhandled Escape closes the settings page.
  if (event.key === "Escape") event.stopPropagation();
  if (isBareEscape(event)) {
    onEscape(event.currentTarget);
    return;
  }
  const key = keybindingFromKeyboardEvent(event.nativeEvent, navigator.platform, {
    layoutCharacter: true,
  });
  if (key) onCapture(key);
}

export function useKeybindingRowEditor({
  row,
  allRows,
  onSave,
}: {
  row: KeybindingRow;
  allRows: ReadonlyArray<KeybindingRow>;
  onSave: (input: ServerUpsertKeybindingInput) => void;
}) {
  const labelForCommand = useKeybindingDisplayLabel();
  const [draft, setDraft] = useReducer(keybindingRowDraftReducer, row, createKeybindingRowDraft);
  const pillRef = useRef<HTMLButtonElement>(null);
  const { keyDraft, whenDraft, isRecording, isWhenDraftValid } = draft;
  const whenDraftExpression = whenAstToExpression(whenDraft);
  const isDirty = keyDraft !== row.key || whenDraftExpression !== row.when;
  const conflictLabels = keybindingConflictLabels(
    allRows,
    {
      rowId: row.id,
      key: keyDraft,
      when: whenDraftExpression,
    },
    navigator.platform,
    labelForCommand,
  );

  const setKeyDraft = (next: string, patch: Partial<KeybindingRowDraftState> = {}) =>
    setDraft({
      ...patch,
      keyDraft: next,
      ...(row.isUnassigned && whenDraftExpression === "false"
        ? { whenDraft: parseKeybindingWhenExpression(row.defaultWhen) ?? undefined }
        : {}),
    });

  const save = () => {
    onSave({
      command: row.command,
      key: keyDraft,
      when: whenDraftExpression.trim().length > 0 ? whenDraftExpression : undefined,
      replace: rowKeybindingTarget(row),
    });
  };

  const captureKeybinding = (event: KeyboardEvent<HTMLInputElement>) =>
    captureShortcut(event, {
      isRecording,
      onEscape: (field) => {
        flushSync(() =>
          setDraft({
            keyDraft: row.key,
            isRecording: false,
            ...(row.isUnassigned && whenDraftExpression === row.defaultWhen
              ? { whenDraft: parseKeybindingWhenExpression(row.when) ?? undefined }
              : {}),
          }),
        );
        // The field may unmount for the pill; focus would otherwise drop to the page.
        if (pillRef.current) pillRef.current.focus();
        else field.blur();
      },
      onCapture: (key) => setKeyDraft(key, { isRecording: false }),
    });

  return {
    keyDraft,
    whenDraft,
    isRecording,
    isWhenDraftValid,
    whenDraftExpression,
    isDirty,
    conflictLabels,
    setDraft,
    setKeyDraft,
    save,
    captureKeybinding,
    pillRef,
  };
}

export function useNewKeybindingDraft({
  allRows,
  onSave,
}: {
  allRows: ReadonlyArray<KeybindingRow>;
  onSave: (input: ServerUpsertKeybindingInput) => void;
}) {
  const labelForCommand = useKeybindingDisplayLabel();
  const gt = useGT();
  const [commandDraft, setCommandDraft] = useState<KeybindingCommand | "">("");
  const [draft, setDraft] = useReducer(keybindingRowDraftReducer, {
    keyDraft: "",
    whenDraft: undefined,
    isRecording: false,
    isWhenDraftValid: true,
  });
  const { keyDraft, whenDraft, isRecording, isWhenDraftValid } = draft;
  const whenDraftExpression = whenAstToExpression(whenDraft);
  const conflictLabels = keybindingConflictLabels(
    allRows,
    {
      rowId: "new",
      key: keyDraft,
      when: whenDraftExpression,
    },
    navigator.platform,
    labelForCommand,
  );
  const commandLabelText = commandDraft ? labelForCommand(commandDraft) : gt("new keybinding");
  const canSave = Boolean(commandDraft) && keyDraft.trim().length > 0 && isWhenDraftValid;

  const save = () => {
    if (!commandDraft) return;
    onSave({
      command: commandDraft,
      key: keyDraft,
      ...(whenDraftExpression.trim().length > 0 ? { when: whenDraftExpression } : {}),
    });
  };

  const captureKeybinding = (event: KeyboardEvent<HTMLInputElement>) =>
    captureShortcut(event, {
      isRecording,
      onEscape: (field) => {
        setDraft({ keyDraft: "", isRecording: false });
        field.blur();
      },
      onCapture: (key) => setDraft({ keyDraft: key, isRecording: false }),
    });

  return {
    commandDraft,
    setCommandDraft,
    keyDraft,
    whenDraft,
    whenDraftExpression,
    isRecording,
    conflictLabels,
    commandLabelText,
    canSave,
    setDraft,
    save,
    captureKeybinding,
  };
}

export type KeybindingRowEditor = ReturnType<typeof useKeybindingRowEditor>;
export type NewKeybindingDraft = ReturnType<typeof useNewKeybindingDraft>;
