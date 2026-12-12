import type { EditorView } from "@tiptap/pm/view";
import { TextSelection } from "@tiptap/pm/state";

import { t } from "../i18n/index.ts";

/** A next-prompt suggestion the empty composer offers. */
export interface ComposerSuggestion {
  readonly text: string;
  /** It was used, dismissed or typed over: the composer stops showing it for this run. */
  readonly onDismiss: () => void;
}

/** Puts a suggestion's text in the empty editor with the caret at its end; the person sends it themselves. */
export function acceptSuggestion(view: EditorView, suggestion: ComposerSuggestion): void {
  const { state } = view;
  const tr = state.tr.insertText(suggestion.text, state.selection.from, state.selection.to);
  tr.setSelection(TextSelection.create(tr.doc, tr.selection.to));
  view.dispatch(tr);
  view.focus();
  suggestion.onDismiss();
}

/**
 * The suggestion as ghost text where the placeholder sits (same box, no layout shift): muted text and a hairline Tab
 * keycap that also takes it in. Screen readers hear the hint, never the live text.
 */
export function ComposerSuggestionGhost(props: {
  readonly suggestion: ComposerSuggestion;
  readonly onAccept: () => void;
}) {
  return (
    <span
      aria-live="off"
      aria-description={t("composer.promptSuggestionHint")}
      data-composer-suggestion="true"
      className="pointer-events-none absolute top-0 left-0 right-0 flex min-w-0 select-none items-center gap-2 text-[14px] leading-[22px] text-muted-foreground opacity-70 motion-safe:animate-[goat2-popup-fade_120ms_ease-out]"
    >
      <span className="min-w-0 truncate">{props.suggestion.text}</span>
      <button
        type="button"
        tabIndex={-1}
        aria-label={t("composer.promptSuggestionAccept")}
        data-composer-suggestion-accept="true"
        className="pointer-events-auto inline-flex h-[18px] shrink-0 items-center rounded-[4px] border border-border px-1.5 font-sans text-[11px] leading-none text-muted-foreground"
        onMouseDown={(event) => event.preventDefault()}
        onClick={props.onAccept}
      >
        {t("composer.promptSuggestionKey")}
      </button>
    </span>
  );
}
