// Parity-Pair: crates/goat2-client-core/src/feed_projection/requests.rs
/**
 * Pure parts of projecting a host DecisionItem (SubscribeInbox, decision.list) into the v1 decision shape, shared by the
 * web inbox feed (apps/web/src/inbox/feed.ts) and the phone (packages/client-runtime/src/goat2/
 * decisionMethod.ts). Each client keeps its own thread addressing (`from`), status, routing default, pending approval
 * (its kind clamp is shared separately) and phone-only option rewrites; these helpers hold the field rules both read the
 * same way.
 */
import type { DecisionItem, UserInputQuestion } from "@goat2/contracts-rs";
import { trimNonEmpty } from "./providerSanitize.ts";

export interface ProjectedDecisionOption {
  readonly id: string;
  readonly label: string;
  readonly consequence: string;
}

/** Options with a blank id or label are dropped; a missing consequence reads as "". */
export function sanitizeDecisionOptions(options: unknown): ProjectedDecisionOption[] {
  if (!Array.isArray(options)) return [];
  return options.flatMap((option: { readonly id?: unknown; readonly label?: unknown; readonly consequence?: unknown }) => {
    const id = trimNonEmpty(option?.id);
    const label = trimNonEmpty(option?.label);
    if (id === undefined || label === undefined) return [];
    return [{ id, label, consequence: typeof option.consequence === "string" ? option.consequence : "" }];
  });
}

export interface ProjectedQuestionOption {
  readonly label: string;
  readonly description: string;
  readonly value?: string;
  readonly preview?: string;
}

export interface ProjectedUserInputQuestion {
  readonly id: string;
  readonly header: string;
  readonly question: string;
  readonly options: ProjectedQuestionOption[];
  /** Present only when the host sent a boolean; the web reads a missing value as single select. */
  readonly multiSelect?: boolean;
  readonly allowCustomAnswer?: boolean;
  readonly initialAnswer?: string;
  readonly required?: boolean;
}

/**
 * One pending question: a blank id becomes question-<n>, header and question text fall back to each other and then to
 * "Question", and an option needs a label (its label, value or description, in that order).
 */
export function sanitizeUserInputQuestion(question: UserInputQuestion, index: number): ProjectedUserInputQuestion {
  const id = trimNonEmpty(question.id) ?? `question-${index + 1}`;
  const headerText = trimNonEmpty(question.header);
  const questionText = trimNonEmpty(question.question);
  const options = Array.isArray(question.options)
    ? question.options.flatMap((option) => {
        const label = trimNonEmpty(option.label) ?? trimNonEmpty(option.value) ?? trimNonEmpty(option.description);
        if (label === undefined) return [];
        const description = trimNonEmpty(option.description) ?? label;
        return [
          {
            label,
            description,
            ...(typeof option.value === "string" ? { value: option.value } : {}),
            ...(typeof option.preview === "string" ? { preview: option.preview } : {}),
          },
        ];
      })
    : [];
  return {
    id,
    header: headerText ?? questionText ?? "Question",
    question: questionText ?? headerText ?? "Question",
    options,
    ...(typeof question.multiSelect === "boolean" ? { multiSelect: question.multiSelect } : {}),
    ...(typeof question.allowCustomAnswer === "boolean" ? { allowCustomAnswer: question.allowCustomAnswer } : {}),
    ...(typeof question.initialAnswer === "string" ? { initialAnswer: question.initialAnswer } : {}),
    ...(typeof question.required === "boolean" ? { required: question.required } : {}),
  };
}

export interface DecisionItemCommonFields {
  readonly title: string;
  readonly context: string;
  readonly recommended: string | null;
  readonly requiredProfile: "person" | "agent";
  readonly expiresAt: string | null;
  readonly answer: string | null;
  readonly answeredBy: string | null;
  readonly answeredByLabel?: string;
  readonly createdAt: string;
  readonly updatedAt: string;
  readonly humanRequired: boolean;
  readonly escalation?: DecisionItem["escalation"];
}

/** The fields both clients copy from a host item the same way (wrong types read as their empty value). */
export function decisionItemCommonFields(item: DecisionItem): DecisionItemCommonFields {
  return {
    title: trimNonEmpty(item.title) ?? "Request",
    context: typeof item.context === "string" ? item.context : "",
    recommended: typeof item.recommended === "string" ? item.recommended : null,
    requiredProfile: item.humanRequired ? "person" : "agent",
    expiresAt: typeof item.expiresAt === "string" ? item.expiresAt : null,
    answer: typeof item.answer === "string" ? item.answer : null,
    answeredBy: typeof item.answeredBy === "string" ? item.answeredBy : null,
    ...(typeof item.answeredByLabel === "string" ? { answeredByLabel: item.answeredByLabel } : {}),
    createdAt: item.createdAt,
    updatedAt: item.updatedAt,
    humanRequired: Boolean(item.humanRequired),
    ...(item.escalation !== undefined ? { escalation: item.escalation } : {}),
  };
}
