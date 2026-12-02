import type {
  ProviderApprovalDecision,
  ProviderApprovalOption,
  ProviderUserInputAnswers,
  UserInputQuestion,
} from "@goat/contracts";
import { isWorkspaceImagePreviewPath } from "@goat/shared/filePreview";
import { FILE_HEADERS_ONLY, formatPatch, structuredPatch } from "diff";
import * as Option from "effect/Option";
import * as Predicate from "effect/Predicate";
import * as Schema from "effect/Schema";
import type * as EffectAcpSchema from "effect-acp/compat";
import * as AcpV2Schema from "effect-acp/schema";
import * as AcpWireSchema from "effect-acp/schema-v1";

import type { AcpAdapterV2Flavor } from "@goat/provider-acp/server/adapter";
import { parseElicitationForm } from "@goat/provider-acp/server/elicitationForm";
import type { AcpToolCallState } from "@goat/provider-acp/server/runtimeModel";
import {
  ACP_RAW_INPUT_PATH_KEYS,
  acpChangedPathsOfToolCall,
} from "@goat/provider-acp/server/clientPolicy";

import {
  ANTIGRAVITY_EDIT_DIFF_OMITTED,
  antigravityEditPatch,
  isAntigravitySnippetPatch,
  readAntigravityPreEditFile,
} from "./AntigravityEditLocation.ts";
import {
  antigravitySwarmAddChildSessionId,
  antigravitySwarmAddModel,
  identifyAntigravitySwarmToolCall,
  normalizeAntigravitySwarmToolPresentation,
  readAntigravityToolMeta,
  type AntigravitySwarmToolName,
} from "./AntigravitySwarmProtocol.ts";

export {
  antigravitySwarmAddChildSessionId,
  antigravitySwarmAddModel,
  type AntigravitySwarmToolName,
};

const TOOL_TEXT_LIMIT = 8_000;
const OVERSIZED_DIFF_TEXT_LIMIT = 1024 * 1024;
const OVERSIZED_DIFF_MAX_EDITS = 1_000;
const TOOL_TEXT_TRUNCATED = "[Earlier output truncated]\n\n";
const COMMAND_LINE_TRUNCATED = "\n\n[Command truncated]";
const QUESTION_LABEL_LIMIT = 512;

const NativeToolFields = Schema.Struct({
  command: Schema.optional(Schema.String),
  CommandLine: Schema.optional(Schema.String),
  command_line: Schema.optional(Schema.String),
  commandLine: Schema.optional(Schema.String),
  cwd: Schema.optional(Schema.String),
  Cwd: Schema.optional(Schema.String),
  WorkingDirectory: Schema.optional(Schema.String),
  working_dir: Schema.optional(Schema.String),
  workingDir: Schema.optional(Schema.String),
  combinedOutput: Schema.optional(Schema.String),
  combined_output: Schema.optional(Schema.String),
  exitCode: Schema.optional(Schema.Int),
  exit_code: Schema.optional(Schema.Int),
  imagePath: Schema.optional(Schema.String),
});
const decodeNativeToolFields = Schema.decodeUnknownOption(NativeToolFields);
const decodeSingleAnswer = Schema.decodeUnknownOption(
  Schema.Union([Schema.String, Schema.Tuple([Schema.String])]),
);
const V2DiffToolCallContent = Schema.Struct({
  type: Schema.Literal("diff"),
  changes: Schema.Array(AcpV2Schema.DiffChange),
  patch: Schema.optionalKey(Schema.NullOr(AcpV2Schema.DiffPatch)),
});
const decodeToolCallContent = Schema.decodeUnknownOption(
  Schema.Union([AcpWireSchema.ToolCallContent, V2DiffToolCallContent]),
);

// agy keeps its own `schedule` call in progress until the wake fires, then replies by itself.
const ANTIGRAVITY_SCHEDULE_TITLES = new Set(["Run schedule", "Running schedule"]);

function isAntigravityScheduleTool(toolCall: AcpToolCallState): boolean {
  return toolCall.title !== undefined && ANTIGRAVITY_SCHEDULE_TITLES.has(toolCall.title);
}

/**
 * Detached async work (daemons and native timers/crons) outlives the turn and wakes the thread
 * via post-settle continuation instead of holding the current run open and blocking queued wakes.
 */
export function antigravityToolIsDetachedBackground(toolCall: AcpToolCallState): boolean {
  if (isAntigravityScheduleTool(toolCall)) return true;
  const input = toolCall.data.rawInput;
  return toolCall.kind === "execute" && Predicate.isObject(input) && input.IsDaemon === true;
}

/**
 * Non-daemon background commands keep the current run open until they report back. Daemons and
 * native schedules finish the turn immediately so queued GOAT messages are never deadlocked.
 */
export function antigravityToolOutlivesPrompt(toolCall: AcpToolCallState): boolean {
  return antigravityCommandOutlivesPrompt(toolCall);
}

/** A non-daemon command the agent awaits; unlike a schedule or daemon, it reports progress while it runs. */
export function antigravityCommandOutlivesPrompt(toolCall: AcpToolCallState): boolean {
  if (isAntigravityScheduleTool(toolCall)) return false;
  const input = toolCall.data.rawInput;
  return toolCall.kind === "execute" && !(Predicate.isObject(input) && input.IsDaemon === true);
}

export function antigravityBackgroundToolMessageStatus(
  toolCall: AcpToolCallState,
  text: string,
): "completed" | "failed" | undefined {
  if (!/Task id/i.test(text) || !antigravityCommandOutlivesPrompt(toolCall)) return undefined;
  const parts: string[] = [];
  const visit = (value: unknown, depth: number): void => {
    if (depth > 4 || parts.length >= 32) return;
    if (typeof value === "string") {
      parts.push(value.slice(0, TOOL_TEXT_LIMIT));
      return;
    }
    if (Array.isArray(value)) {
      for (const entry of value.slice(0, 32)) visit(entry, depth + 1);
      return;
    }
    if (!Predicate.isObject(value)) return;
    for (const [key, entry] of Object.entries(value).slice(0, 32)) {
      if (
        ["text", "content", "output", "combinedOutput", "combined_output", "rawOutput"].includes(
          key,
        )
      )
        visit(entry, depth + 1);
    }
  };
  visit(toolCall.data.content, 0);
  visit(toolCall.data.rawOutput, 0);
  const id = parts
    .join("\n")
    .match(/Tool is running as a background task with task id:\s*([\w-]+\/task-\d+)/i)?.[1];
  if (id === undefined) return undefined;
  const match = text.match(
    /^Task id[ \t]+"([\w-]+\/task-\d+)"[ \t]+(?:(finished)[ \t]+with[ \t]+result|failed[ \t]+with[ \t]+error):/i,
  );
  if (match?.[1] !== id) return undefined;
  return match[2] === undefined ? "failed" : "completed";
}

/** Native questions share the permission method, but their choices are not approvals. */
export function isAntigravityUserInputRequest(
  request: EffectAcpSchema.RequestPermissionRequest,
): boolean {
  return request.toolCall.toolCallId.startsWith("interaction_");
}

export function selectAntigravityPermissionOptionId(
  request: EffectAcpSchema.RequestPermissionRequest,
  decision: ProviderApprovalDecision,
): string | undefined {
  if (decision === "cancel" || isAntigravityUserInputRequest(request)) {
    return undefined;
  }
  const kind =
    decision === "accept" ? "allow_once" : decision === "decline" ? "reject_once" : "allow_always";
  const option = request.options.find((entry) => entry.kind === kind);
  return option?.optionId.trim() ? option.optionId : undefined;
}

/** Copy truncated text so V8 cannot retain the original large string. */
const SECURITY_WARNING_META_KEY = "agy.security.warning";
const WARNING_TEXT_LIMIT = 512;
const decodeSecurityWarning = Schema.decodeUnknownOption(
  Schema.Struct({
    title: Schema.optional(Schema.String),
    message: Schema.optional(Schema.String),
  }),
);

/** Expose shell/web Allow Always _meta warnings as option text for both clients. */
function antigravitySecurityWarning(option: EffectAcpSchema.PermissionOption): string | undefined {
  const meta = option._meta;
  if (!Predicate.isObject(meta)) return undefined;
  const warning = Option.getOrUndefined(decodeSecurityWarning(meta[SECURITY_WARNING_META_KEY]));
  const text = warning?.message?.trim() || warning?.title?.trim();
  if (!text) return undefined;
  return text.length > WARNING_TEXT_LIMIT
    ? copyBoundedText(`${text.slice(0, WARNING_TEXT_LIMIT - 3)}...`)
    : text;
}

export function antigravityApprovalOptions(
  request: EffectAcpSchema.RequestPermissionRequest,
): ReadonlyArray<ProviderApprovalOption> {
  if (isAntigravityUserInputRequest(request)) return [];
  const options: ProviderApprovalOption[] = [];
  const optionWithKind = (kind: EffectAcpSchema.PermissionOption["kind"]) =>
    request.options.find((entry) => entry.kind === kind && entry.optionId.trim());
  const once = optionWithKind("allow_once");
  if (once) {
    options.push({ decision: "accept", label: "Allow once" });
  }
  const always = optionWithKind("allow_always");
  if (always) {
    const warning = antigravitySecurityWarning(always);
    options.push({
      decision: "acceptForSession",
      label: "Allow for this thread",
      ...(warning ? { warning } : {}),
    });
  }
  if (optionWithKind("reject_once")) {
    options.push({ decision: "decline", label: "Deny" });
  }
  options.push({ decision: "cancel", label: "Cancel" });
  return options;
}

function copyBoundedText(text: string): string {
  return Buffer.from(text, "utf16le").toString("utf16le");
}

function boundQuestionText(text: string, limit: number): string {
  if (text.length <= limit) return text;
  const prefix = text.slice(0, limit - 3).replace(/[\uD800-\uDBFF]$/u, "");
  return copyBoundedText(`${prefix}...`);
}

function questionLabel(option: EffectAcpSchema.PermissionOption): string {
  return boundQuestionText(option.name.trim() || option.optionId, QUESTION_LABEL_LIMIT);
}

const isAskQuestionForm = Schema.is(
  Schema.Struct({ properties: Schema.Record(Schema.String, Schema.Unknown) }),
);
const isAskQuestionField = Schema.is(
  Schema.Struct({ title: Schema.String, description: Schema.optional(Schema.String) }),
);
const isOtherField = Schema.is(
  Schema.Struct({ type: Schema.Literal("string"), title: Schema.Literal("Other") }),
);
const ASK_QUESTION_ID = /^q\d+$/;

/**
 * agy's ask_question sends each question as choice `qN` with an "Other" text field `qN_other`,
 * the question in the field's title, keys in lexical order (q1, q10, q2), and a count in the
 * message.
 */
export const extractAntigravityElicitationForm: NonNullable<
  AcpAdapterV2Flavor["extractElicitationForm"]
> = (request) => {
  if (request.mode !== "form" || !isAskQuestionForm(request.requestedSchema)) return undefined;
  const form = parseElicitationForm(request.requestedSchema, request.message);
  if (form === undefined) return undefined;
  const { properties } = request.requestedSchema;
  // The shared parser folds a single choice's `qN_other`; fold a multi-select's here too.
  const multiSelectValues = new Map(
    form.questions.flatMap((question) =>
      question.multiSelect && isOtherField(properties[`${question.id}_other`])
        ? [[question.id, new Set(question.options.map((option) => option.value ?? option.label))]]
        : [],
    ),
  );
  const folded = new Set([...multiSelectValues.keys()].map((id) => `${id}_other`));
  const visible = form.questions.filter((question) => !folded.has(question.id));
  const ordered = visible.every((question) => ASK_QUESTION_ID.test(question.id))
    ? visible.toSorted((left, right) => Number(left.id.slice(1)) - Number(right.id.slice(1)))
    : visible;
  const questions = ordered.map((parsed, index) => {
    const question = multiSelectValues.has(parsed.id)
      ? { ...parsed, allowCustomAnswer: true }
      : parsed;
    const field = properties[question.id];
    if (!isAskQuestionField(field) || field.description?.trim() || !field.title.trim()) {
      return question;
    }
    return { ...question, header: `Question ${index + 1}`, question: field.title.trim() };
  });
  return {
    questions,
    respond: (answers) => {
      // Typed text and attachment references (appended to the selection) go to `qN_other`.
      const prepared: Record<string, unknown> = { ...answers };
      for (const [id, values] of multiSelectValues) {
        const answer = answers[id];
        const extra =
          typeof answer === "string"
            ? [answer]
            : Array.isArray(answer)
              ? answer.filter((item) => !values.has(item))
              : [];
        if (extra.length === 0) continue;
        const selected = Array.isArray(answer) ? answer.filter((item) => values.has(item)) : [];
        prepared[id] = selected.length > 0 ? selected : undefined;
        prepared[`${id}_other`] = extra.join("\n");
      }
      const content = form.content(prepared);
      return content === undefined ? { action: "cancel" } : { action: "accept", content };
    },
  };
};

export function extractAntigravityUserInputQuestion(
  request: EffectAcpSchema.RequestPermissionRequest,
): UserInputQuestion | undefined {
  if (!isAntigravityUserInputRequest(request) || request.options.length === 0) {
    return undefined;
  }
  const ids = new Set<string>();
  for (const option of request.options) {
    if (!option.optionId.trim() || ids.has(option.optionId)) {
      return undefined;
    }
    ids.add(option.optionId);
  }
  const question = request.toolCall.title?.trim() || "Choose an option.";
  return {
    id: request.toolCall.toolCallId,
    header: "Question",
    question: boundQuestionText(question, TOOL_TEXT_LIMIT),
    multiSelect: false,
    allowCustomAnswer: false,
    options: request.options.map((option) => ({
      value: option.optionId,
      label: questionLabel(option),
      description: questionLabel(option),
    })),
  };
}

export function makeAntigravityUserInputResponse(
  request: EffectAcpSchema.RequestPermissionRequest,
  answers: ProviderUserInputAnswers,
): EffectAcpSchema.RequestPermissionResponse | undefined {
  if (extractAntigravityUserInputQuestion(request) === undefined) {
    return undefined;
  }
  const answer = Option.getOrUndefined(decodeSingleAnswer(answers[request.toolCall.toolCallId]));
  const value = typeof answer === "string" ? answer : answer?.[0];
  if (value === undefined) {
    return undefined;
  }
  const exact = request.options.find((option) => option.optionId === value);
  if (exact) {
    return { outcome: { outcome: "selected", optionId: exact.optionId } };
  }
  const matchingLabels = request.options.filter((option) => questionLabel(option) === value);
  const option = matchingLabels.length === 1 ? matchingLabels[0] : undefined;
  return option ? { outcome: { outcome: "selected", optionId: option.optionId } } : undefined;
}

function boundText(text: string, limit = TOOL_TEXT_LIMIT): string {
  return text.length <= limit
    ? text
    : copyBoundedText(`${TOOL_TEXT_TRUNCATED}${text.slice(-limit)}`);
}

function boundCommandText(text: string, limit = TOOL_TEXT_LIMIT): string {
  if (
    text.length <= limit ||
    (text.length <= limit + TOOL_TEXT_TRUNCATED.length && text.startsWith(TOOL_TEXT_TRUNCATED))
  ) {
    return text;
  }
  const tail = text.slice(-limit).replace(/^[\uDC00-\uDFFF]/u, "");
  return copyBoundedText(`${TOOL_TEXT_TRUNCATED}${tail}`);
}

// A command line's program and target are at its start, so it keeps its head.
function boundCommandLine(text: string, limit = TOOL_TEXT_LIMIT): string {
  if (
    text.length <= limit ||
    (text.length <= limit + COMMAND_LINE_TRUNCATED.length && text.endsWith(COMMAND_LINE_TRUNCATED))
  ) {
    return text;
  }
  const head = text.slice(0, limit).replace(/[\uD800-\uDBFF]$/u, "");
  return copyBoundedText(`${head}${COMMAND_LINE_TRUNCATED}`);
}

const COMMAND_LINE_FIELDS = new Set(["CommandLine", "command_line", "commandLine", "command"]);

const COMMAND_TEXT_FIELDS = new Set([
  "aggregatedOutput",
  "combinedOutput",
  "combined_output",
  "output",
  "text",
]);

/** Keeps the tail of long tool text, as every bounded tool payload does. */
export { boundText as boundAntigravityToolText };

/** True when bounding cut some of this text. */
export const isCutAntigravityToolText = (text: string) => text.includes(TOOL_TEXT_TRUNCATED);

interface ToolPayloadBudget {
  nodes: number;
  text: number;
}

function sanitizeToolValue(
  value: unknown,
  budget: ToolPayloadBudget,
  depth: number,
  field?: string,
): unknown {
  if (depth > 12 || budget.nodes-- <= 0) {
    return undefined;
  }
  if (typeof value === "string") {
    if (/^data:image\//i.test(value) || budget.text <= 0) {
      return undefined;
    }
    const bound =
      field === undefined
        ? boundText
        : COMMAND_LINE_FIELDS.has(field)
          ? boundCommandLine
          : COMMAND_TEXT_FIELDS.has(field)
            ? boundCommandText
            : boundText;
    const text = bound(value, Math.min(TOOL_TEXT_LIMIT, budget.text));
    budget.text -= text.length;
    return text;
  }
  if (Array.isArray(value)) {
    const result: unknown[] = [];
    for (const entry of value) {
      if (budget.nodes <= 0) break;
      const sanitized = sanitizeToolValue(entry, budget, depth + 1);
      if (sanitized !== undefined) result.push(sanitized);
    }
    return result;
  }
  if (!Predicate.isObject(value)) {
    return value;
  }
  const entries: Array<readonly [string, unknown]> = [];
  for (const [key, entry] of Object.entries(value)) {
    if (budget.nodes <= 0) break;
    if (
      (value.type === "image" && (key === "data" || key === "blob")) ||
      (key === "blob" &&
        typeof value.mimeType === "string" &&
        value.mimeType.startsWith("image/")) ||
      ((key === "formatted_output" || key === "formattedOutput") &&
        (entry === value.combinedOutput || entry === value.combined_output))
    ) {
      continue;
    }
    const sanitized = sanitizeToolValue(entry, budget, depth + 1, key);
    if (sanitized !== undefined) entries.push([key, sanitized]);
  }
  return Object.fromEntries(entries);
}

export function sanitizeAntigravityToolPayload(payload: unknown): unknown {
  return sanitizeToolValue(payload, { nodes: 512, text: 64_000 }, 0);
}
const isJsonRecord = Schema.is(Schema.Record(Schema.String, Schema.Json));

const ANTIGRAVITY_CLIENT_READ_TITLES = new Set([
  "Running client_view_file",
  "Run client_view_file?",
]);

function antigravityClientReadPath(update: {
  readonly title?: string | null;
  readonly locations?: ReadonlyArray<{ readonly path: string }> | null;
  readonly rawInput?: unknown;
}): string | undefined {
  if (!update.title || !ANTIGRAVITY_CLIENT_READ_TITLES.has(update.title)) return undefined;
  const target =
    update.locations?.[0]?.path ??
    (Predicate.isObject(update.rawInput) ? update.rawInput.absolute_path : undefined);
  return typeof target === "string" && target ? target : undefined;
}

/**
 * The agent never completes a subagent's `client_view_file` call, then fails every open call
 * with the next unrelated step error. Report reads GOAT served as completed instead.
 */
export function makeAntigravityReadRepair() {
  type Outcome = "served" | "refused";
  const openReads = new Map<
    string,
    { readonly path: string; readonly sessionId: string; outcome?: Outcome }
  >();
  // The agent runs a client tool in a background task, so its request can precede the announcement.
  const earlyOutcomes: Array<{ readonly path: string; readonly outcome: Outcome }> = [];
  return {
    /** Earlier turns' rows are already settled, and their unanswered reads must not take credit. */
    reset: () => {
      openReads.clear();
      earlyOutcomes.length = 0;
    },
    /**
     * Each `fs/read_text_file` request answers the oldest open read of its path, in order.
     * Returns the call a served read completes, so GOAT can report it without waiting.
     */
    attempted: (path: string, served: boolean) => {
      const outcome = served ? "served" : "refused";
      for (const [toolCallId, read] of openReads) {
        if (read.path !== path || read.outcome !== undefined) continue;
        read.outcome = outcome;
        return served ? { sessionId: read.sessionId, toolCallId } : undefined;
      }
      earlyOutcomes.push({ path, outcome });
      return undefined;
    },
    repair: (
      notification: EffectAcpSchema.SessionNotification,
    ): EffectAcpSchema.SessionNotification => {
      const update = notification.update;
      if (update.sessionUpdate !== "tool_call" && update.sessionUpdate !== "tool_call_update") {
        return notification;
      }
      const path = antigravityClientReadPath(update);
      if (path !== undefined && !openReads.has(update.toolCallId)) {
        const early = earlyOutcomes.findIndex((entry) => entry.path === path);
        const outcome = early === -1 ? undefined : earlyOutcomes.splice(early, 1)[0]?.outcome;
        const sessionId = notification.sessionId;
        openReads.set(
          update.toolCallId,
          outcome === undefined ? { path, sessionId } : { path, sessionId, outcome },
        );
      }
      const read = openReads.get(update.toolCallId);
      if (update.status === "pending" || update.status === "in_progress") {
        return read?.outcome === "served"
          ? { ...notification, update: { ...update, status: "completed" } }
          : notification;
      }
      if (update.status !== "completed" && update.status !== "failed") return notification;
      openReads.delete(update.toolCallId);
      if (update.status === "completed" || read?.outcome !== "served") return notification;
      const { rawOutput: _stepError, ...rest } = update;
      return { ...notification, update: { ...rest, status: "completed" } };
    },
  };
}

/** Stands in for a content entry the size limits removed or cut, so its paths read as unknown. */
const UNREAD_TOOL_CONTENT = { type: "_t3_unknown", originalType: "unread", raw: null } as const;

function namesSamePaths(
  sent: { readonly content: ReadonlyArray<unknown> },
  kept: { readonly content: ReadonlyArray<unknown> },
): boolean {
  const sentPaths = acpChangedPathsOfToolCall(sent);
  const keptPaths = acpChangedPathsOfToolCall(kept);
  if (sentPaths === "unknown" || keptPaths === "unknown") return sentPaths === keptPaths;
  return (
    sentPaths.length === keptPaths.length &&
    sentPaths.every((path, index) => path === keptPaths[index])
  );
}

/** The bounded raw input with each path the agent sent put back, or blanked when it is too long. */
function withSentRawInputPaths(sent: unknown, bounded: unknown): unknown {
  if (!Predicate.isObject(sent) || !Predicate.isObject(bounded)) return bounded;
  const paths: Record<string, string> = {};
  for (const key of ACP_RAW_INPUT_PATH_KEYS) {
    const path = sent[key];
    if (path === undefined || path === null || path === bounded[key]) continue;
    paths[key] = typeof path === "string" && path.length <= TOOL_TEXT_LIMIT ? path : "";
  }
  return { ...bounded, ...paths };
}

function isRawInputSnippetMatch(rawInput: unknown, oldText: string, newText: string): boolean {
  if (!Predicate.isObject(rawInput)) return false;
  if (rawInput.ReplacementChunks != null || rawInput.replacement_chunks != null) return true;
  for (const key of ["TargetContent", "target_content", "Target", "target"]) {
    if (rawInput[key] === oldText) return true;
  }
  for (const key of ["ReplacementContent", "replacement_content", "Replacement", "replacement"]) {
    if (rawInput[key] === newText) return true;
  }
  return false;
}

/**
 * When agy sends full pre/post-edit contents for a file larger than TOOL_TEXT_LIMIT, compute
 * its compact unified hunks before sanitizeToolValue truncates oldText/newText to their tail.
 */
function compactOversizedAntigravityDiffEntry(
  entry: unknown,
  rawInput: unknown,
  budget: ToolPayloadBudget,
  diffInputBudget: { remaining: number },
): EffectAcpSchema.ToolCallContent | undefined {
  if (
    !Predicate.isObject(entry) ||
    entry.type !== "diff" ||
    entry.patch !== undefined ||
    typeof entry.path !== "string" ||
    typeof entry.newText !== "string" ||
    typeof entry.oldText !== "string"
  ) {
    return undefined;
  }
  const oldText = entry.oldText;
  if (oldText.length <= TOOL_TEXT_LIMIT && entry.newText.length <= TOOL_TEXT_LIMIT) {
    return undefined;
  }
  const inputBytes = oldText.length + entry.newText.length;
  if (
    budget.nodes <= 0 ||
    entry.path.length === 0 ||
    entry.path.length >= budget.text ||
    entry.path.length > TOOL_TEXT_LIMIT ||
    oldText.length === 0 ||
    entry.newText.length === 0 ||
    Math.abs(oldText.length - entry.newText.length) > TOOL_TEXT_LIMIT ||
    inputBytes > diffInputBudget.remaining ||
    hasTruncatedText(oldText) ||
    hasTruncatedText(entry.newText) ||
    isRawInputSnippetMatch(rawInput, oldText, entry.newText)
  ) {
    return undefined;
  }
  diffInputBudget.remaining -= inputBytes;
  const structured = structuredPatch(
    entry.path,
    entry.path,
    oldText,
    entry.newText,
    undefined,
    undefined,
    {
      context: 3,
      maxEditLength: OVERSIZED_DIFF_MAX_EDITS,
    },
  );
  if (structured === undefined || structured.hunks.length === 0) return undefined;
  const formatted = formatPatch(structured, FILE_HEADERS_ONLY);
  const hunkStart = formatted.search(/^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/m);
  if (hunkStart === -1) return undefined;
  const hunks = formatted.slice(hunkStart);
  if (hunks.length > TOOL_TEXT_LIMIT || entry.path.length + hunks.length > budget.text) {
    return undefined;
  }
  budget.nodes -= 1;
  budget.text -= entry.path.length + hunks.length;
  return {
    type: "diff",
    changes: [{ operation: "modify", path: entry.path }],
    patch: { format: "git_patch", text: hunks },
  };
}

export function normalizeAntigravitySessionUpdate(
  notification: EffectAcpSchema.SessionNotification,
): EffectAcpSchema.SessionNotification {
  const update = notification.update;
  if (update.sessionUpdate !== "tool_call" && update.sessionUpdate !== "tool_call_update") {
    return notification;
  }
  const contentBudget = { nodes: 512, text: 32_000 };
  const diffInputBudget = { remaining: OVERSIZED_DIFF_TEXT_LIMIT };
  const content = update.content?.flatMap((entry) => {
    const compacted = compactOversizedAntigravityDiffEntry(
      entry,
      update.rawInput,
      contentBudget,
      diffInputBudget,
    );
    const decoded =
      compacted ??
      Option.getOrUndefined(decodeToolCallContent(sanitizeToolValue(entry, contentBudget, 0)));
    const kept = decoded === undefined ? [] : [decoded];
    // The size limits may drop an entry or cut its path; what is left is not the whole change.
    return namesSamePaths({ content: [entry] }, { content: kept })
      ? kept
      : [...kept, UNREAD_TOOL_CONTENT];
  });
  const meta = sanitizeAntigravityToolPayload(update._meta);
  return {
    ...notification,
    update: {
      ...update,
      ...(typeof update.title === "string" ? { title: boundText(update.title) } : {}),
      ...(update.rawInput !== undefined
        ? {
            rawInput: withSentRawInputPaths(
              update.rawInput,
              sanitizeAntigravityToolPayload(update.rawInput),
            ),
          }
        : {}),
      ...(update.rawOutput !== undefined
        ? { rawOutput: sanitizeAntigravityToolPayload(update.rawOutput) }
        : {}),
      ...(update.content !== undefined ? { content: content ?? [] } : {}),
      ...(update._meta !== undefined ? { _meta: isJsonRecord(meta) ? meta : null } : {}),
    },
  };
}

function localImagePath(imagePath: string | undefined): string | undefined {
  if (!imagePath || imagePath.length > TOOL_TEXT_LIMIT) {
    return undefined;
  }
  const path = imagePath.trim();
  if (!isWorkspaceImagePreviewPath(path)) {
    return undefined;
  }
  if (/^file:\/\//i.test(path)) {
    try {
      const url = new URL(path);
      if (url.hostname && url.hostname !== "localhost") return undefined;
      const pathname = decodeURIComponent(url.pathname);
      return /^\/[a-z]:\//i.test(pathname) ? pathname.slice(1) : pathname;
    } catch {
      return undefined;
    }
  }
  return /^[a-z][a-z\d+.-]*:/i.test(path) && !/^[a-z]:[\\/]/i.test(path) ? undefined : path;
}

function hasTruncatedText(value: unknown): boolean {
  if (typeof value === "string") return value.startsWith(TOOL_TEXT_TRUNCATED);
  return Predicate.isObject(value) && Object.values(value).some(hasTruncatedText);
}

/** The ACP adapter renders a diff's `patch.text` ahead of its bare old/new snippets. */
function withAntigravityEditPatches(
  content: ReadonlyArray<unknown>,
  data: Record<string, unknown>,
  readPreEditFile: ((path: string) => string | undefined) | undefined,
) {
  return content.map((entry) => {
    if (!Predicate.isObject(entry) || entry.type !== "diff") return entry;
    // Keep the first patch: once the edit runs, the file no longer holds the old text. A later
    // update's shared text budget can cut or drop it, and a cut patch would misplace the hunk.
    if (entry.patch !== undefined) {
      const patch: unknown = entry.patch;
      const cut =
        Predicate.isObject(patch) &&
        patch.format !== "omitted" &&
        (typeof patch.text !== "string" || patch.text.startsWith(TOOL_TEXT_TRUNCATED));
      return cut ? { ...entry, patch: { format: "omitted" } } : entry;
    }
    if (typeof entry.path !== "string") return entry;
    // Bounding keeps only the tail of long text, so a cut snippet cannot be located and a cut
    // old or new text would render the cut as file content.
    if ([data.rawInput, entry.oldText, entry.newText].some(hasTruncatedText))
      return { ...entry, patch: { format: "omitted" } };
    const text = antigravityEditPatch({
      path: entry.path,
      rawInput: data.rawInput,
      locations: data.locations,
      readPreEditFile,
    });
    // A truncated patch would no longer parse, and bare snippets would render at line 1.
    if (
      text === ANTIGRAVITY_EDIT_DIFF_OMITTED ||
      (text !== undefined && text.length > TOOL_TEXT_LIMIT)
    )
      return { ...entry, patch: { format: "omitted" } };
    if (text === undefined) return entry;
    return {
      ...entry,
      patch: isAntigravitySnippetPatch(text) ? { format: "snippet", text } : { text },
    };
  });
}

export function normalizeAntigravityToolCall(
  toolCall: AcpToolCallState,
  readPreEditFile = readAntigravityPreEditFile,
): AcpToolCallState {
  const input = Option.getOrUndefined(decodeNativeToolFields(toolCall.data.rawInput));
  const output = Option.getOrUndefined(decodeNativeToolFields(toolCall.data.rawOutput));
  const nativeCommand =
    input?.CommandLine ??
    input?.command_line ??
    input?.commandLine ??
    input?.command ??
    output?.commandLine ??
    output?.command_line ??
    toolCall.command;
  const command = nativeCommand?.trim() ? boundCommandLine(nativeCommand.trim()) : undefined;
  const nativeCwd =
    input?.Cwd ??
    input?.WorkingDirectory ??
    input?.working_dir ??
    input?.workingDir ??
    input?.cwd ??
    output?.workingDir ??
    output?.working_dir;
  const cwd = nativeCwd?.trim() ? boundText(nativeCwd.trim()) : undefined;
  const nativeOutput = output?.combinedOutput ?? output?.combined_output;
  const aggregatedOutput = nativeOutput === undefined ? undefined : boundCommandText(nativeOutput);
  const exitCode = output?.exitCode ?? output?.exit_code;
  const imagePath = localImagePath(output?.imagePath);
  const sanitizedData = sanitizeAntigravityToolPayload(toolCall.data);
  const data: Record<string, unknown> = Predicate.isObject(sanitizedData) ? sanitizedData : {};
  const kind = toolCall.kind ?? (command !== undefined ? "execute" : undefined);
  if (kind !== undefined) data.kind = kind;
  if (command !== undefined) data.command = command;
  if (cwd !== undefined) data.cwd = cwd;
  if (imagePath !== undefined) data.imagePath = imagePath;
  if (kind === "edit") {
    const content = Array.isArray(data.content) ? data.content : [];
    // Full-access edits report only a path; without a hunk the checkpoint diff is the review.
    data.content = content.some((entry) => Predicate.isObject(entry) && entry.type === "diff")
      ? withAntigravityEditPatches(
          content,
          data,
          toolCall.status === "pending" ? readPreEditFile : undefined,
        )
      : [...content, { type: "diff", patch: { format: "omitted" } }];
  }
  if (kind === "execute") {
    data.item = {
      ...(Predicate.isObject(data.item) ? data.item : {}),
      ...(command !== undefined ? { command } : {}),
      ...(cwd !== undefined ? { cwd } : {}),
      ...(aggregatedOutput !== undefined ? { aggregatedOutput } : {}),
      ...(exitCode !== undefined ? { exitCode } : {}),
    };
  }
  const normalized: AcpToolCallState = {
    ...toolCall,
    ...(kind !== undefined ? { kind } : {}),
    ...(command !== undefined ? { command } : {}),
    ...(toolCall.title !== undefined ? { title: boundText(toolCall.title) } : {}),
    ...(command !== undefined
      ? { detail: command }
      : toolCall.detail !== undefined
        ? { detail: boundText(toolCall.detail) }
        : {}),
    data,
  };
  return normalizeAntigravitySwarmToolPresentation(normalized, boundText);
}

export function isAntigravityOpenCommand(toolCall: AcpToolCallState): boolean {
  return toolCall.kind === "execute" && toolCall.status === "inProgress";
}

const ANTIGRAVITY_SUBAGENT_TITLES = new Set([
  "Running start_subagent",
  "Run start_subagent?",
  "Running invoke_subagent",
  "Run invoke_subagent?",
  // agy 1.5 auto-approved calls.
  "Run invoke_subagent",
]);

/** Classifies native Antigravity subagent and `swarm` worker launch tool calls. */
export function classifyAntigravitySubagentToolCall(
  toolCall: AcpToolCallState,
  rawPayload?: unknown,
): "subagent" | "mcp" | undefined {
  if (toolCall.kind !== undefined && toolCall.kind !== "other") return undefined;
  const swarm = identifyAntigravitySwarmToolCall(toolCall, rawPayload);
  if (swarm !== undefined) {
    if (swarm.tool !== "swarm") return undefined;
    if (swarm.mcp) return "mcp";
    return swarm.action?.toLowerCase() === "add" ? "subagent" : undefined;
  }
  if (toolCall.title === undefined || !ANTIGRAVITY_SUBAGENT_TITLES.has(toolCall.title)) {
    return undefined;
  }
  const meta = readAntigravityToolMeta(toolCall, rawPayload);
  return Predicate.isObject(meta) && meta.is_mcp_tool_call === true ? "mcp" : "subagent";
}

/** History sends a completed start before the separate result and its final status. */
export function isAntigravitySubagentReplayStart(rawPayload: unknown): boolean {
  const update = Predicate.isObject(rawPayload) ? rawPayload.update : undefined;
  return (
    Predicate.isObject(update) &&
    update.sessionUpdate === "tool_call" &&
    update.status === "completed" &&
    (update.rawOutput === undefined || update.rawOutput === null)
  );
}

export function antigravitySubagentOutput(toolCall: AcpToolCallState): string | undefined {
  const output = toolCall.data.rawOutput;
  return typeof output === "string" && output.trim() ? boundText(output.trim()) : undefined;
}

function antigravityUpdateSteps(
  rawInput: unknown,
):
  | Extract<EffectAcpSchema.SessionUpdate, { readonly sessionUpdate: "plan" }>["entries"]
  | undefined {
  if (!Predicate.isObject(rawInput) || !Array.isArray(rawInput.steps)) return undefined;
  const steps: ReadonlyArray<unknown> = rawInput.steps;
  return steps.flatMap((step) =>
    Predicate.isObject(step) && typeof step.title === "string"
      ? [
          {
            content: step.title,
            priority: "medium",
            status:
              step.status === "done"
                ? "completed"
                : typeof step.status === "string"
                  ? step.status
                  : "pending",
          },
        ]
      : [],
  );
}

/**
 * agy reports its update_steps checklist only as tool calls, never as ACP `plan` updates. Each
 * call carrying steps becomes a plan update; its other updates name it by id only and are dropped.
 */
export function makeAntigravityUpdateStepsPlans() {
  const calls = new Set<string>();
  return (
    notification: EffectAcpSchema.SessionNotification,
  ): EffectAcpSchema.SessionNotification | undefined => {
    const update = notification.update;
    if (update.sessionUpdate !== "tool_call" && update.sessionUpdate !== "tool_call_update") {
      return notification;
    }
    const key = `${notification.sessionId}\u0000${update.toolCallId}`;
    if (
      update.title === "Run update_steps" &&
      (update.kind === undefined || update.kind === null || update.kind === "other")
    ) {
      calls.add(key);
    }
    if (!calls.has(key)) return notification;
    if (update.status === "completed" || update.status === "failed") calls.delete(key);
    const entries = antigravityUpdateSteps(update.rawInput);
    return entries === undefined
      ? undefined
      : { ...notification, update: { sessionUpdate: "plan", entries } };
  };
}
