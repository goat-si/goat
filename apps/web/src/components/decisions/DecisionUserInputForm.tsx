import { useGT } from "gt-react";
import { useId } from "react";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import type { DecisionItem } from "@goat/client-runtime/state/decision-inbox";
import { seedUserInputDraftAnswers } from "@goat/client-runtime/state/thread-requests";
import { sideChatCommandOverAnswer } from "@goat/client-runtime/state/unsent-question-answers";
import {
  buildPendingUserInputAnswers,
  setPendingUserInputCustomAnswer,
  togglePendingUserInputOptionSelection,
  type PendingUserInputDraftAnswer,
} from "@goat/client-runtime/state/user-input-draft";
import { useProject, useThreadShell } from "../../state/entities";
import { Button } from "../ui/button";
import { Textarea } from "../ui/textarea";
import { PendingUserInputQuestionBody } from "../chat/PendingUserInputQuestionBody";
import {
  countQuestionAttachments,
  questionAttachmentDraftId,
} from "../../questionAttachmentDrafts";

type QuestionDrafts = Record<string, PendingUserInputDraftAnswer>;

export function DecisionUserInputForm({
  item,
  drafts,
  disabled,
  sideChatAvailable = false,
  onChange,
  onSubmit,
  onSideChat,
}: {
  item: Extract<DecisionItem, { kind: "user_input" }>;
  drafts: QuestionDrafts;
  disabled: boolean;
  /** Whether "/side ..." typed as an answer opens the thread's side chat instead. */
  sideChatAvailable?: boolean;
  onChange: (drafts: QuestionDrafts) => void;
  onSubmit: (answers: Record<string, string | string[]>) => Promise<unknown>;
  onSideChat?: (prompt: string) => void;
}) {
  const gt = useGT();
  const fieldId = useId();
  const thread = useThreadShell(item.ref);
  const project = useProject(
    thread ? scopeProjectRef(thread.environmentId, thread.projectId) : null,
  );
  const seeded: QuestionDrafts = seedUserInputDraftAnswers(item.request.questions, drafts);
  const answers = buildPendingUserInputAnswers(item.request.questions, seeded);
  if (item.request.questions.length === 0) {
    return <p role="status">{gt("This request has no questions. Open the thread to continue.")}</p>;
  }
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (disabled) return;
        for (const question of item.request.questions) {
          const command = sideChatCommandOverAnswer({
            answer: seeded[question.id]?.customAnswer ?? "",
            sideChatAvailable: sideChatAvailable && onSideChat !== undefined,
            // Files added to this question from the composer make "/side ..." an answer there too.
            hasAttachmentsOrContext:
              countQuestionAttachments([
                questionAttachmentDraftId(
                  item.ref.environmentId,
                  item.ref.threadId,
                  item.request.requestId,
                  question.id,
                ),
              ]) > 0,
          });
          if (command === null) continue;
          // As in the composer: the question stays pending and the command leaves the answer.
          onChange({
            ...seeded,
            [question.id]: setPendingUserInputCustomAnswer(seeded[question.id], "", question),
          });
          onSideChat?.(command.prompt);
          return;
        }
        if (answers !== null) void onSubmit(answers);
      }}
    >
      <div className="flex flex-col gap-6">
        {item.request.questions.map((question, index) => {
          const draft = seeded[question.id];
          const inputId = `${fieldId}-${index}`;
          return (
            <section key={question.id} aria-label={question.header} className="flex flex-col gap-2">
              <h3 className="text-sm font-medium">{question.header}</h3>
              <PendingUserInputQuestionBody
                question={question}
                cwd={thread?.worktreePath ?? project?.workspaceRoot ?? undefined}
                threadRef={item.ref}
                selectedOptionValues={draft?.selectedOptionValues ?? []}
                customAnswerActive={
                  question.initialAnswer !== undefined
                    ? (draft?.customAnswer ?? "").length > 0
                    : (draft?.customAnswer ?? "").trim().length > 0
                }
                disabled={disabled}
                onSelect={(_, value) =>
                  onChange({
                    ...seeded,
                    [question.id]: togglePendingUserInputOptionSelection(question, draft, value),
                  })
                }
              />
              {question.allowCustomAnswer !== false ? (
                <div>
                  <label htmlFor={inputId} className="text-xs text-muted-foreground">
                    {question.options.length > 0
                      ? gt("Or write your own answer")
                      : gt("Your answer")}
                  </label>
                  <Textarea
                    id={inputId}
                    value={draft?.customAnswer ?? ""}
                    disabled={disabled}
                    onChange={(event) =>
                      onChange({
                        ...seeded,
                        [question.id]: setPendingUserInputCustomAnswer(
                          draft,
                          event.target.value,
                          question,
                        ),
                      })
                    }
                  />
                </div>
              ) : null}
            </section>
          );
        })}
        <div>
          <Button type="submit" disabled={disabled || answers === null}>
            {gt("Submit answer")}
          </Button>
        </div>
      </div>
    </form>
  );
}
