// Composer controls v23 (Wave 5E): the pure logic behind the rail's speed bolt, the compact effort popover, the picker's
// footer dropdowns and the vertical effort fader. It reads only what the host reports for a model (optionDescriptors)
// and writes a selection the host already understands, so nothing on the wire changes:
//   - the reasoning select's steps, with Claude's Ultracode boolean folded in as the top step (Ultracode writes
//     effort "xhigh" + ultracode true, any lower step writes that effort + ultracode false), or a Cursor-style
//     "thinking" boolean as a two-step Off / On track;
//   - the speed tiers (Codex/Pi serviceTier select, or Claude/Cursor fastMode boolean as Standard | Fast);
//   - every remaining option (context window, agent, cyber access, booleans) for the footer and the options sub-card.
// Persistent (the ∞ button) stays on the opt-in persistenceMode switch (@goat2/client/persistence), not on these steps.
import { webT } from "../i18n/index.ts";
import { findReasoningDescriptor, resolveEffortStepIndex, selectableProviderOptionChoices, withImplicitFastModeDefault } from "./modelTraits.ts";
import type { Selection } from "./defaultSelection.ts";
import type { ServerProviderModel } from "./wire.ts";

export type Descriptor = NonNullable<NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"]>[number];
export type SelectDescriptor = Extract<Descriptor, { type: "select" }>;
export type BooleanDescriptor = Extract<Descriptor, { type: "boolean" }>;

/** The step id that stands for Claude's Ultracode boolean at the top of the reasoning track. */
export const ULTRACODE_STEP = "__ultracode__";
/** A step or a model that leaves the choice to the provider, as a cloud account offers one. */
export const PROVIDERS_CHOICE = "provider-default";
const ULTRACODE = "ultracode";
const THINKING = "thinking";
const PERSISTENCE = "persistenceMode";

export const descriptorsOf = (m: ServerProviderModel | undefined): Descriptor[] => [...(m?.capabilities?.optionDescriptors ?? [])];

/** The chosen value of an option: the selection's, else the model's current value, else its default choice. */
export function optionValue(selection: Selection, d: Descriptor): string | boolean | undefined {
  const v = selection.options?.find((o) => o.id === d.id)?.value;
  if (d.type === "boolean") return typeof v === "boolean" ? v : d.currentValue;
  return typeof v === "string" ? v : d.currentValue ?? d.options.find((o) => o.isDefault)?.id;
}

export const withOption = (selection: Selection, id: string, value: string | boolean): Selection =>
  ({ ...selection, options: [...(selection.options ?? []).filter((x) => x.id !== id), { id, value }] });

/** v1 findReasoningDescriptor: the model's reasoning steps (more than one), or null. */
export const reasoningOf = (m: ServerProviderModel | undefined): SelectDescriptor | null =>
  findReasoningDescriptor(descriptorsOf(m).filter((d): d is SelectDescriptor => d.type === "select"));

/** The selection as v1 persists it: a model with a Fast switch says Fast off unless chosen (withImplicitFastModeDefault). */
export function persisted(selection: Selection, m: ServerProviderModel | undefined): Selection {
  if (descriptorsOf(m).length === 0) return selection;
  const options = withImplicitFastModeDefault(descriptorsOf(m), selection.options);
  return options ? { ...selection, options: [...options] } : selection;
}

export interface EffortStep { readonly id: string; readonly label: string; readonly description?: string | undefined }

/** One linear reasoning track (horizontal slider in the effort popover, vertical fader in the picker). */
export interface EffortTrack {
  readonly kind: "select" | "boolean";
  /** The descriptor the track writes (reasoning select, or the thinking boolean). */
  readonly descriptorId: string;
  readonly steps: ReadonlyArray<EffortStep>;
  readonly index: number;
  /** The Ultracode boolean folded in as the last step. */
  readonly ultracodeId: string | null;
  /** The descriptor's own name ("Reasoning", "Thinking"). */
  readonly label: string;
}

const ultracodeOf = (m: ServerProviderModel | undefined): BooleanDescriptor | undefined =>
  descriptorsOf(m).find((d): d is BooleanDescriptor => d.type === "boolean" && d.id === ULTRACODE);
const thinkingOf = (m: ServerProviderModel | undefined): BooleanDescriptor | undefined =>
  descriptorsOf(m).find((d): d is BooleanDescriptor => d.type === "boolean" && d.id === THINKING);

/** The model's reasoning track for this selection, or null for a model with no reasoning control. */
export function resolveEffortTrack(selection: Selection, m: ServerProviderModel | undefined): EffortTrack | null {
  const sel = persisted(selection, m);
  const reasoning = reasoningOf(m);
  if (reasoning) {
    const choices = selectableProviderOptionChoices(reasoning);
    const ultra = ultracodeOf(m);
    const steps: EffortStep[] = [
      ...choices.map((o) => ({ id: o.id, label: o.label, description: o.description ?? undefined })),
      ...(ultra ? [{ id: ULTRACODE_STEP, label: ultra.label || "Ultracode", description: ultra.description ?? undefined }] : []),
    ];
    const v = optionValue(sel, reasoning);
    const index = ultra && optionValue(sel, ultra) === true ? steps.length - 1 : resolveEffortStepIndex(reasoning, typeof v === "string" ? v : null);
    return { kind: "select", descriptorId: reasoning.id, steps, index, ultracodeId: ultra?.id ?? null, label: reasoning.label };
  }
  const thinking = thinkingOf(m);
  if (thinking) {
    const steps = [{ id: "off", label: webT("modelChip.off") }, { id: "on", label: webT("modelChip.on") }];
    return { kind: "boolean", descriptorId: thinking.id, steps, index: optionValue(sel, thinking) === true ? 1 : 0, ultracodeId: null, label: thinking.label };
  }
  return null;
}

/** The selection after picking one step of the track (no-op for an unknown step). */
export function applyEffortStep(selection: Selection, m: ServerProviderModel | undefined, stepId: string): Selection {
  const sel = persisted(selection, m);
  const track = resolveEffortTrack(sel, m);
  if (!track || !track.steps.some((s) => s.id === stepId)) return sel;
  if (track.kind === "boolean") return withOption(sel, track.descriptorId, stepId === "on");
  if (stepId === ULTRACODE_STEP && track.ultracodeId) {
    const linear = track.steps.filter((s) => s.id !== ULTRACODE_STEP);
    const top = linear.find((s) => s.id === "xhigh") ?? linear[linear.length - 1];
    const withEffort = top ? withOption(sel, track.descriptorId, top.id) : sel;
    return withOption(withEffort, track.ultracodeId, true);
  }
  const next = withOption(sel, track.descriptorId, stepId);
  return track.ultracodeId ? withOption(next, track.ultracodeId, false) : next;
}

export type SpeedLevel = "standard" | "fast" | "ultrafast";
export interface SpeedChoice { readonly key: string; readonly label: string; readonly value: string | boolean; readonly description?: string | undefined; readonly level: SpeedLevel }
export interface SpeedTrack { readonly id: string; readonly choices: ReadonlyArray<SpeedChoice>; readonly index: number }

function levelOf(key: string, label: string, index: number): SpeedLevel {
  if (index === 0 || key === "default" || key === "standard") return "standard";
  return /ultra/i.test(key) || /ultra/i.test(label) ? "ultrafast" : "fast";
}

/**
 * The speed tiers a model offers: Codex's / Pi's service tier select exactly as the host reports it (Standard first, then
 * Fast, Ultrafast where listed), or the Fast switch (Claude, Cursor) as Standard | Fast; null when it offers none.
 */
export function speedChoicesOf(m: ServerProviderModel | undefined): Omit<SpeedTrack, "index"> | null {
  const ds = descriptorsOf(m);
  const tier = ds.find((d): d is SelectDescriptor => d.type === "select" && d.id === "serviceTier");
  if (tier) {
    const choices = selectableProviderOptionChoices(tier);
    if (choices.length > 1) {
      return { id: tier.id, choices: choices.map((o, i) => ({ key: o.id, label: o.label, value: o.id, description: o.description ?? undefined, level: levelOf(o.id, o.label, i) })) };
    }
  }
  if (ds.some((d) => d.type === "boolean" && d.id === "fastMode")) {
    return { id: "fastMode", choices: [
      { key: "standard", label: webT("modelChip.effort.standard"), value: false, description: webT("modelChip.speed.standardHint"), level: "standard" },
      { key: "fast", label: webT("modelChip.effort.fast"), value: true, description: webT("modelChip.speed.fastHint"), level: "fast" },
    ] };
  }
  return null;
}

/** The model's speed tiers with the chosen one (0 = Standard), read from the selection as v1 persists it. */
export function resolveSpeed(selection: Selection, m: ServerProviderModel | undefined): SpeedTrack | null {
  const speed = speedChoicesOf(m);
  if (!speed) return null;
  const d = descriptorsOf(m).find((x) => x.id === speed.id);
  const v = d ? optionValue(persisted(selection, m), d) : undefined;
  return { ...speed, index: Math.max(0, speed.choices.findIndex((c) => c.value === v)) };
}

/** The selection with the given speed tier. */
export function applySpeed(selection: Selection, m: ServerProviderModel | undefined, key: string): Selection {
  const speed = resolveSpeed(selection, m);
  const choice = speed?.choices.find((c) => c.key === key);
  return speed && choice ? withOption(persisted(selection, m), speed.id, choice.value) : selection;
}

/** The rail bolt's one click: the next speed tier, wrapping from the fastest back to Standard. */
export function cycleSpeed(selection: Selection, m: ServerProviderModel | undefined): Selection {
  const speed = resolveSpeed(selection, m);
  if (!speed) return selection;
  const next = speed.choices[(speed.index + 1) % speed.choices.length];
  return next ? applySpeed(selection, m, next.key) : selection;
}

/** A remaining option for the picker footer and the effort popover's options sub-card. */
export interface ExtraOption {
  readonly id: string;
  readonly label: string;
  readonly choices: ReadonlyArray<{ readonly key: string; readonly label: string; readonly value: string | boolean; readonly description?: string | undefined; readonly isDefault: boolean }>;
  readonly index: number;
}

/**
 * Every option that is neither the reasoning track (including a folded Ultracode or thinking switch), the speed nor
 * Persistence mode: selects with two or more choices first, then booleans as Off / On. Each says which choice is on.
 */
export function remainingOptions(selection: Selection, m: ServerProviderModel | undefined): ExtraOption[] {
  const sel = persisted(selection, m);
  const track = resolveEffortTrack(sel, m);
  const speed = speedChoicesOf(m);
  const rest = descriptorsOf(m).filter((d) => d.id !== PERSISTENCE && d.id !== track?.descriptorId && d.id !== track?.ultracodeId
    && d.id !== speed?.id && !(speed && d.id === "fastMode") && !(d.type === "select" && selectableProviderOptionChoices(d).length < 2));
  const ordered = [...rest.filter((d) => d.type === "select"), ...rest.filter((d) => d.type === "boolean")];
  return ordered.map((d) => {
    const v = optionValue(sel, d);
    if (d.type === "boolean") {
      const choices = [
        { key: "off", label: webT("modelChip.off"), value: false, isDefault: d.currentValue !== true },
        { key: "on", label: webT("modelChip.on"), value: true, isDefault: d.currentValue === true },
      ];
      return { id: d.id, label: d.label, choices, index: v === true ? 1 : 0 };
    }
    const choices = selectableProviderOptionChoices(d).map((o) => ({ key: o.id, label: o.label, value: o.id, description: o.description ?? undefined, isDefault: o.isDefault === true }));
    const at = choices.findIndex((c) => c.value === v);
    return { id: d.id, label: d.label, choices, index: at >= 0 ? at : Math.max(0, choices.findIndex((c) => c.isDefault)) };
  });
}

/** True when any remaining option sits away from its default (the options corner shows a quiet dot). */
export function hasNonDefaultOption(options: ReadonlyArray<ExtraOption>): boolean {
  return options.some((o) => o.choices[o.index]?.isDefault === false && o.choices.some((c) => c.isDefault));
}

/** The selection with one remaining option set. */
export const applyOption = (selection: Selection, m: ServerProviderModel | undefined, id: string, value: string | boolean): Selection =>
  withOption(persisted(selection, m), id, value);

