import { MessageCircleIcon as MessageCircle, TrashIcon as Trash2 } from "~/components/solar";
import { useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { Button } from "~/components/ui/button";
import {
  PullRequestMarkdownTextarea,
  type PullRequestCompletionScope,
} from "~/components/pullRequest/PullRequestMarkdownTextarea";
import { textDirection } from "@goat2/client/text-direction";
import type { EnvironmentId } from "@goat2/contracts";
import {
  CommentSpeechControls,
  CommentSpeechScope,
  type useCommentSpeech,
} from "../../speech/useCommentSpeech";

import { isCommentSubmitShortcut } from "./commentSubmitShortcut";
import "../../i18n/groups/fileView.ts";
import { useWebT } from "../../i18n/index.ts";

interface DiffCommentSecondaryAction {
  readonly label: string;
  readonly icon?: ReactNode;
  readonly allowEmpty?: boolean;
  readonly onAction: (text: string) => void;
}

interface DiffCommentAnnotationProps {
  kind: "draft" | "comment";
  rangeLabel: string;
  text: string;
  onTextChange?: (text: string) => void;
  onCancel: () => void;
  onComment: (text: string) => void;
  onDelete?: () => void;
  placeholder?: string;
  submitLabel?: string;
  pending?: boolean;
  submitDisabledReason?: string | undefined;
  secondaryAction?: DiffCommentSecondaryAction;
  focusOnMount?: boolean;
  /** Set only for pull request comments, where `@` completes the repository's users. */
  completionScope?: PullRequestCompletionScope | null;
  environmentId?: EnvironmentId | undefined;
}

export function DiffCommentAnnotation({
  kind,
  rangeLabel,
  text,
  onTextChange,
  onCancel,
  onComment,
  onDelete,
  placeholder,
  submitLabel,
  pending = false,
  submitDisabledReason,
  secondaryAction,
  focusOnMount = true,
  completionScope = null,
  environmentId,
}: DiffCommentAnnotationProps) {
  const t = useWebT();
  const [localDraftText, setLocalDraftText] = useState("");
  const displayedText = kind === "draft" && !onTextChange ? localDraftText : text;
  const trimmedText = displayedText.trim();
  const submitDisabled = pending || submitDisabledReason !== undefined;
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  useLayoutEffect(() => {
    if (kind !== "draft" || !focusOnMount) return;
    const frame = window.requestAnimationFrame(() => {
      textareaRef.current?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [focusOnMount, kind]);

  if (kind === "comment") {
    return (
      <div
        data-diff-comment-annotation
        className="group/comment mx-2 my-1.5 flex min-w-0 items-start gap-2.5 rounded-lg border-[length:var(--hairline-width,1px)] border-(--border-subtle) bg-(--surface-code-well) px-3 py-2.5 font-sans text-foreground selection:bg-primary selection:text-primary-foreground"
        contentEditable={false}
        onPointerDown={(event) => event.stopPropagation()}
      >
        <MessageCircle className="size-3.5 h-5 shrink-0 text-muted-foreground" aria-hidden="true" />
        <p
          className="min-w-0 flex-1 whitespace-pre-wrap text-sm leading-5"
          dir={textDirection(displayedText)}
        >
          {displayedText}
        </p>
        {onDelete ? (
          <span className="-my-1 -mr-1 flex shrink-0 opacity-0 transition-opacity group-hover/comment:opacity-100 focus-within:opacity-100 max-sm:opacity-100">
            <Button
              variant="ghost-muted"
              size="icon-xs"
              aria-label={t("pullRequestPanel.deleteComment")}
              onClick={onDelete}
            >
              <Trash2 className="size-3" />
            </Button>
          </span>
        ) : null}
      </div>
    );
  }

  // Pierre hides native carets and selection; textarea comments need their own visible feedback.
  const renderDraft = (speech: ReturnType<typeof useCommentSpeech> | null) => (
    <div
      data-diff-comment-annotation
      className="px-3 py-2 font-sans text-foreground caret-foreground selection:bg-primary selection:text-primary-foreground"
      contentEditable={false}
      onPointerDown={(event) => event.stopPropagation()}
    >
      <PullRequestMarkdownTextarea
        ref={textareaRef}
        completionScope={completionScope}
        autoFocus={focusOnMount}
        size="sm"
        value={displayedText}
        dir={textDirection(displayedText)}
        placeholder={placeholder ?? t("fileView.comment.placeholder")}
        aria-label={t("fileView.comment.onLines", { range: rangeLabel })}
        onValueChange={onTextChange ?? setLocalDraftText}
        onFocus={(event) => {
          const end = event.currentTarget.value.length;
          event.currentTarget.setSelectionRange(end, end);
        }}
        onKeyDown={(event) => {
          // Unclaimed, an IME Escape would close the right panel sheet or leave the pull requests page.
          if (event.nativeEvent.isComposing || event.keyCode === 229) {
            event.stopPropagation();
            return;
          }
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            if (speech?.voice.blocksSubmission()) {
              speech.voice.cancel();
              return;
            }
            onCancel();
          }
          if (
            isCommentSubmitShortcut(
              event,
              trimmedText,
              submitDisabled || (speech?.voice.blocksSubmission() ?? false),
            )
          ) {
            event.preventDefault();
            onComment(trimmedText);
          }
        }}
      />
      {submitDisabledReason ? (
        <p role="status" className="mt-1 text-xs text-muted-foreground">
          {submitDisabledReason}
        </p>
      ) : null}
      <div className="mt-1.5 flex flex-wrap items-center justify-end gap-1">
        {submitDisabledReason ? null : (
          <span className="mr-auto text-xs text-muted-foreground">{t("fileView.comment.sendHint")}</span>
        )}
        {speech ? <CommentSpeechControls speech={speech} /> : null}
        <Button variant="ghost-muted" size="xs" onClick={onCancel}>
          {t("thread.cancel")}
        </Button>
        {secondaryAction ? (
          <Button
            size="xs"
            variant="outline"
            disabled={
              (!secondaryAction.allowEmpty && !trimmedText) ||
              (speech?.voice.blocksSubmission() ?? false)
            }
            onClick={() => secondaryAction.onAction(trimmedText)}
          >
            {secondaryAction.icon}
            {secondaryAction.label}
          </Button>
        ) : null}
        <Button
          size="xs"
          disabled={submitDisabled || !trimmedText || (speech?.voice.blocksSubmission() ?? false)}
          onClick={() => onComment(trimmedText)}
        >
          {submitLabel ?? t("fileView.comment.submit")}
        </Button>
      </div>
    </div>
  );
  return environmentId ? (
    <CommentSpeechScope
      environmentId={environmentId}
      textareaRef={textareaRef}
      text={displayedText}
      onTextChange={onTextChange ?? setLocalDraftText}
      disabled={pending}
    >
      {renderDraft}
    </CommentSpeechScope>
  ) : (
    renderDraft(null)
  );
}
