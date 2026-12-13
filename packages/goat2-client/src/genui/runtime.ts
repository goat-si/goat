// Pure Zone-A deterministic state engine, 5-binding evaluator, and 8-intent resolver for GenUI Interactive Cards.
import type {
  GenUiCardSpec,
  GenUiComputedOp,
  GenUiConditionOp,
  GenUiStateValue,
} from "@goat2/contracts-rs";
import { isValidGenUiIdentifier, validateGenUiRelativePath } from "./validate.ts";

const MAX_INTERPOLATED_CHARS = 8_192;

export interface GenUiCardState {
  readonly values: Readonly<Record<string, GenUiStateValue>>;
  readonly dismissed: boolean;
}

export type GenUiStateAction =
  | { readonly type: "set"; readonly key: string; readonly value: GenUiStateValue }
  | { readonly type: "reset" }
  | { readonly type: "dismiss" };

export interface GenUiEvaluatedBindings {
  readonly values: Readonly<Record<string, GenUiStateValue>>;
  readonly hiddenNodeIds: ReadonlySet<string>;
  readonly disabledNodeIds: ReadonlySet<string>;
  readonly textOverrides: ReadonlyMap<string, string>;
  readonly valueKeyByNodeId: ReadonlyMap<string, string>;
}

export type GenUiResolvedIntent =
  | { readonly kind: "send_prompt"; readonly text: string }
  | { readonly kind: "submit_form"; readonly title?: string; readonly payload: Readonly<Record<string, GenUiStateValue>>; readonly summaryText: string }
  | { readonly kind: "set_state"; readonly stateKey: string; readonly value: GenUiStateValue }
  | { readonly kind: "reset_state" }
  | { readonly kind: "copy_text"; readonly text: string }
  | { readonly kind: "open_file"; readonly relativePath: string; readonly line?: number }
  | { readonly kind: "run_command_proposal"; readonly command: string; readonly rationale?: string }
  | { readonly kind: "dismiss" };

function cloneNullProto(entries: Iterable<readonly [string, GenUiStateValue]>): Record<string, GenUiStateValue> {
  const out = Object.create(null) as Record<string, GenUiStateValue>;
  for (const [key, val] of entries) {
    if (!isValidGenUiIdentifier(key)) continue;
    out[key] = Array.isArray(val) ? [...val] : val;
  }
  return out;
}

function ownStateValue(values: Readonly<Record<string, GenUiStateValue>>, key: string): GenUiStateValue | undefined {
  if (!isValidGenUiIdentifier(key)) return undefined;
  return Object.prototype.hasOwnProperty.call(values, key) ? values[key] : undefined;
}

/** Formats a scalar state value into safe plain text without control characters. */
function formatStateScalar(value: GenUiStateValue | undefined): string {
  if (value === undefined || value === null) return "";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return Number.isFinite(value) ? String(value) : "";
  if (Array.isArray(value)) return value.join(", ");
  return value.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/gu, "");
}

/** Safe plain-text `{{key}}` template interpolation (no eval, no HTML, bounded output). */
export function interpolateGenUiTemplate(
  template: string,
  values: Readonly<Record<string, GenUiStateValue>>,
): string {
  const rendered = template.replace(/\{\{\s*([A-Za-z0-9_.-]{1,64})\s*\}\}/gu, (_match, rawKey: string) => {
    const val = ownStateValue(values, rawKey);
    return formatStateScalar(val);
  });
  const sanitized = rendered.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/gu, "");
  return sanitized.length > MAX_INTERPOLATED_CHARS ? sanitized.slice(0, MAX_INTERPOLATED_CHARS) : sanitized;
}

function isTruthyValue(value: GenUiStateValue | undefined): boolean {
  if (value === undefined || value === null || value === false) return false;
  if (typeof value === "number") return value !== 0 && Number.isFinite(value);
  if (typeof value === "string") return value.trim().length > 0;
  if (Array.isArray(value)) return value.length > 0;
  return true;
}

function valuesEqual(left: GenUiStateValue | undefined, right: GenUiStateValue | undefined): boolean {
  if (left === right) return true;
  if (Array.isArray(left) && Array.isArray(right)) {
    return left.length === right.length && left.every((item, i) => item === right[i]);
  }
  return false;
}

function evalCondition(
  op: GenUiConditionOp,
  current: GenUiStateValue | undefined,
  compareTo: GenUiStateValue | undefined,
): boolean {
  switch (op) {
    case "truthy":
      return isTruthyValue(current);
    case "falsy":
      return !isTruthyValue(current);
    case "equals":
      return valuesEqual(current, compareTo);
    case "not_equals":
      return !valuesEqual(current, compareTo);
  }
}

function evalComputed(
  op: GenUiComputedOp,
  sourceValues: readonly (GenUiStateValue | undefined)[],
  separator: string | undefined,
): GenUiStateValue {
  switch (op) {
    case "count":
      return sourceValues.reduce<number>((acc, val) => {
        if (Array.isArray(val)) return acc + val.length;
        return acc + (isTruthyValue(val) ? 1 : 0);
      }, 0);
    case "sum":
      return sourceValues.reduce<number>((acc, val) => {
        if (typeof val === "number" && Number.isFinite(val)) return acc + val;
        if (typeof val === "string") {
          const parsed = Number(val);
          if (Number.isFinite(parsed)) return acc + parsed;
        }
        return acc;
      }, 0);
    case "join":
      return sourceValues
        .map((v) => formatStateScalar(v))
        .filter((s) => s.length > 0)
        .join(separator ?? ", ");
    case "not":
      return !isTruthyValue(sourceValues[0]);
    case "equals":
      return sourceValues.length >= 2 ? valuesEqual(sourceValues[0], sourceValues[1]) : false;
    case "gt": {
      const a = typeof sourceValues[0] === "number" ? sourceValues[0] : Number(sourceValues[0]);
      const b = typeof sourceValues[1] === "number" ? sourceValues[1] : Number(sourceValues[1]);
      return Number.isFinite(a) && Number.isFinite(b) && a > b;
    }
    case "lt": {
      const a = typeof sourceValues[0] === "number" ? sourceValues[0] : Number(sourceValues[0]);
      const b = typeof sourceValues[1] === "number" ? sourceValues[1] : Number(sourceValues[1]);
      return Number.isFinite(a) && Number.isFinite(b) && a < b;
    }
  }
}

/** Creates initial local state for a GenUI card (applying initialState + value binding defaults). */
export function createGenUiCardState(spec: GenUiCardSpec): GenUiCardState {
  const entries: Array<readonly [string, GenUiStateValue]> = [];
  if (spec.initialState) {
    for (const [k, v] of Object.entries(spec.initialState)) {
      if (v !== undefined) entries.push([k, v]);
    }
  }
  const values = cloneNullProto(entries);
  for (const binding of spec.bindings ?? []) {
    if (binding.kind === "value" && binding.defaultValue !== undefined && ownStateValue(values, binding.stateKey) === undefined) {
      values[binding.stateKey] = Array.isArray(binding.defaultValue) ? [...binding.defaultValue] : binding.defaultValue;
    }
  }
  return { values, dismissed: false };
}

/** Pure state reducer for local GenUI card interactions. */
export function reduceGenUiCardState(
  spec: GenUiCardSpec,
  state: GenUiCardState,
  action: GenUiStateAction,
): GenUiCardState {
  switch (action.type) {
    case "set": {
      if (!isValidGenUiIdentifier(action.key)) return state;
      const next = cloneNullProto(Object.entries(state.values));
      next[action.key] = Array.isArray(action.value) ? [...action.value] : action.value;
      return { ...state, values: next };
    }
    case "reset":
      return createGenUiCardState(spec);
    case "dismiss":
      return { ...state, dismissed: true };
  }
}

/** Evaluates all 5 declarative binding kinds in a single deterministic cycle-free pass. */
export function evaluateGenUiBindings(
  spec: GenUiCardSpec,
  state: GenUiCardState,
): GenUiEvaluatedBindings {
  const values = cloneNullProto(Object.entries(state.values));
  const valueKeyByNodeId = new Map<string, string>();
  const hiddenNodeIds = new Set<string>();
  const disabledNodeIds = new Set<string>();
  const textOverrides = new Map<string, string>();
  const bindings = spec.bindings ?? [];

  // Pass 1: value defaults & node->key map
  for (const binding of bindings) {
    if (binding.kind === "value") {
      valueKeyByNodeId.set(binding.nodeId, binding.stateKey);
      if (binding.defaultValue !== undefined && ownStateValue(values, binding.stateKey) === undefined) {
        values[binding.stateKey] = Array.isArray(binding.defaultValue) ? [...binding.defaultValue] : binding.defaultValue;
      }
    }
  }

  // Pass 2: single-pass computed derivations (cycle-free by construction)
  for (const binding of bindings) {
    if (binding.kind === "computed" && isValidGenUiIdentifier(binding.targetKey)) {
      const sources = binding.sourceKeys.map((k) => ownStateValue(values, k));
      values[binding.targetKey] = evalComputed(binding.op, sources, binding.separator ?? undefined);
    }
  }

  // Pass 3: visibility, disabled, and plain-text template overrides
  for (const binding of bindings) {
    if (binding.kind === "visibility") {
      const visible = evalCondition(binding.op, ownStateValue(values, binding.stateKey), binding.compareTo);
      if (!visible) hiddenNodeIds.add(binding.nodeId);
    } else if (binding.kind === "disabled") {
      const disabled = evalCondition(binding.op, ownStateValue(values, binding.stateKey), binding.compareTo);
      if (disabled) disabledNodeIds.add(binding.nodeId);
    } else if (binding.kind === "text_template") {
      textOverrides.set(binding.nodeId, interpolateGenUiTemplate(binding.template, values));
    }
  }

  return { values, hiddenNodeIds, disabledNodeIds, textOverrides, valueKeyByNodeId };
}

/** Resolves a named typed intent safely against the current evaluated card state (user-gesture gated). */
export function resolveGenUiIntent(
  intentId: string,
  spec: GenUiCardSpec,
  state: GenUiCardState,
): GenUiResolvedIntent | null {
  if (!isValidGenUiIdentifier(intentId) || !spec.intents) return null;
  if (!Object.prototype.hasOwnProperty.call(spec.intents, intentId)) return null;
  const intent = spec.intents[intentId];
  if (!intent) return null;

  const evaluated = evaluateGenUiBindings(spec, state);
  switch (intent.kind) {
    case "send_prompt":
      return { kind: "send_prompt", text: interpolateGenUiTemplate(intent.promptTemplate, evaluated.values) };
    case "submit_form": {
      const payload = Object.create(null) as Record<string, GenUiStateValue>;
      const lines: string[] = [];
      if (intent.title) lines.push(intent.title);
      for (const field of intent.fields) {
        if (!isValidGenUiIdentifier(field)) continue;
        const val = ownStateValue(evaluated.values, field) ?? null;
        payload[field] = Array.isArray(val) ? [...val] : val;
        lines.push(`- ${field}: ${formatStateScalar(val)}`);
      }
      return {
        kind: "submit_form",
        ...(intent.title != null ? { title: intent.title } : {}),
        payload,
        summaryText: lines.join("\n"),
      };
    }
    case "set_state":
      return { kind: "set_state", stateKey: intent.stateKey, value: intent.value };
    case "reset_state":
      return { kind: "reset_state" };
    case "copy_text":
      return { kind: "copy_text", text: interpolateGenUiTemplate(intent.textTemplate, evaluated.values) };
    case "open_file": {
      const relativePath = validateGenUiRelativePath(intent.relativePath);
      return { kind: "open_file", relativePath, ...(intent.line != null ? { line: intent.line } : {}) };
    }
    case "run_command_proposal":
      return {
        kind: "run_command_proposal",
        command: interpolateGenUiTemplate(intent.commandTemplate, evaluated.values),
        ...(intent.rationale != null ? { rationale: intent.rationale } : {}),
      };
    case "dismiss":
      return { kind: "dismiss" };
  }
}
