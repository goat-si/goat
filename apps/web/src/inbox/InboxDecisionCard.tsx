// Interactive Decision card for Inbox: renders full prompt, required profile badge,
// radio options with descriptions & Recommended tag, keyboard shortcuts 1-9, optional
// custom free-text textarea, Not now (defer) and Submit answer buttons.
import { useEffect } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { ThreadId } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import ChatMarkdown from "../components/ChatMarkdown";
import { Button } from "../components/ui/button";
import { Kbd } from "../components/ui/kbd";
import { ChevronRightIcon } from "../components/solar";
import { isEditableFocused } from "../lib/editableFocus";
import { markdownProseDirection, textDirection } from "../textDirection";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { unlessChanged, useKeptText } from "../ui-state/keptText.ts";
import { hasBlockingShortcutOverlay } from "../keybindingsStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { inboxAnswerPlace } from "./answerPlace.ts";
import { decisionAge, type InboxDecisionView } from "./inboxModel";

export function OptionRadio({ checked }: { readonly checked: boolean }) {
  return (
    <span
      aria-hidden="true"
      className="relative inline-flex size-4 shrink-0 items-center justify-center rounded-full border border-foreground/45 bg-background"
    >
      {checked ? <span className="size-2 rounded-full bg-foreground" /> : null}
    </span>
  );
}

export function DecisionCardBody({
  decision,
  threadId,
  machine,
  cwd,
  createdAt,
  nowMs,
  disabled,
  submitting,
  onSubmit,
  onSkip,
  onOpenThread,
}: {
  readonly decision: InboxDecisionView;
  readonly threadId: string;
  readonly machine: MachineRef | undefined;
  readonly cwd: string | undefined;
  readonly createdAt: string;
  readonly nowMs: number;
  readonly disabled: boolean;
  readonly submitting: boolean;
  readonly onSubmit: (
    body:
      | { readonly outcome: "decided"; readonly optionId: string }
      | { readonly outcome: "answered"; readonly text: string },
  ) => Promise<boolean>;
  readonly onSkip: () => void;
  readonly onOpenThread: () => void;
}) {
  const t = useWebT();
  // Kept for this request while another row, another page or a lost connection takes the card away.
  const [kept, keep] = useKeptText<{ readonly optionId: string | null; readonly text: string }>(inboxAnswerPlace(threadId, machine, decision.requestId));
  const selectedOptionId = kept?.optionId ?? null;
  const customText = kept?.text ?? "";
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));

  const trimmedText = customText.trim();
  const canSubmit =
    !disabled &&
    !submitting &&
    !decision.truncated &&
    (trimmedText.length > 0 || selectedOptionId !== null);

  // ratchet-allow react-effect-hooks -- binds 1-9 option keyboard shortcuts while viewing a decision in Inbox
  useEffect(() => {
    if (disabled || submitting || decision.truncated || decision.options.length === 0) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.defaultPrevented ||
        event.metaKey ||
        event.ctrlKey ||
        event.altKey ||
        event.shiftKey ||
        isImeComposingEvent(event) ||
        hasBlockingShortcutOverlay()
      ) {
        return;
      }
      if (isEditableFocused(event.target)) return;
      if (
        event.target instanceof HTMLElement &&
        event.target.closest(
          '[role="dialog"], [aria-modal="true"], [role="menu"], [role="combobox"], [data-slot$="popup"]',
        )
      ) {
        return;
      }
      const digit = Number.parseInt(event.key, 10);
      if (Number.isNaN(digit) || digit < 1 || digit > 9) return;
      const option = decision.options[digit - 1];
      if (!option) return;
      event.preventDefault();
      keep({ optionId: option.id, text: "" });
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [decision.options, decision.truncated, disabled, keep, submitting]);

  // A sent answer leaves nothing behind; one that failed stays to be sent again.
  const submit = async (body: Parameters<typeof onSubmit>[0]) => {
    if (await onSubmit(body)) keep(unlessChanged(kept));
  };
  const handleSubmit = () => {
    if (!canSubmit) return;
    if (decision.allowFreeText && trimmedText.length > 0) {
      void submit({ outcome: "answered", text: trimmedText });
      return;
    }
    if (selectedOptionId !== null) {
      void submit({ outcome: "decided", optionId: selectedOptionId });
    }
  };

  const fullPrompt = decision.context ? `${decision.title}\n\n${decision.context}` : decision.title;
  const promptDir = markdownProseDirection(fullPrompt);

  return (
    <section
      data-inbox-decision-card={decision.requestId}
      dir={promptDir}
      className="goat2-inbox-card"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="rounded-md border border-border bg-muted/40 px-2 py-0.5 text-[max(12px,0.75rem)] font-medium text-muted-foreground">
            {t("inbox.kind.decision")}
          </span>
          {decision.requiredProfile ? (
            <span
              data-inbox-required-profile={decision.requiredProfile}
              className="rounded-md border border-border/80 bg-background px-2 py-0.5 text-[max(12px,0.75rem)] font-medium text-foreground/80"
            >
              {t("inbox.requiredProfile", { profile: decision.requiredProfile })}
            </span>
          ) : null}
        </div>
        <time dateTime={createdAt} className="text-[max(12px,0.75rem)] text-muted-foreground tabular-nums">
          {decisionAge(createdAt, t, nowMs)}
        </time>
      </div>

      <div className="flex flex-col gap-2">
        <h2
          className="m-0 text-base font-semibold leading-snug text-foreground"
          dir={textDirection(decision.title)}
        >
          {decision.title}
        </h2>
        {decision.context ? (
          <ChatMarkdown
            text={decision.context}
            cwd={cwd}
            threadRef={threadRef}
            lineBreaks
            className="text-[max(12px,0.875rem)] text-foreground/85"
          />
        ) : null}
      </div>

      {decision.truncated ? (
        <div
          data-inbox-truncated=""
          className="flex flex-col gap-3 rounded-xl border border-border bg-muted/30 p-3.5 text-[max(12px,0.75rem)] text-muted-foreground"
        >
          <p className="m-0">{t("inbox.truncatedNotice")}</p>
          <div>
            <Button size="sm" variant="outline" onClick={onOpenThread}>
              {t("inbox.openThread")}
              <ChevronRightIcon className="size-3.5" aria-hidden />
            </Button>
          </div>
        </div>
      ) : (
        <>
          {decision.options.length > 0 ? (
            <div
              role="radiogroup"
              aria-label={t("inbox.decision.optionsAria")}
              className="flex flex-col gap-2"
            >
              {decision.options.map((option, index) => {
                const isSelected = trimmedText.length === 0 && selectedOptionId === option.id;
                return (
                  <button
                    key={option.id}
                    type="button"
                    role="radio"
                    aria-checked={isSelected}
                    data-inbox-option={option.id}
                    data-selected={isSelected ? "true" : "false"}
                    disabled={disabled || submitting}
                    onClick={() => {
                      keep({ optionId: option.id, text: "" });
                    }}
                    className="goat2-inbox-option"
                  >
                    <span className="mt-0.5 flex shrink-0 items-center">
                      <OptionRadio checked={isSelected} />
                    </span>
                    <span className="flex min-w-0 flex-1 flex-col gap-1">
                      <span className="flex flex-wrap items-center gap-1.5">
                        <span
                          className="text-[max(12px,0.875rem)] font-medium text-foreground"
                          dir={textDirection(option.label)}
                        >
                          {option.label}
                        </span>
                        {option.recommended ? (
                          <span
                            data-inbox-recommended=""
                            className="rounded-md border border-border bg-muted/60 px-1.5 py-px text-[max(12px,0.75rem)] font-medium text-foreground/80"
                          >
                            {t("inbox.recommended")}
                          </span>
                        ) : null}
                      </span>
                      {option.description ? (
                        <span
                          className="text-[max(12px,0.75rem)] leading-relaxed text-muted-foreground"
                          dir={textDirection(option.description)}
                        >
                          {option.description}
                        </span>
                      ) : null}
                    </span>
                    {index < 9 ? (
                      <span className="mt-0.5 shrink-0">
                        <Kbd>{index + 1}</Kbd>
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : null}

          {decision.allowFreeText ? (
            <div className="flex flex-col gap-1.5">
              <label className="sr-only" htmlFor={`inbox-decision-input-${decision.requestId}`}>
                {t("inbox.decision.freeTextLabel")}
              </label>
              <textarea
                id={`inbox-decision-input-${decision.requestId}`}
                data-inbox-free-text=""
                value={customText}
                disabled={disabled || submitting}
                placeholder={
                  decision.options.length > 0
                    ? t("inbox.decision.freeTextPlaceholder")
                    : t("inbox.question.freeTextPlaceholder")
                }
                onChange={(event) => {
                  const next = event.target.value;
                  keep({ optionId: next.trim().length > 0 ? null : selectedOptionId, text: next });
                }}
                onKeyDown={(event) => {
                  if (!event.metaKey && !event.ctrlKey && isImeComposingEvent(event)) return;
                  if ((event.metaKey || event.ctrlKey) && event.key === "Enter" && canSubmit) {
                    event.preventDefault();
                    handleSubmit();
                  }
                }}
                className="goat2-inbox-textarea"
              />
            </div>
          ) : null}

          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-border/60 pt-3">
            <Button
              type="button"
              size="sm"
              variant="ghost"
              data-inbox-not-now=""
              disabled={submitting}
              onClick={onSkip}
            >
              {t("inbox.notNow")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant="default"
              data-inbox-submit=""
              disabled={!canSubmit}
              onClick={handleSubmit}
            >
              {submitting ? t("ux.decision.submitting") : t("ux.decision.submitAnswer")}
            </Button>
          </div>
        </>
      )}
    </section>
  );
}
