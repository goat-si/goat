import { isImeComposingEvent, type ImeKeyEventLike } from "../../ui-state/ime.ts";

interface CommentSubmitShortcutEvent extends ImeKeyEventLike {
  readonly key: string;
  readonly metaKey: boolean;
  readonly ctrlKey: boolean;
}

/** Cmd/Ctrl+Enter with text and nothing pending, unless the Enter confirms an IME composition (the comment would lose its last syllable). */
export function isCommentSubmitShortcut(
  event: CommentSubmitShortcutEvent,
  value: string,
  pending: boolean,
): boolean {
  return (
    !pending &&
    !isImeComposingEvent(event) &&
    (event.metaKey || event.ctrlKey) &&
    event.key === "Enter" &&
    value.trim().length > 0
  );
}
