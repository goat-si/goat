// The text a computer-use call types, raw or redacted. @goat2/shared/toolActivity re-exports the public names.
import { asRecord, cuaDriverToolName } from "./toolSurface.ts";

/** The input field that holds what a computer-use tool types into the screen. */
const TYPED_TEXT_FIELDS: Readonly<Record<string, string>> = {
  type_text: "text",
  set_value: "value",
};
/**
 * What the server sends in place of typed text. Only this exact object counts as redacted: any raw
 * value, even a string that reads "N characters", is the agent's text and gets redacted again.
 */
export interface ComputerUseRedactedText {
  readonly redactedCharacters: number;
}

function redactedMarker(value: unknown): ComputerUseRedactedText | undefined {
  const record = asRecord(value);
  if (record === undefined || Object.keys(record).length !== 1) return undefined;
  const count = record.redactedCharacters;
  return typeof count === "number" && Number.isSafeInteger(count) && count >= 0
    ? { redactedCharacters: count }
    : undefined;
}

/** Where a computer-use call keeps its typed text: its input, or ACP's {server, tool, arguments}. */
function typedTextSlot(toolName: string | null | undefined, input: unknown) {
  const record = asRecord(input);
  if (record === undefined) return undefined;
  const tool =
    cuaDriverToolName(toolName) ??
    (record.server === "cua-driver" && typeof record.tool === "string" ? record.tool : undefined);
  const field = tool === undefined ? undefined : TYPED_TEXT_FIELDS[tool];
  if (field === undefined) return undefined;
  if (record[field] !== undefined) return { record, field, value: record[field], nested: false };
  const nested = asRecord(record.arguments);
  return nested?.[field] === undefined
    ? undefined
    : { record, field, value: nested[field], nested: true };
}

const rawLength = (value: unknown) =>
  typeof value === "string" ? value.length : (JSON.stringify(value) ?? String(value)).length;

/** How many characters a computer-use call typed, read from its raw or redacted input. */
export function computerUseTypedTextLength(
  toolName: string | null | undefined,
  input: unknown,
): number | undefined {
  const slot = typedTextSlot(toolName, input);
  if (slot === undefined) return undefined;
  return redactedMarker(slot.value)?.redactedCharacters ?? rawLength(slot.value);
}

const typedLength = (value: unknown) =>
  redactedMarker(value)?.redactedCharacters ?? rawLength(value);

/** A run_steps step's own fields; any other key names its tool and holds its arguments. */
const STEP_KEYS: ReadonlySet<string> = new Set([
  "tool",
  "args",
  "wait_for",
  "expect",
  "timeout_ms",
]);
/** Step tool names the driver reads as type_text and set_value. */
const STEP_ALIASES: Readonly<Record<string, string>> = { type: "type_text", set: "set_value" };
/** A wait_for or expect check names a field's value, which can be what a step typed into it. */
const CHECK_VALUE_FIELDS = ["value", "value_contains"] as const;

/** Receives each typed value, raw or already a marker, and returns what takes its place. */
type ReplaceValue = (value: unknown) => unknown;

/** A copy of `record` with `fields` replaced, or undefined when it has none of them. */
function replaceFields(record: unknown, fields: ReadonlyArray<string>, replace: ReplaceValue) {
  const object = asRecord(record);
  const present = fields.filter((field) => object?.[field] !== undefined);
  if (object === undefined || present.length === 0) return undefined;
  return {
    ...object,
    ...Object.fromEntries(present.map((field) => [field, replace(object[field])])),
  };
}

/**
 * A check's value fields always go. Its text is usually words on screen and stays readable,
 * unless it repeats a value the same batch typed or checked.
 */
const replaceCheck = (check: unknown, replace: ReplaceValue, typed: ReadonlySet<string>) => {
  const text = asRecord(check)?.text;
  const repeats =
    typeof text === "string" &&
    (typed.has(text) || [...typed].some((value) => value.length >= 4 && text.includes(value)));
  return replaceFields(
    check,
    repeats ? [...CHECK_VALUE_FIELDS, "text"] : CHECK_VALUE_FIELDS,
    replace,
  );
};

const replaceChecks = (checks: unknown, replace: ReplaceValue, typed: ReadonlySet<string>) =>
  Array.isArray(checks)
    ? checks.map((check) => replaceCheck(check, replace, typed) ?? check)
    : replaceCheck(checks, replace, typed);

/**
 * One run_steps step, `{tool, args}` or `{<tool>: args}` as the driver reads it, with its typed
 * text and the field values its checks name replaced. The driver skips a null key, so every other
 * key that names a typing tool is treated as the action.
 */
function replaceStep(step: unknown, replace: ReplaceValue, typed: ReadonlySet<string>): unknown {
  const object = asRecord(step);
  if (object === undefined) return step;
  const fieldOf = (tool: unknown) =>
    typeof tool === "string" ? TYPED_TEXT_FIELDS[STEP_ALIASES[tool] ?? tool] : undefined;
  const actions: ReadonlyArray<readonly [string, string | undefined]> =
    object.tool !== undefined
      ? [["args", fieldOf(object.tool)]]
      : Object.keys(object)
          .filter((key) => !STEP_KEYS.has(key) && object[key] !== null)
          .map((key) => [key, fieldOf(key)]);
  const replaced = actions.flatMap(([key, field]) => {
    const args = field === undefined ? undefined : replaceFields(object[key], [field], replace);
    return args === undefined ? [] : [[key, args] as const];
  });
  const waitFor = replaceCheck(object.wait_for, replace, typed);
  const expect = replaceChecks(object.expect, replace, typed);
  return {
    ...object,
    ...Object.fromEntries(replaced),
    ...(waitFor === undefined ? {} : { wait_for: waitFor }),
    ...(expect === undefined ? {} : { expect }),
  };
}

/** A call's arguments with what it types replaced, or undefined when it types nothing. */
function replaceArguments(tool: string, args: unknown, replace: ReplaceValue): unknown {
  const field = TYPED_TEXT_FIELDS[tool];
  if (field !== undefined) return replaceFields(args, [field], replace);
  // A script's literals can hold what it types, and no parse can tell which; it shows as a length.
  if (tool === "run_script") return replaceFields(args, ["script"], replace);
  const steps = asRecord(args)?.steps;
  if (tool !== "run_steps" || !Array.isArray(steps)) return undefined;
  // What the batch types or checks, raw, so a text check that repeats it goes too.
  const typed = new Set<string>();
  for (const step of steps)
    replaceStep(
      step,
      (value) => {
        if (typeof value === "string" && value !== "") typed.add(value);
        return value;
      },
      new Set(),
    );
  return { ...asRecord(args), steps: steps.map((step) => replaceStep(step, replace, typed)) };
}

export function replaceTypedValues(
  toolName: string | null | undefined,
  input: unknown,
  replace: ReplaceValue,
): unknown {
  const record = asRecord(input);
  if (record === undefined) return input;
  const tool =
    cuaDriverToolName(toolName) ??
    (record.server === "cua-driver" && typeof record.tool === "string" ? record.tool : undefined);
  if (tool === undefined) return input;
  const own = replaceArguments(tool, record, replace);
  if (own !== undefined) return own;
  const nested = replaceArguments(tool, record.arguments, replace);
  return nested === undefined ? input : { ...record, arguments: nested };
}

/**
 * The input with its typed text, raw or redacted, replaced by what `replace` makes of its length:
 * a type_text or set_value call's own, every one inside a run_steps batch, and a run_script source.
 */
export function replaceComputerUseTypedText(
  toolName: string | null | undefined,
  input: unknown,
  replace: (length: number) => unknown,
): unknown {
  return replaceTypedValues(toolName, input, (value) => replace(typedLength(value)));
}
