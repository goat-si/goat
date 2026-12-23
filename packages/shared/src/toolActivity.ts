import {
  asTrimmedString,
  classifyToolActivity,
  collectToolFilePaths,
  formatReadToolLabel,
  formatSearchToolLabel,
  recordHasKeys,
} from "@goat2/client/runtime/shared/toolActivityLabels";
import type { ToolLifecycleItemType } from "@goat2/contracts";
import {
  replaceComputerUseTypedText,
  replaceTypedValues,
} from "@goat2/client/runtime/shared/computerUseTypedText";
import { asRecord, dynamicToolSurface, isJavaScriptReplTool } from "@goat2/client/runtime/shared/toolSurface";

export {
  type ComputerUseRedactedText,
  computerUseTypedTextLength,
  replaceComputerUseTypedText,
} from "@goat2/client/runtime/shared/computerUseTypedText";
export {
  classifyToolActivity,
  collectToolFilePaths,
  formatReadToolLabel,
  formatSearchToolLabel,
  type ToolActivityAction,
} from "@goat2/client/runtime/shared/toolActivityLabels";
export {
  COMPUTER_USE_TOOL_SOURCE,
  cuaDriverToolName,
  dynamicToolSurface,
  isJavaScriptReplTool,
} from "@goat2/client/runtime/shared/toolSurface";

export function claudeSkillInvocation(
  toolName: string | null | undefined,
  input: unknown,
): { readonly name: string; readonly args: string | undefined } | undefined {
  if (toolName !== "Skill") return undefined;
  const record = asRecord(input);
  const name = asTrimmedString(record?.skill);
  return name === undefined ? undefined : { name, args: asTrimmedString(record?.args) };
}

/**
 * A computer-use call's input with its typed text replaced by a ComputerUseRedactedText (#1186).
 * The text can be a password, so nothing a client receives or exports carries it.
 */
export function redactComputerUseTypedText(
  toolName: string | null | undefined,
  input: unknown,
): unknown {
  return replaceComputerUseTypedText(toolName, input, (redactedCharacters) => ({
    redactedCharacters,
  }));
}

/** What a call's output shows in place of a value its input typed. */
const COMPUTER_USE_TYPED_OUTPUT = "[typed text]";
/** Shorter typed values are masked only as whole tokens, so "123" never eats into "1234". */
const MIN_EMBEDDED_TYPED_LENGTH = 4;
/** How many times a result may wrap JSON in a JSON string before it is masked as plain text. */
const MAX_JSON_DEPTH = 3;

const regexLiteral = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const escapeJson = (text: string) => JSON.stringify(text).slice(1, -1);

/**
 * Whether a key of this output object carries protocol structure or binary data, never text: a
 * content block's type, an image's MIME type, and image data in either the MCP or the Claude shape.
 */
const structuralKey = (object: Record<string, unknown>, key: string) =>
  key === "type" ||
  key === "mimeType" ||
  key === "media_type" ||
  (key === "data" &&
    (object.type === "image" ||
      object.type === "base64" ||
      typeof object.mimeType === "string" ||
      typeof object.media_type === "string"));

/** A masker for plain text: literal replacement for long values, whole tokens for short ones. */
function typedTextMask(typed: ReadonlySet<string>) {
  // Each value as typed and as JSON escapes it, for text that quotes it inside a string.
  const forms = new Set<string>();
  for (const value of typed) {
    let form = value;
    for (let depth = 0; depth <= MAX_JSON_DEPTH; depth++) {
      forms.add(form);
      form = escapeJson(form);
    }
  }
  const sorted = [...forms].sort((left, right) => right.length - left.length);
  const long = sorted.filter((form) => form.length >= MIN_EMBEDDED_TYPED_LENGTH);
  // Short values go as whole tokens in any script. A lone punctuation mark, such as a quote,
  // would match all over the text, so it goes only where it is the whole string.
  const short = sorted.filter(
    (form) =>
      form.length < MIN_EMBEDDED_TYPED_LENGTH && (form.length > 1 || /[\p{L}\p{N}]/u.test(form)),
  );
  const tokens =
    short.length === 0
      ? undefined
      : new RegExp(
          `(?<![\\p{L}\\p{N}])(?:${short.map(regexLiteral).join("|")})(?![\\p{L}\\p{N}])`,
          "gu",
        );
  return (text: string) => {
    if (typed.has(text)) return COMPUTER_USE_TYPED_OUTPUT;
    let masked = text;
    for (const form of long) masked = masked.split(form).join(COMPUTER_USE_TYPED_OUTPUT);
    return tokens === undefined ? masked : masked.replace(tokens, COMPUTER_USE_TYPED_OUTPUT);
  };
}

/**
 * A computer-use call's output with every value its input typed masked, since a batch report can
 * echo a checked value. Text that is JSON is masked value by value and written back, so keys,
 * content types, MIME types and image data stay intact. A script's own results are page reads,
 * which private mode governs.
 */
export function redactComputerUseTypedOutput(
  toolName: string | null | undefined,
  input: unknown,
  output: unknown,
): unknown {
  const typed = new Set<string>();
  replaceTypedValues(toolName, input, (value) => {
    if (typeof value === "string" && value.length > 0) typed.add(value);
    return value;
  });
  if (typed.size === 0 || output === undefined) return output;
  const mask = typedTextMask(typed);
  const walk = (value: unknown, depth: number): unknown => {
    if (typeof value === "string") return maskString(value, depth);
    if (Array.isArray(value)) return value.map((each) => walk(each, depth));
    const object = asRecord(value);
    return object === undefined
      ? value
      : Object.fromEntries(
          Object.entries(object).map(([key, each]) => [
            key,
            structuralKey(object, key) ? each : walk(each, depth),
          ]),
        );
  };
  const maskString = (text: string, depth: number): string => {
    // A typed value can itself be JSON; it goes whole before it is read as structure.
    if (typed.has(text)) return COMPUTER_USE_TYPED_OUTPUT;
    const start = text.trimStart()[0];
    if (depth < MAX_JSON_DEPTH && (start === "{" || start === "[")) {
      let parsed: unknown;
      try {
        parsed = JSON.parse(text);
      } catch {
        return mask(text);
      }
      const walked = walk(parsed, depth + 1);
      const written = JSON.stringify(walked);
      return written === JSON.stringify(parsed) ? text : written;
    }
    return mask(text);
  };
  return walk(output, 0);
}

export function dynamicToolTitle(
  toolName: string | null | undefined,
  input: unknown,
  retainedTitle?: string | null,
): string | undefined {
  if (isJavaScriptReplTool(toolName)) {
    const title = asTrimmedString(retainedTitle);
    const meaningfulTitle =
      title && title.toLowerCase() !== "js" && title.toLowerCase() !== toolName?.toLowerCase()
        ? title
        : undefined;
    return (
      asTrimmedString(asRecord(input)?.title) ??
      meaningfulTitle ??
      (dynamicToolSurface(toolName, input) === "computer" ? "Computer use" : "Run JavaScript")
    );
  }
  const skill = claudeSkillInvocation(toolName, input);
  return skill === undefined ? undefined : `Skill: ${skill.name}`;
}

function normalizeCommandValue(value: unknown): string | undefined {
  const direct = asTrimmedString(value);
  if (direct) {
    return direct;
  }
  if (!Array.isArray(value)) {
    return undefined;
  }
  const parts: string[] = [];
  for (const entry of value) {
    const part = asTrimmedString(entry);
    if (part !== undefined) {
      parts.push(part);
    }
  }
  return parts.length > 0 ? parts.join(" ") : undefined;
}

function stripTrailingExitCode(value: string | undefined): string | undefined {
  const trimmed = value?.trim();
  if (!trimmed) {
    return undefined;
  }
  const match = /^(?<output>[\s\S]*?)(?:\s*<exited with exit code \d+>)\s*$/iu.exec(trimmed);
  const output = match?.groups?.output?.trim() ?? trimmed;
  return output.length > 0 ? output : undefined;
}

function extractCommandFromTitle(title: string | undefined): string | undefined {
  if (!title) {
    return undefined;
  }
  const backtickMatch = /`([^`]+)`/u.exec(title);
  return backtickMatch?.[1]?.trim() || undefined;
}

function extractToolCommand(data: Record<string, unknown> | undefined, title: string | undefined) {
  const item = asRecord(data?.item);
  const itemInput = asRecord(item?.input);
  const itemResult = asRecord(item?.result);
  const rawInput = asRecord(data?.rawInput);
  const candidates = [
    normalizeCommandValue(item?.command),
    normalizeCommandValue(itemInput?.command),
    normalizeCommandValue(itemResult?.command),
    normalizeCommandValue(data?.command),
    normalizeCommandValue(rawInput?.command),
  ];
  const direct = candidates.find((candidate) => candidate !== undefined);
  if (direct) {
    return direct;
  }
  const executable = asTrimmedString(rawInput?.executable);
  const args = normalizeCommandValue(rawInput?.args);
  if (executable && args) {
    return `${executable} ${args}`;
  }
  if (executable) {
    return executable;
  }
  return extractCommandFromTitle(title);
}

function extractPrimaryPath(data: Record<string, unknown> | undefined): string | undefined {
  return collectToolFilePaths(data)[0];
}

/**
 * A null field clears it (ACP v2) and a nonempty rawInput replaces the previous one.
 * An empty rawInput keeps the previous one; later ACP updates often resend an empty object.
 */
export function mergeToolActivityData(
  previous: unknown,
  next: unknown,
): Record<string, unknown> | undefined {
  const previousRecord = asRecord(previous);
  const nextRecord = asRecord(next);
  if (!nextRecord) {
    return previousRecord;
  }
  const merged = { ...previousRecord, ...nextRecord };
  for (const [key, value] of Object.entries(merged)) {
    if (value === null) {
      delete merged[key];
    }
  }
  if (!previousRecord || nextRecord.rawInput === null) {
    return merged;
  }
  const previousInput = asRecord(previousRecord.rawInput);
  const nextInput = asRecord(nextRecord.rawInput);
  const rawInput = recordHasKeys(nextInput) ? nextInput : (previousInput ?? nextInput);
  if (recordHasKeys(rawInput)) {
    merged.rawInput = rawInput;
  } else {
    delete merged.rawInput;
  }
  return merged;
}

function normalizeEquivalentValue(value: string | undefined): string | undefined {
  const trimmed = asTrimmedString(value);
  if (!trimmed) {
    return undefined;
  }
  return trimmed
    .replace(/\s+/gu, " ")
    .replace(/\s+(?:complete|completed|started)\s*$/iu, "")
    .trim();
}

function isEquivalent(left: string | undefined, right: string | undefined): boolean {
  const normalizedLeft = normalizeEquivalentValue(left)?.toLowerCase();
  const normalizedRight = normalizeEquivalentValue(right)?.toLowerCase();
  return normalizedLeft !== undefined && normalizedLeft === normalizedRight;
}

export interface ToolActivityPresentationInput {
  readonly itemType?: ToolLifecycleItemType | null | undefined;
  readonly title?: string | null | undefined;
  readonly detail?: string | null | undefined;
  readonly data?: unknown;
  readonly fallbackSummary?: string | null | undefined;
}

export interface ToolActivityPresentation {
  readonly summary: string;
  readonly detail?: string | undefined;
}

export function deriveToolActivityPresentation(
  input: ToolActivityPresentationInput,
): ToolActivityPresentation {
  const title = asTrimmedString(input.title);
  const detail = stripTrailingExitCode(asTrimmedString(input.detail));
  const fallbackSummary = asTrimmedString(input.fallbackSummary) ?? "Tool";
  const data = asRecord(input.data);
  const command = extractToolCommand(data, title);
  const primaryPath = extractPrimaryPath(data);
  const action = classifyToolActivity({
    itemType: input.itemType,
    title,
    data,
  });

  if (action === "command") {
    return {
      summary: "Ran command",
      ...(command ? { detail: command } : {}),
    };
  }

  if (action === "read") {
    if (primaryPath) {
      return {
        summary: formatReadToolLabel(primaryPath),
      };
    }
    return {
      summary: "Read file",
    };
  }

  if (action === "file_change") {
    return {
      summary: "Changed files",
      ...(primaryPath ? { detail: primaryPath } : {}),
    };
  }

  if (action === "search") {
    const searchLabel = formatSearchToolLabel(data);
    if (searchLabel) {
      return { summary: searchLabel };
    }
    return {
      summary: "Searched files",
    };
  }

  if (detail && !isEquivalent(detail, title) && !isEquivalent(detail, fallbackSummary)) {
    return {
      summary: title ?? fallbackSummary,
      detail,
    };
  }

  return {
    summary: title ?? fallbackSummary,
  };
}
