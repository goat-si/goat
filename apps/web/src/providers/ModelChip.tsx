// The composer's model and effort controls (boards 1QM8-2, 2O3S-0, 1QYE-2; GOAT 1's two controls): the model control
// (logo + short name) opens the model list - a provider rail (favourites, the providers you added, + to add one) and
// the selected provider's models with stars; a provider that needs you carries a red status dot and offers its sign-in
// in place of its list (principle 8: pickers pick; the flow continues in Settings > Providers). The effort control
// (the reasoning step, shown when the model has reasoning steps) opens v1's ComposerTraitsPicker: step name, model
// (opens the model list), reasoning slider, other options. The choice applies from the thread's next turn through
// change_thread (docs/part2/provider-wire.md); a composer without a thread yet keeps it for start_thread.
import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Slider as SliderPrimitive } from "@base-ui/react/slider";
import { useClient } from "../host/HostProvider.tsx";
import { resolveModelShortName } from "../v1/packages/client-runtime/src/modelShortName.ts";
import { descriptorsWithSelection, effortStepFraction, findReasoningDescriptor, resolveEffortStepIndex, selectableProviderOptionChoices, composerTraitsLabel, withImplicitFastModeDefault } from "./modelTraits.ts";
import { ChevronRightIcon as AltArrowRightIcon } from "../v1/components/solar/index.tsx";
import { useProviderCall, useProviderEntries } from "./context.tsx";
import { favoriteKey, toggleFavorite, useFavorites } from "./favorites.ts";
import { openProviders } from "./navigation.ts";
import { addedProviders, providerState, title, titleParts, iconOf } from "./view.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import { FAINT, FONT, INK, LINE, Logo, MUTED, text } from "./ui.tsx";
import { lockedProviderReason, matchesProviderLock, type ProviderLock } from "./lock.ts";

export interface Selection { instanceId: string; model: string; options?: Array<{ id: string; value: string | boolean }> | null }

/** What a thread without a card runs until the person picks (the GOAT 2 default since Part 1). */
export const DEFAULT_SELECTION: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

/** change_thread commands still in flight per thread, in order; each resolves to whether every change so far took. */
const inflight = new Map<string, Promise<boolean>>();
const inflightListeners = new Set<() => void>();
const notifyInflight = () => { for (const l of inflightListeners) l(); };
/** True while a model change for the thread waits for the host's answer. */
export const modelChangePending = (threadId: string | null | undefined) => threadId ? inflight.has(threadId) : false;
/**
 * A composer holds its message while the thread's model change is pending: sending then would race the change, and a
 * held copy could be lost if the composer goes away before a refusal. The text simply stays in the composer until the
 * change settles (a refusal shows on the model control).
 */
export function useModelChangePending(threadId: string | null | undefined): boolean {
  return useSyncExternalStore((l) => { inflightListeners.add(l); return () => { inflightListeners.delete(l); }; },
    () => modelChangePending(threadId), () => false);
}

const sameSelection = (a: Selection, b: Selection) =>
  a.instanceId === b.instanceId && a.model === b.model && JSON.stringify(a.options ?? []) === JSON.stringify(b.options ?? []);

/**
 * change_thread on a thread (null when there is no thread to change). Changes go out one at a time in order. The
 * latest pick shows until every queued change has its answer and the thread's card reports it, so a second pick builds
 * on the first and a quick A -> B -> A never shows B while A is still queued.
 */
export function useThreadModelChange(threadId: string | null, current?: Selection) {
  const client = useClient();
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<Selection | null>(null);
  const [queueDone, setQueueDone] = useState(0);
  const latest = useRef(0);
  useEffect(() => {
    if (pending && current && sameSelection(pending, current) && !(threadId && inflight.has(threadId))) setPending(null);
  }, [pending, current, threadId, queueDone]);
  useEffect(() => { setPending(null); setError(null); }, [threadId]);
  const change = threadId === null ? null : (selection: Selection) => {
    setError(null);
    setPending(selection);
    const mine = ++latest.current;
    const next = (inflight.get(threadId) ?? Promise.resolve(true)).then(async (tookSoFar) => {
      const r = await client.command({ type: "change_thread", threadId, modelSelection: {
        instanceId: selection.instanceId, model: selection.model, ...(selection.options?.length ? { options: selection.options } : {}),
      } });
      if (!r.ok) {
        setError(r.error?.message ?? "Could not change the model.");
        if (mine === latest.current) setPending(null);
      }
      return tookSoFar && r.ok;
    });
    inflight.set(threadId, next);
    notifyInflight();
    void next.finally(() => { if (inflight.get(threadId) === next) inflight.delete(threadId); notifyInflight(); setQueueDone((n) => n + 1); });
  };
  // True while this thread's model change waits for the host: the composers hold the message, the chip says so.
  const applying = useModelChangePending(threadId);
  return { change, error, selection: pending ?? current ?? null, applying };
}

const REASONING = "reasoningEffort";
type Descriptor = NonNullable<NonNullable<ServerProviderModel["capabilities"]>["optionDescriptors"]>[number];
type SelectDescriptor = Extract<Descriptor, { type: "select" }>;
/** The chosen value of an option: the selection's, else the model's current value, else its default choice. */
function optionValue(selection: Selection, d: Descriptor): string | boolean | undefined {
  const v = selection.options?.find((o) => o.id === d.id)?.value;
  if (d.type === "boolean") return typeof v === "boolean" ? v : d.currentValue;
  return typeof v === "string" ? v : d.currentValue ?? d.options.find((o) => o.isDefault)?.id;
}
const withOption = (selection: Selection, id: string, value: string | boolean): Selection =>
  ({ ...selection, options: [...(selection.options ?? []).filter((x) => x.id !== id), { id, value }] });
const descriptorsOf = (m: ServerProviderModel | undefined): Descriptor[] => [...(m?.capabilities?.optionDescriptors ?? [])];
/** v1 findReasoningDescriptor: the model's reasoning steps (more than one), or null. */
const reasoningOf = (m: ServerProviderModel | undefined) =>
  findReasoningDescriptor(descriptorsOf(m).filter((d): d is SelectDescriptor => d.type === "select"));
/** The selection as v1 persists it: a model with a Fast switch says Fast off unless chosen (withImplicitFastModeDefault). */
const persisted = (selection: Selection, m: ServerProviderModel | undefined): Selection => {
  const options = withImplicitFastModeDefault(descriptorsOf(m), selection.options);
  return options ? { ...selection, options: [...options] } : selection;
};
/** The effort control's label: v1 buildTraitsTriggerDisplay ("High", "Low Fast", "Normal"). */
const triggerLabel = (selection: Selection, m: ServerProviderModel | undefined): string =>
  composerTraitsLabel(descriptorsWithSelection(descriptorsOf(m), persisted(selection, m).options));
/** v1 getTraitsSectionVisibility hasAnyControls: a select (effort, tier, ...), a Fast switch or a Thinking switch. */
const hasTraits = (m: ServerProviderModel | undefined): boolean =>
  descriptorsOf(m).some((d) => d.type === "select" || d.id === "fastMode" || d.id === "thinking");
const needsYou = (e: ServerProviderEntry | undefined) => {
  const need = e ? providerState(e).need : "none";
  return need === "sign-in" || need === "install" || need === "repair" ? need : null;
};

/** v1 ProviderInstanceIcon statusDot: 8px, top-left, ringed in the surface colour behind it; red as Needs repair (#D83A3A). */
function StatusDot({ ring }: { ring: string }) {
  return <span data-status-dot="" aria-hidden="true" style={{ backgroundColor: "#D83A3A", borderRadius: 99, boxShadow: `${ring} 0px 0px 0px 2px`, height: 8, left: -2, position: "absolute", top: -2, width: 8 }} />;
}

type Layer = "effort" | "model";

export function ModelChip({ selection, onChange, label, disabled, error, applying, locked = null, variant = "composer" }: {
  selection: Selection;
  /** A model change is waiting for the host: sending waits too, so the chip says why (review 17). */
  applying?: boolean;
  onChange: ((selection: Selection) => void) | null;
  /** Whose model it is, for the triggers' accessible names ("Reviewer", "Thread"). */
  label: string;
  disabled?: boolean;
  error?: string | null;
  /** A started thread's provider lock (v1 lockedProvider, providers/lock.ts): only that provider's models are offered. */
  locked?: ProviderLock | null;
  /** composer: compact controls that open upward; field: the bot settings fields that open below. */
  variant?: "composer" | "field";
}) {
  const entries = useProviderEntries() ?? [];
  const [layer, setLayer] = useState<Layer | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!layer) return;
    const close = (e: MouseEvent) => { if (!ref.current?.contains(e.target as Node)) setLayer(null); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") setLayer(null); };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", esc);
    return () => { document.removeEventListener("mousedown", close); document.removeEventListener("keydown", esc); };
  }, [layer]);
  const entry = entries.find((e) => e.instanceId === selection.instanceId);
  const model = entry?.probe.models.find((m) => m.slug === selection.model);
  const short = model ? resolveModelShortName(model, entry?.driver) ?? model.name : selection.model;
  const traits = hasTraits(model);
  const effort = triggerLabel(selection, model);
  const off = disabled === true || onChange === null;
  const driver = entry?.driver ?? (selection.instanceId.split("-")[0] ?? "codex");
  const composer = variant === "composer";
  const modelBg = composer ? (layer === "model" ? "#E8E8E8" : "#F3F3F3") : "#FFFFFF";
  const logo = (
    <span style={{ display: "flex", flexShrink: 0, height: 16, position: "relative", width: 16 }}>
      <Logo icon={entry ? iconOf(entry) : { driver }} />
      {needsYou(entry) ? <StatusDot ring={modelBg} /> : null}
    </span>
  );
  const toggle = (l: Layer) => setLayer((cur) => (cur === l ? null : l));
  const place = composer ? { bottom: 36, right: 0 } : { top: 36, left: 0 };
  const fieldStyle = { alignItems: "center", borderRadius: 8, boxShadow: "#DFDFDF 0px 0px 0px 1px inset", display: "flex", gap: 6, height: 30, paddingInline: 10 } as const;
  // v1 keeps the trigger on one line and truncates the name (ProviderModelPicker.tsx:284 "min-w-0 shrink
  // whitespace-nowrap", label :340 "min-w-0 flex-1 overflow-hidden truncate" @916b5ccc1b2): every box from the chip to
  // the label may shrink below its content, and the name ellipsizes instead of wrapping at its hyphens (gap G10). The
  // chip's own box only shrinks: nowrap stays on the trigger, since the popovers inside the chip wrap their text.
  const shrinkBox = { minWidth: 0, flexShrink: 1, whiteSpace: "nowrap" } as const;
  const nameStyle = { ...text(13, INK, 500), minWidth: 0, flex: "1 1 auto", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" } as const;
  return (
    <div ref={ref} data-model-chip="" style={{ position: "relative", display: "flex", alignItems: "center", gap: composer ? 2 : 8, minWidth: 0, flexShrink: 1 }}>
      <button type="button" aria-label={`${label} model: ${selection.model}`} aria-haspopup="dialog" aria-expanded={layer === "model"} disabled={off}
        onClick={() => toggle("model")} style={{ all: "unset", cursor: off ? "default" : "pointer", opacity: off ? 0.6 : 1, display: "flex", ...shrinkBox }}>
        {composer ? (
          <span style={{ alignItems: "center", backgroundColor: modelBg, borderRadius: 8, display: "flex", gap: 6, height: 28, paddingInline: 8, ...shrinkBox }}>
            {logo}<span data-model-chip-label="" title={short} style={nameStyle}>{short}</span>
          </span>
        ) : (
          <span style={{ ...fieldStyle, ...shrinkBox }}>{logo}<span data-model-chip-label="" title={[entry ? title(entry) : selection.instanceId, short].join(" \u00b7 ")} style={nameStyle}>{[entry ? title(entry) : selection.instanceId, short].join(" \u00b7 ")}</span></span>
        )}
      </button>
      {traits ? (
        <button type="button" aria-label={`${label} reasoning: ${effort ?? ""}`} aria-haspopup="dialog" aria-expanded={layer === "effort"} disabled={off}
          onClick={() => toggle("effort")} style={{ all: "unset", cursor: off ? "default" : "pointer", opacity: off ? 0.6 : 1, flexShrink: 0, whiteSpace: "nowrap" }}>
          {composer ? (
            <span style={{ alignItems: "center", borderRadius: 8, display: "flex", height: 28, paddingInline: 8, ...(layer === "effort" ? { backgroundColor: "#EDEDED" } : {}) }}>
              <span style={text(13, MUTED)}>{effort}</span>
            </span>
          ) : (
            <span style={fieldStyle}><span style={text(13, INK, 500)}>{effort}</span></span>
          )}
        </button>
      ) : null}
      {applying ? <span role="status" style={{ ...text(12, FAINT), whiteSpace: "nowrap" }}>Applying model…</span> : null}
      {error ? <span role="alert" title={error} style={{ ...text(12, "#D83A3A"), maxWidth: 224, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{error}</span> : null}
      {layer && onChange ? (
        <div style={{ position: "absolute", zIndex: 30, ...place }}>
          {layer === "effort" ? (
            <EffortLayer model={model} entry={entry} selection={selection} onPick={onChange} onModels={() => setLayer("model")} />
          ) : (
            <ModelPicker entries={entries} selection={selection} width={composer ? 420 : 440} onPick={onChange} onClose={() => setLayer(null)} locked={locked} />
          )}
        </div>
      ) : null}
    </div>
  );
}

const EFFORT_THUMB = 32;
/** v1 effortStopPosition: the dots sit under each thumb stop (edge-aligned thumb). */
const stopPosition = (index: number, count: number) => `calc(${EFFORT_THUMB / 2}px + (100% - ${EFFORT_THUMB}px) * ${effortStepFraction(index, count)})`;

/**
 * The effort layer: v1 ComposerTraitsPicker (components/chat/TraitsPicker.tsx at goat 916b5ccc1b2) with the values of
 * board 2O3S-0 - the step name, the model it applies to (opens the model layer), a base-ui slider over the model's
 * reasoning steps, then the other selects (segmented, v1 ToggleGroup: Codex Service Tier) and the switches last (v1
 * order: Fast Mode at the bottom). Every pick goes out with Fast stated (withImplicitFastModeDefault), as v1 persists it.
 */
function EffortLayer({ model, entry, selection: given, onPick, onModels }: {
  model: ServerProviderModel | undefined; entry: ServerProviderEntry | undefined; selection: Selection; onPick: (s: Selection) => void; onModels: () => void;
}) {
  const selection = persisted(given, model);
  const reasoning = reasoningOf(model);
  const steps = reasoning ? (selectableProviderOptionChoices(reasoning)) : [];
  const current = reasoning ? optionValue(selection, reasoning) : undefined;
  const stepIndex = reasoning ? resolveEffortStepIndex(reasoning, typeof current === "string" ? current : null) : 0;
  const rest = descriptorsOf(model).filter((d) => d !== reasoning);
  const others = [...rest.filter((d) => d.type === "select"), ...rest.filter((d) => d.type === "boolean")];
  const modelName = model ? model.name : selection.model;
  // v1 ComposerTraitsPicker: the step name, or the trigger label when the model has no steps ("Normal", "Fast").
  const heading = reasoning ? steps[stepIndex]?.label ?? modelName : triggerLabel(selection, model);
  return (
    <div role="dialog" aria-label="Reasoning" data-effort-layer="" style={{ backgroundColor: "#FFFFFF", borderRadius: 14, boxShadow: "#ECECEC 0px 0px 0px 1px, #0000001A 0px 12px 32px", boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 12, padding: 12, width: 256 }}>
      <div style={{ alignItems: "center", display: "flex", flexDirection: "column", gap: 2 }}>
        <div aria-live="polite" style={{ fontFamily: FONT, fontSize: 16, fontWeight: 600, lineHeight: "24px", color: INK }}>{heading}</div>
        <button type="button" onClick={onModels} aria-label={`Change model, current ${modelName}${entry ? ` (${title(entry)})` : ""}`}
          style={{ all: "unset", alignItems: "center", borderRadius: 4, cursor: "pointer", display: "flex", gap: 2, maxWidth: "100%", paddingInline: 4 }}>
          <span style={{ ...text(14, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>{modelName}</span>
          <AltArrowRightIcon size={14} color={MUTED} />
        </button>
      </div>
      {reasoning && steps.length > 1 ? (
        <SliderPrimitive.Root value={stepIndex} min={0} max={steps.length - 1} step={1} thumbAlignment="edge"
          onValueChange={(value) => { const option = steps[value as number]; if (option && value !== stepIndex) onPick(withOption(selection, reasoning.id, option.id)); }}
          style={{ width: "100%" }}>
          <SliderPrimitive.Control style={{ alignItems: "center", cursor: "pointer", display: "flex", height: 32, position: "relative", touchAction: "none", userSelect: "none", width: "100%" }}>
            <SliderPrimitive.Track style={{ backgroundColor: "#0D0D0D14", borderRadius: 99, height: 32, overflow: "hidden", position: "relative", width: "100%" }}>
              <span aria-hidden="true" style={{ backgroundColor: INK, borderRadius: 99, bottom: 0, left: 0, position: "absolute", top: 0,
                width: `calc(${EFFORT_THUMB}px + (100% - ${EFFORT_THUMB}px) * ${effortStepFraction(stepIndex, steps.length)})` }} />
              {steps.map((option, index) => (
                <span key={option.id} aria-hidden="true" style={{ backgroundColor: index < stepIndex ? "#FFFFFFB3" : "#5D5D5D80", borderRadius: 99, height: 4, left: stopPosition(index, steps.length),
                  position: "absolute", top: "50%", transform: "translate(-50%, -50%)", width: 4 }} />
              ))}
              <SliderPrimitive.Thumb getAriaLabel={() => reasoning.label} getAriaValueText={(_f, value) => steps[value]?.label ?? ""}
                style={{ backgroundColor: "#FFFFFF", borderRadius: 99, boxShadow: "#0000001A 0px 4px 6px -1px, #0000001A 0px 2px 4px -2px, #00000014 0px 0px 0px 1px", height: EFFORT_THUMB, width: EFFORT_THUMB }} />
            </SliderPrimitive.Track>
          </SliderPrimitive.Control>
        </SliderPrimitive.Root>
      ) : null}
      {others.map((d) => d.type === "select" ? (
        <div key={d.id} style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <span style={text(12, MUTED, 500)}>{d.label}</span>
          <div role="group" aria-label={d.label} style={{ backgroundColor: "#ECECEC66", borderRadius: 8, display: "flex", gap: 2, padding: 2 }}>
            {selectableProviderOptionChoices(d).map((o) => {
              const on = o.id === optionValue(selection, d);
              return (
                <button key={o.id} type="button" aria-pressed={on} title={o.description} onClick={() => onPick(withOption(selection, d.id, o.id))}
                  style={{ all: "unset", alignItems: "center", borderRadius: 6, cursor: "pointer", display: "flex", flex: "1 1 0%", height: 24, justifyContent: "center",
                    ...(on ? { backgroundColor: "#FFFFFF", boxShadow: "#0000001A 0px 1px 2px" } : {}) }}>
                  <span style={text(12, on ? INK : MUTED, 500)}>{o.label}</span>
                </button>
              );
            })}
          </div>
        </div>
      ) : (
        <label key={d.id} style={{ alignItems: "center", cursor: "pointer", display: "flex", gap: 12, justifyContent: "space-between" }}>
          <span style={text(12, MUTED, 500)}>{d.label}</span>
          <TraitSwitch on={optionValue(selection, d) === true} label={d.label} onChange={(on) => onPick(withOption(selection, d.id, on))} />
        </label>
      ))}
    </div>
  );
}

export function ModelPicker({ entries, selection, width, onPick, onClose, locked = null }: {
  entries: ServerProviderEntry[]; selection: Selection; width: number; onPick: (s: Selection) => void; onClose: () => void; locked?: ProviderLock | null;
}) {
  const favorites = useFavorites();
  // A started thread's lock (v1 ModelPickerContent.tsx:542-568): providers it rules out go last, disabled, with v1's reason.
  const providers = useMemo(() => {
    const added = addedProviders(entries, []).filter((e) => e.enabled);
    return [...added.filter((e) => matchesProviderLock(e, locked)), ...added.filter((e) => !matchesProviderLock(e, locked))];
  }, [entries, locked]);
  const [tab, setTab] = useState<string>(providers.some((p) => p.instanceId === selection.instanceId && matchesProviderLock(p, locked)) ? selection.instanceId : "favorites");
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const tabEntry = providers.find((p) => p.instanceId === tab);
  const tabNeed = !q && tabEntry ? needsYou(tabEntry) : null;
  const rows: Array<{ entry: ServerProviderEntry; model: ServerProviderModel }> = [];
  for (const p of providers) {
    if (!matchesProviderLock(p, locked)) continue;
    if (!q && tab !== "favorites" && p.instanceId !== tab) continue;
    for (const m of p.probe.models) {
      if (tab === "favorites" && !q && !favorites.includes(favoriteKey(p.instanceId, m.slug))) continue;
      if (q && !`${m.name} ${m.slug} ${title(p)}`.toLowerCase().includes(q)) continue;
      rows.push({ entry: p, model: m });
    }
  }
  const header = q ? "Results" : tab === "favorites" || !tabEntry ? "Favorites" : title(tabEntry);
  const pick = (entry: ServerProviderEntry, model: ServerProviderModel) => {
    const keep = entry.instanceId === selection.instanceId && model.slug === selection.model ? selection.options : undefined;
    // A model with a Fast switch goes out with Fast stated, as the chip shows it (v1 withImplicitFastModeDefault).
    onPick(persisted({ instanceId: entry.instanceId, model: model.slug, ...(keep ? { options: keep } : {}) }, model));
    onClose();
  };
  return (
    <div role="dialog" aria-label="Choose a model" style={{ backgroundColor: "#FFFFFF", borderRadius: 14, boxShadow: "#ECECEC 0px 0px 0px 1px, #0000001A 0px 12px 32px", display: "flex", overflow: "clip", width }}>
      <div role="group" aria-label="Providers" style={{ alignItems: "center", borderRight: `1px solid ${LINE}`, display: "flex", flexDirection: "column", flexShrink: 0, gap: 4, paddingBlock: 8, width: 48 }}>
        <RailButton label="Favorites" active={tab === "favorites"} onClick={() => setTab("favorites")}><Star filled /></RailButton>
        <div style={{ backgroundColor: "#ECECEC", flexShrink: 0, height: 1, marginBlock: 2, width: 18 }} />
        {providers.map((p) => (
          // v1 ModelPickerSidebar.tsx:149-155: an unavailable provider says why first, then a locked-out one gives the lock's reason.
          <RailButton key={p.instanceId} label={needsYou(p) ? `${title(p)} (needs you)` : matchesProviderLock(p, locked) ? title(p) : lockedProviderReason(p)}
            active={tab === p.instanceId} onClick={() => setTab(p.instanceId)} needs={needsYou(p) !== null} lockedOut={!matchesProviderLock(p, locked)}
            description={needsYou(p) && !matchesProviderLock(p, locked) ? lockedProviderReason(p) : undefined}>
            <Logo icon={iconOf(p)} />
          </RailButton>
        ))}
        <div style={{ flex: "1 1 0%" }} />
        <RailButton label="Add a provider" active={false} onClick={() => { onClose(); openProviders({ view: "add" }); }}>
          <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14" fill="none" stroke={MUTED} strokeWidth="2" strokeLinecap="round" /></svg>
        </RailButton>
      </div>
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", padding: 8, minWidth: 0 }}>
        {tabNeed && tabEntry ? (
          <NeedsYouPanel entry={tabEntry} need={tabNeed} onDone={onClose} />
        ) : (
          <>
            <label style={{ alignItems: "center", backgroundColor: "#F3F3F3", borderRadius: 8, display: "flex", flexShrink: 0, gap: 8, height: 32, marginBottom: 6, paddingInline: 10 }}>
              <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2" strokeLinecap="round" /></svg>
              <input autoFocus aria-label="Search models" placeholder="Search models" value={query} onChange={(e) => setQuery(e.target.value)} style={{ all: "unset", flex: 1, minWidth: 0, ...text(13) }} />
            </label>
            <div style={{ paddingBottom: 2, paddingInline: 10, paddingTop: 6 }}>
              <div style={{ ...text(11, FAINT, 600), letterSpacing: "0.02em", textTransform: "uppercase" }}>{header}</div>
            </div>
          </>
        )}
        <div role="list" aria-label="Models" style={{ display: "flex", flexDirection: "column", maxHeight: 256, overflow: "auto" }}>
          {rows.map(({ entry, model }) => {
            const selected = entry.instanceId === selection.instanceId && model.slug === selection.model;
            const fav = favorites.includes(favoriteKey(entry.instanceId, model.slug));
            const blocked = needsYou(entry) !== null;
            return (
              <div key={`${entry.instanceId}/${model.slug}`} role="listitem"
                style={{ alignItems: "center", borderRadius: 8, display: "flex", flexShrink: 0, gap: 10, height: 32, paddingInline: 10, ...(selected ? { backgroundColor: "#F3F3F3" } : {}), opacity: blocked ? 0.5 : 1 }}>
                <button type="button" aria-pressed={selected} disabled={blocked} onClick={() => pick(entry, model)} title={blocked ? `${title(entry)} needs you first.` : undefined}
                  style={{ all: "unset", flex: "1 1 0%", minWidth: 0, cursor: blocked ? "default" : "pointer", ...text(13, INK, selected ? 500 : undefined), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {model.name}{q || tab === "favorites" ? <span style={{ color: FAINT }}> · {title(entry)}</span> : null}
                </button>
                <button type="button" aria-label={fav ? `Remove ${model.name} from favorites` : `Add ${model.name} to favorites`} aria-pressed={fav}
                  onClick={() => toggleFavorite(favoriteKey(entry.instanceId, model.slug))} style={{ all: "unset", cursor: "pointer", display: "flex", width: 14 }}>
                  <Star filled={fav} />
                </button>
                <span style={{ display: "flex", width: 14 }}>{selected ? <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 6 9 17l-5-5" fill="none" stroke={INK} strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" /></svg> : null}</span>
              </div>
            );
          })}
          {rows.length === 0 && !tabNeed ? <div style={{ ...text(12, FAINT), padding: "8px 10px" }}>{tab === "favorites" && !q ? "Star a model to keep it here." : q ? "No model matches." : "This provider has not reported its models yet."}</div> : null}
        </div>
      </div>
    </div>
  );
}

/**
 * A provider that needs you, in place of its list (board 2O3S-0 state 4): what is missing (v1 getProviderStatusMessage
 * semantics) and the next step. Sign in / Install / Repair starts it on the host and opens Settings > Providers on the
 * provider, where the flow continues (board 1Q0P-2); its models stay below, dimmed and not pickable.
 */
function NeedsYouPanel({ entry, need, onDone }: { entry: ServerProviderEntry; need: "sign-in" | "install" | "repair"; onDone: () => void }) {
  const call = useProviderCall();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const name = titleParts(entry).name;
  const heading = need === "sign-in" ? `${name} needs sign-in` : need === "install" ? `${name} isn\u2019t installed` : `${name} needs repair`;
  const body = need === "sign-in" ? "Not signed in on this Mac. Sign in once and these models show up here."
    : need === "install" ? "Not installed on this Mac. Install it once and these models show up here."
    : `${entry.probe.message ?? "It can\u2019t start on this Mac."} Repair it once and these models show up here.`;
  const action = need === "sign-in" ? "Sign in" : need === "install" ? "Install" : "Reinstall";
  const can = need === "sign-in" ? entry.setup?.canAuthenticate !== false : entry.setup?.canInstall === true;
  const go = async () => {
    setBusy(true); setFailure(null);
    try {
      if (need === "sign-in") await call("providerAuth.start", { instanceId: entry.instanceId });
      else await call("providerInstall.start", { instanceId: entry.instanceId });
      onDone();
      openProviders({ instanceId: entry.instanceId });
    } catch (e) {
      setFailure(e instanceof Error ? e.message : String(e));
    } finally { setBusy(false); }
  };
  return (
    <>
      <div data-needs-you={entry.instanceId} style={{ display: "flex", flexDirection: "column", gap: 4, paddingBottom: 12, paddingInline: 10, paddingTop: 10 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
          <Logo icon={iconOf(entry)} />
          <span style={text(14, INK, 600)}>{heading}</span>
        </div>
        <div style={text(12, MUTED)}>{body}</div>
        <div style={{ display: "flex", gap: 6, marginTop: 8 }}>
          {can ? (
            <button type="button" disabled={busy} onClick={() => void go()}
              style={{ all: "unset", alignItems: "center", backgroundColor: INK, borderRadius: 8, cursor: busy ? "default" : "pointer", display: "flex", height: 28, paddingInline: 12, opacity: busy ? 0.6 : 1 }}>
              <span style={text(12, "#FFFFFF", 600)}>{action}</span>
            </button>
          ) : null}
          <button type="button" onClick={() => { onDone(); openProviders({ instanceId: entry.instanceId }); }}
            style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: "#DFDFDF 0px 0px 0px 1px inset", cursor: "pointer", display: "flex", height: 28, paddingInline: 12 }}>
            <span style={text(12, INK, 500)}>Open Providers</span>
          </button>
        </div>
        {failure ? <div role="alert" style={text(12, "#D83A3A")}>{failure}</div> : null}
      </div>
      <div style={{ backgroundColor: LINE, flexShrink: 0, height: 1, marginBottom: 4, marginInline: 10, marginTop: 2 }} />
    </>
  );
}

function Star({ filled }: { filled: boolean }) {
  return (
    <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden="true">
      <path d="m12 2 3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" fill={filled ? INK : "none"} stroke={filled ? INK : "#BDBDBD"} strokeWidth="1.6" strokeLinejoin="round" />
    </svg>
  );
}

/**
 * A rail button. A provider that needs you: icon dimmed (0.45), red status dot at full opacity (board 2O3S-0). A provider
 * a started thread's lock rules out: disabled at half opacity (v1 ModelPickerSidebar.tsx:139-160).
 */
function RailButton({ children, label, active, needs, lockedOut = false, description, onClick }: { children: ReactNode; label: string; active: boolean; needs?: boolean; lockedOut?: boolean; description?: string | undefined; onClick: () => void }) {
  const bg = active ? "#EDEDED" : "#FFFFFF";
  const off = lockedOut;
  return (
    <button type="button" aria-pressed={active} aria-label={label} title={description ? `${label}. ${description}` : label} aria-description={description} aria-disabled={off || undefined} data-locked-out={off ? "" : undefined}
      onClick={off ? undefined : onClick}
      style={{ all: "unset", alignItems: "center", borderRadius: 8, display: "flex", flexShrink: 0, height: 32, justifyContent: "center", width: 32, cursor: off ? "not-allowed" : "pointer", ...(off ? { opacity: 0.5 } : {}), ...(active ? { backgroundColor: bg } : {}) }}>
      <span style={{ display: "flex", height: 16, position: "relative", width: 16 }}>
        <span style={{ display: "flex", ...(needs ? { opacity: 0.45 } : {}) }}>{children}</span>
        {needs ? <StatusDot ring={bg} /> : null}
      </span>
    </button>
  );
}

/**
 * v1 ui/switch.tsx size "sm" at the desktop breakpoint (--thumb-size 14px): 26 x 16 track with 2px padding, a 12px
 * thumb that moves 10px when on, ink (--primary) on, #DFDFDF (--input) off. TraitsPicker uses it for Fast Mode.
 */
function TraitSwitch({ on, label, onChange }: { on: boolean; label: string; onChange: (on: boolean) => void }) {
  return (
    <button type="button" role="switch" aria-checked={on} aria-label={label} onClick={() => onChange(!on)}
      style={{ all: "unset", alignItems: "center", backgroundColor: on ? INK : "#DFDFDF", borderRadius: 99, boxSizing: "border-box", cursor: "pointer",
        display: "inline-flex", flexShrink: 0, height: 16, padding: 2, transition: "background-color 200ms", width: 26 }}>
      <span aria-hidden="true" style={{ backgroundColor: "#FFFFFF", borderRadius: 99, boxShadow: "#0000000D 0px 1px 2px", display: "block", height: 12,
        transform: on ? "translateX(10px)" : "none", transition: "transform 150ms", width: 12 }} />
    </button>
  );
}

/**
 * The selection as it goes out (start_thread, change_thread): a model with a Fast switch states Fast, so what the host
 * stores matches what the chip shows (v1 withImplicitFastModeDefault). Unknown models pass through unchanged.
 */
export function selectionToSend(selection: Selection, entries: ReadonlyArray<ServerProviderEntry>): Selection {
  const model = entries.find((e) => e.instanceId === selection.instanceId)?.probe.models.find((m) => m.slug === selection.model);
  return persisted(selection, model);
}

/**
 * What a new thread or bot runs until the person picks: the Codex instance's catalog default (v1: the provider's
 * default model, ProviderModelPicker / composer draft defaults), else its first model; without Codex the first enabled
 * provider that reports models. While the provider list has not arrived (null) the built-in default stands in; once it
 * has arrived and no enabled provider reports a model, there is nothing to run: null, and callers refuse to create
 * (noModelReason). Before this, new threads always started on gpt-6.1-sol, which some accounts' Codex catalogs do not
 * list, so their composer found no model and showed neither the short name nor the effort control.
 */
export function defaultSelection(entries: ReadonlyArray<ServerProviderEntry> | null | undefined): Selection | null {
  if (entries == null) return DEFAULT_SELECTION;
  const usable = entries.filter((e) => e.enabled && e.probe.models.length > 0);
  const entry = usable.find((e) => e.instanceId === "codex") ?? usable.find((e) => e.driver === "codex") ?? usable[0];
  if (!entry) return null;
  const model = entry.probe.models.find((m) => m.isDefault) ?? entry.probe.models[0]!;
  return { instanceId: entry.instanceId, model: model.slug };
}

/** Why a new thread or bot cannot start when defaultSelection found nothing to run. */
export const noModelReason = "No provider has a model to run. Turn one on or add one in Settings > Providers.";

/** Why a new thread or bot cannot start yet while the provider list has not arrived (connected host with a list). */
export const modelsLoadingReason = "Models are still loading. Try again in a moment.";

/**
 * Whether a new thread or bot may start on this selection, checked when it is sent (round-2 review of gap G14). A pick
 * or a project's default model must still be listed by an enabled provider (a provider may have been turned off or its
 * catalog changed since the pick); with no selection there is nothing to run (noModelReason). While the provider list
 * has not arrived the built-in default is only a placeholder, so nothing starts (modelsLoadingReason); a host that
 * refused the provider list (no providers module) has no list to check against, and the host decides.
 */
export function startableSelection(selection: Selection | null, entries: ReadonlyArray<ServerProviderEntry> | null,
  providersRefused: string | null): { ok: true; selection: Selection } | { ok: false; reason: string } {
  if (entries === null) return providersRefused !== null && selection ? { ok: true, selection } : { ok: false, reason: modelsLoadingReason };
  if (!selection) return { ok: false, reason: noModelReason };
  const entry = entries.find((e) => e.instanceId === selection.instanceId);
  if (!entry || !entry.enabled || !entry.probe.models.some((m) => m.slug === selection.model)) {
    return { ok: false, reason: `${selection.model} is not available${entry ? ` from ${title(entry)}` : ""} any more. Pick another model.` };
  }
  return { ok: true, selection };
}
