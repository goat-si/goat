import { localizeHostError } from "../i18n/hostErrors";
import { HostErrorText } from "../i18n/HostErrorText";
// The composer's model picker v2 (Jun 2026-11-30, docs/DECISIONS.md;
// boards 1QM8-2, 2O3S-0, 1QYE-2): one control ("<model> · <effort>", a bolt when the speed is not Standard) opens one
// panel - v1's provider rail (favourites, the providers you added with red status dots, + to add one), search and the
// model list, a vertical effort slider on the right that follows the selected model, a speed row with exactly the
// tiers the model offers, and a row for each other option the model reports (v1 traits: selects, switches). A provider that needs you offers its sign-in in place of its list (principle 8: pickers pick;
// the flow continues in Settings > Providers). The choice applies from the thread's next turn through change_thread
// (docs/part2/provider-wire.md); a composer without a thread yet keeps it for start_thread.
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { Slider as SliderPrimitive } from "@base-ui/react/slider";
import { useClient } from "../host/HostProvider.tsx";
import { commandKeepingUncertainKey } from "../host/uncertainWrites.ts";
import { resolveModelShortName } from "@goat2/client/model-short-name";
import { effortStepFraction, findReasoningDescriptor, modelSelectionsEqual, resolveEffortStepIndex, selectableProviderOptionChoices, withImplicitFastModeDefault } from "./modelTraits.ts";
import { useProviderCall, useProviderEntries } from "./context.tsx";
import { favoriteKey, toggleFavorite, useFavorites } from "./favorites.ts";
import { openProviders } from "./navigation.ts";
import { DOT_COLOR, addedProviders, providerState, title, titleParts, iconOf } from "./view.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import { findCatalogModel, type Selection } from "./defaultSelection.ts";
import { FAINT, FONT, INK, LINE, Logo, MUTED, text } from "./ui.tsx";
import { lockedProviderReason, matchesProviderLock, shouldDeferProviderSwitch, type ProviderLock } from "./lock.ts";
import { useWebT, webT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { AnchoredPopup } from "../popup/AnchoredPopup.tsx";
import { useProviderOrder } from "./providerOrder.ts";
import { ComposerExtraOptions, ModelCapabilityPills, ProviderLoginBadge } from "./ModelCatalogBadges.tsx";
import { NoProvidersPanel } from "./ModelPickerNoProviders.tsx";
import { PersistenceToggle, type PersistenceChoice } from "./PersistenceToggle.tsx";
import { HintTooltip } from "../HintTooltip.tsx";

// The selection type, the default pick and the start check live in defaultSelection.ts; re-exported for callers.
export { DEFAULT_SELECTION, defaultSelection, modelsLoadingReason, noModelReason, startableSelection, type Selection } from "./defaultSelection.ts";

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

/**
 * Queued model change helper shared by thread and bot pickers. Changes go out one at a time in order. The latest pick
 * shows until every queued change has its answer and the card/profile reports it, so a second pick builds on the first
 * and a quick A -> B -> A never shows B while A is still queued.
 */
function useQueuedModelChange(
  queueKey: string | null,
  current: Selection | undefined,
  send: ((selection: Selection) => Promise<{ readonly ok: boolean; readonly applied?: Selection | undefined; readonly error?: { readonly message?: string } }>) | null,
) {
  // The pick and its error belong to one queue. Another queueKey starts a new epoch during render, so the new queue shows
  // neither, and an answer that arrives for an earlier epoch (even after switching back to the same key) is dropped.
  const [queued, setQueued] = useState<{ readonly key: string | null; readonly epoch: number; readonly pending: Selection | null; readonly error: string | null }>(
    () => ({ key: queueKey, epoch: 0, pending: null, error: null }),
  );
  const fresh = queued.key === queueKey ? queued : { key: queueKey, epoch: queued.epoch + 1, pending: null, error: null };
  if (fresh !== queued) setQueued(fresh);
  const { epoch, pending, error } = fresh;
  const latest = useRef(0);
  const change = queueKey === null || send === null ? null : (selection: Selection) => {
    setQueued((s) => (s.epoch === epoch ? { ...s, pending: selection, error: null } : s));
    const mine = ++latest.current;
    const settle = (patch: { readonly pending?: Selection; readonly error: string | null } | { readonly pending: null; readonly error: string }) =>
      setQueued((s) => (s.epoch === epoch && mine === latest.current ? { ...s, ...patch } : s));
    const next = (inflight.get(queueKey) ?? Promise.resolve(true)).then(async (tookSoFar) => {
      const r = await send(selection);
      if (!r.ok) settle({ pending: null, error: r.error?.message ?? webT("modelChip.error.changeFailed") });
      else settle(r.applied ? { pending: r.applied, error: null } : { error: null });
      return tookSoFar && r.ok;
    });
    inflight.set(queueKey, next);
    notifyInflight();
    void next.finally(() => { if (inflight.get(queueKey) === next) inflight.delete(queueKey); notifyInflight(); });
  };
  // True while this thread's model change waits for the host: the composers hold the message, the chip says so.
  const applying = useModelChangePending(queueKey);
  // The queued pick matches the card and nothing is still in flight: drop it during render (the pending hook above
  // re-renders when inflight changes). Same committed state as the effect that used to clear it after paint.
  if (pending && current && modelSelectionsEqual(pending, current) && !(queueKey && inflight.has(queueKey))) setQueued((s) => (s.epoch === epoch ? { ...s, pending: null } : s));
  return { change, error, selection: pending ?? current ?? null, applying };
}

/** change_thread on a thread (null when none); on another machine a lost answer is retried with the same key. */
export function useThreadModelChange(threadId: string | null, current?: Selection, machine?: { readonly nodeId: string; readonly name: string }) {
  const client = useClient();
  return useQueuedModelChange(
    threadId,
    current,
    threadId === null ? null : (selection) => commandKeepingUncertainKey(client, {
      type: "change_thread",
      threadId, ...(machine ? { machine } : {}),
      modelSelection: {
        instanceId: selection.instanceId,
        model: selection.model,
        ...(selection.options?.length ? { options: selection.options } : {}),
      },
    }, machine !== undefined),
  );
}

/**
 * update_bot on a bot (null when none), sharing the thread inflight queue keyed by threadId so composers hold sends while a
 * cross-provider change is in flight. A bot on another machine (a synced Hub bot) names it: the host forwards update_bot
 * there (host_status.remoteBots) and answers with the bot that machine saved; afterRemoteSave then re-reads what shows it.
 */
export function useBotModelChange(botId: string | null, threadId: string | null, current?: Selection, machine?: { readonly nodeId: string; readonly name: string } | null, afterRemoteSave?: () => void) {
  const client = useClient();
  const queueKey = threadId ?? (botId ? `bot:${botId}` : null);
  return useQueuedModelChange(
    queueKey,
    current,
    botId === null ? null : async (selection) => {
      const r = await client.command({
        type: "update_bot", botId, ...(machine ? { machine } : {}),
        defaultModelSelection: { instanceId: selection.instanceId, model: selection.model, ...(selection.options?.length ? { options: selection.options } : {}) },
      });
      if (r.ok && machine) afterRemoteSave?.();
      return { ...r, applied: r.ok ? r.value?.bot?.defaultModelSelection : undefined };
    },
  );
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
type Speed = { id: string; choices: Array<{ key: string; label: string; value: string | boolean; description?: string | undefined }> };
/**
 * The speed tiers a model offers (picker v2, owner 2026-11-30): Codex's service tier select exactly as the host reports it
 * (Standard first, then the catalog's tiers: Fast, Ultrafast where listed), or v1's Fast switch as Standard | Fast; null
 * when it offers none.
 */
function speedOf(m: ServerProviderModel | undefined): Speed | null {
  const ds = descriptorsOf(m);
  const tier = ds.find((d): d is SelectDescriptor => d.type === "select" && d.id === "serviceTier");
  if (tier) {
    const choices = selectableProviderOptionChoices(tier);
    if (choices.length > 1) return { id: tier.id, choices: choices.map((o) => ({ key: o.id, label: o.label, value: o.id, description: o.description })) };
  }
  if (ds.some((d) => d.type === "boolean" && d.id === "fastMode")) {
    return { id: "fastMode", choices: [{ key: "standard", label: webT("modelChip.effort.standard"), value: false }, { key: "fast", label: webT("modelChip.effort.fast"), value: true }] };
  }
  return null;
}
/** The chosen speed tier's index (0 = Standard), read from the selection as v1 persists it. */
function speedIndex(selection: Selection, m: ServerProviderModel | undefined, speed: Speed): number {
  const d = descriptorsOf(m).find((x) => x.id === speed.id);
  const v = d ? optionValue(persisted(selection, m), d) : undefined;
  return Math.max(0, speed.choices.findIndex((c) => c.value === v));
}
/** The reasoning step's name for the chip ("High"), or null when the model has no steps. */
function effortLabel(selection: Selection, m: ServerProviderModel | undefined): string | null {
  const reasoning = reasoningOf(m);
  if (!reasoning) return null;
  const v = optionValue(selection, reasoning);
  return selectableProviderOptionChoices(reasoning)[resolveEffortStepIndex(reasoning, typeof v === "string" ? v : null)]?.label ?? null;
}
const needsYou = (e: ServerProviderEntry | undefined) => {
  const need = e ? providerState(e).need : "none";
  return need === "sign-in" || need === "install" || need === "repair" ? need : null;
};

type NeedsYou = NonNullable<ReturnType<typeof needsYou>>;

/** v1 ProviderInstanceIcon statusDot: 8px, top-left, ringed in the surface colour behind it. The Providers screen's
 * colours: red for Needs repair, blue for a setup step (sign in, install; issue 4258). */
function StatusDot({ ring, need }: { ring: string; need: NeedsYou }) {
  return <span data-status-dot={need} aria-hidden="true" style={{ backgroundColor: DOT_COLOR[need === "repair" ? "red" : "blue"], borderRadius: 99, boxShadow: `${ring} 0px 0px 0px 2px`, height: 8, left: -2, position: "absolute", top: -2, width: 8 }} />;
}

/** Speed glyphs (proposal image): a bolt for Fast, a bolt with speed lines for Ultrafast. */
function Bolt({ ultra = false, size = 10, color = "currentColor" }: { ultra?: boolean; size?: number; color?: string }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M13.5 2 4.5 13.5h6.5L9.5 22l9-11.5H12L13.5 2z" fill={color} />
      {ultra ? <path d="M2 8h4M1 12h3M2 16h3" stroke={color} strokeWidth="1.8" strokeLinecap="round" /> : null}
    </svg>
  );
}

const EMPTY_SELECTION: Selection = { instanceId: "", model: "" };

export function ModelChip({ selection: selected, onChange, onSwitchNow = null, label, disabled, error, applying, handoffReady = false, switchingStopsTurn = false, scopeKey = null, locked = null, variant = "composer", popupAlign, openRequestNonce, entriesOverride, lockedReason = null, persistence }: {
  persistence?: PersistenceChoice | undefined;
  entriesOverride?: ServerProviderEntry[] | null; /** Why the chip cannot change the model (a thread on another machine), shown on the chip. */ lockedReason?: string | null;
  selection: Selection | null;
  /** A model change is waiting for the host: sending waits too, so the chip says why. */
  applying?: boolean;
  /** True when a cross-provider switch is staged on an idle thread and context will carry over on the next message. */
  handoffReady?: boolean;
  /** True while a turn is active: cross-provider selections defer until the next turn unless explicitly applied via "Switch now". */
  switchingStopsTurn?: boolean;
  onChange: ((selection: Selection) => void) | null;
  /** Explicit immediate switch handler invoked only by the "Switch now" control (defaults to onChange). */
  onSwitchNow?: ((selection: Selection) => void) | null;
  /** Optional thread or bot scope identifier so switching targets discards any stale deferred selection. */
  scopeKey?: string | null;
  /** Whose model it is, for the trigger's accessible name ("Reviewer", "Thread"). */
  label: string;
  disabled?: boolean;
  error?: string | null;
  /** A started thread's provider lock (providers/lock.ts): only matching or handoff-eligible providers are offered. */
  locked?: ProviderLock | null;
  /** The compact composer chip prefers above, the settings field prefers below. */
  variant?: "composer" | "field";
  /** Horizontal alignment of the popup panel relative to the trigger (defaults to "end" for composer, "start" for field). */
  popupAlign?: "start" | "end";
  /** Incrementing nonce that imperatively opens the model picker (e.g. composer `/model` slash command). */
  openRequestNonce?: number;
}) {
  const t = useWebT();
  const selection = selected ?? EMPTY_SELECTION;
  const localEntries = useProviderEntries();
  const listed = entriesOverride === undefined ? localEntries : entriesOverride;
  const entries = listed ?? [];
  const [open, setOpen] = useState(false);
  const [effortOpen, setEffortOpen] = useState(false);
  const [effortHovered, setEffortHovered] = useState(false);
  const effortRef = useRef<HTMLButtonElement>(null);
  const [focusEffortSlider] = useState(() => (input: HTMLInputElement | null) => {
    if (input) queueMicrotask(() => {
      if (input.isConnected && document.activeElement === effortRef.current) input.focus();
    });
  });
  const effortPopupRef = useRef<HTMLDivElement>(null);
  const restoreEffortFocus = useRef(false);
  const [deferredSelection, setDeferredSelection] = useState<Selection | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const popupRef = useRef<HTMLDivElement | null>(null);
  const off = disabled === true || onChange === null;
  const prevScopeKeyRef = useRef(scopeKey);
  const prevTurnActiveRef = useRef(switchingStopsTurn);
  useEffect(() => {
    if (scopeKey !== prevScopeKeyRef.current) {
      prevScopeKeyRef.current = scopeKey;
      prevTurnActiveRef.current = switchingStopsTurn;
      setDeferredSelection(null);
      return;
    }
    const wasActive = prevTurnActiveRef.current;
    prevTurnActiveRef.current = switchingStopsTurn;
    if (wasActive && !switchingStopsTurn && deferredSelection && onChange && !disabled) {
      const next = deferredSelection;
      setDeferredSelection(null);
      onChange(next);
    }
  }, [scopeKey, switchingStopsTurn, deferredSelection, onChange, disabled]);
  // A deferred provider switch is dropped once the chip turns off or the selection already shows that provider.
  if (deferredSelection && (off || selection.instanceId === deferredSelection.instanceId)) setDeferredSelection(null);
  const handlePick = (next: Selection) => {
    if (off || !onChange) return;
    if (deferredSelection && next.instanceId === selection.instanceId && next.model === selection.model) {
      setDeferredSelection(null);
      if (modelSelectionsEqual(next, selection)) return;
    }
    if (shouldDeferProviderSwitch({ current: selection, next, turnActive: switchingStopsTurn })) {
      setDeferredSelection(next);
      return;
    }
    if (deferredSelection) {
      setDeferredSelection(null);
      if (modelSelectionsEqual(next, selection)) return;
    }
    onChange(next);
  };
  const handleSwitchNow = () => {
    if (!deferredSelection || off) return;
    const next = deferredSelection;
    setDeferredSelection(null);
    if (onSwitchNow) onSwitchNow(next);
    else onChange?.(next);
  };
  const handleCancelDeferred = () => {
    setDeferredSelection(null);
  };
  // Each new openRequestNonce (the modelPicker.toggle shortcut) opens the picker once, unless the chip is off then.
  const openNonce = openRequestNonce ?? 0;
  const [seenOpenNonce, setSeenOpenNonce] = useState(openNonce);
  if (openNonce !== seenOpenNonce) {
    setSeenOpenNonce(openNonce);
    if (openNonce > 0 && !off) setOpen(true);
  }
  useEffect(() => {
    if (!applying && restoreEffortFocus.current) {
      restoreEffortFocus.current = false;
      if (document.activeElement === document.body && !off) effortRef.current?.focus();
    }
    if (!open && !effortOpen) return;
    const close = (e: MouseEvent) => { const target = e.target as Node; if (!ref.current?.contains(target) && !popupRef.current?.contains(target) && !effortPopupRef.current?.contains(target)) { setOpen(false); setEffortOpen(false); } };
    const onKey = (e: KeyboardEvent) => {
      if (isImeComposingEvent(e)) return;
      // Escape stack tier 3 (ui-state/escapeStack.ts): the Escape that closes the picker never also stops the turn.
      if (e.key === "Escape") { consumeEscape(e); if (effortOpen) { setEffortOpen(false); if (effortRef.current?.disabled && applying) restoreEffortFocus.current = true; else effortRef.current?.focus(); } else setOpen(false); return; }
      if (effortOpen) return;
      if ((e.key !== "ArrowDown" && e.key !== "ArrowUp") || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      // Search is not auto-focused on open; let ArrowDown/ArrowUp from the trigger (or body) enter the pickable model list.
      const activeEl = document.activeElement;
      if (activeEl !== document.body && !ref.current?.contains(activeEl)) return;
      const buttons = [...(popupRef.current?.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)") ?? [])];
      if (buttons.length === 0) return;
      e.preventDefault();
      const target = e.key === "ArrowDown" ? buttons[0] : buttons[buttons.length - 1];
      target?.focus();
      target?.scrollIntoView({ block: "nearest" });
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", onKey);
    return () => { document.removeEventListener("mousedown", close); document.removeEventListener("keydown", onKey); };
  }, [open, effortOpen, applying, off]);
  const entry = entries.find((e) => e.instanceId === selection.instanceId);
  const model = findCatalogModel(entry?.probe.models, selection.model);
  const short = model ? resolveModelShortName(model, entry?.driver) ?? model.name : selection.model;
  const deferredEntry = deferredSelection ? entries.find((e) => e.instanceId === deferredSelection.instanceId) : undefined;
  const deferredModel = deferredSelection ? findCatalogModel(deferredEntry?.probe.models, deferredSelection.model) : undefined;
  const deferredShort = deferredSelection
    ? (deferredModel ? resolveModelShortName(deferredModel, deferredEntry?.driver) ?? deferredModel.name : deferredSelection.model)
    : null;
  const effort = effortLabel(selection, model);
  const speed = speedOf(model);
  const tier = speed ? speedIndex(selection, model, speed) : 0;
  const tierChoice = speed && tier > 0 ? speed.choices[tier] : undefined;
  const driver = entry?.driver ?? (selection.instanceId.split("-")[0] ?? "codex");
  const composer = variant === "composer";
  const bg = composer
    ? (open ? "var(--goat2-selected-strong, #E8E8E8)" : "var(--goat2-surface-muted, #F3F3F3)")
    : "var(--goat2-surface, #FFFFFF)";
  const logoSize = composer ? 13 : 16;
  const chipNeed = needsYou(entry);
  const logo = (
    <span data-model-chip-logo="" style={{ alignItems: "center", display: "flex", flexShrink: 0, height: logoSize, justifyContent: "center", position: "relative", width: logoSize }}>
      <Logo icon={entry ? iconOf(entry) : { driver }} size={logoSize} />
      {chipNeed ? <StatusDot ring={bg} need={chipNeed} /> : null}
    </span>
  );
  const align = popupAlign ?? (composer ? "end" : "start");
  // The panel used to sit 36 px from the chip's far edge (bottom: 36 / top: 36 inside the chip box): 8 px above the 28 px
  // composer chip, 6 px below the 30 px chip elsewhere.
  const placement = { side: composer ? "top" : "bottom", align, gap: composer ? 8 : 6 } as const;
  // v1 keeps the trigger on one line and truncates the name (ProviderModelPicker.tsx:284 "min-w-0 shrink
  // whitespace-nowrap", label :340 "min-w-0 flex-1 overflow-hidden truncate" @916b5ccc1b2): every box from the chip to
  // the label may shrink below its content, and the name ellipsizes instead of wrapping at its hyphens (gap G10). The
  // chip's own box only shrinks: nowrap stays on the trigger, since the panel inside the chip wraps its text.
  const shrinkBox = { minWidth: 0, flexShrink: 1, overflow: "hidden", whiteSpace: "nowrap" } as const;
  const nameStyle = { ...text(13, INK, 500), minWidth: 0, flex: "1 1 auto", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" } as const;
  const shown = selected ? [...(composer ? [] : [entry ? title(entry) : selection.instanceId]), short, ...(!composer && effort ? [effort] : [])].join(" \u00b7 ") : t("welcome.defaults.chooseModel");
  const reasoning = reasoningOf(model);
  const effortChoices = reasoning ? selectableProviderOptionChoices(reasoning) : [];
  const effortText = translateTrait(effort ?? "", t);
  const hasComposerEffort = composer && Boolean(reasoning) && effortChoices.length > 1;
  const frame = composer
    ? { alignItems: "center", backgroundColor: open ? bg : "transparent", borderRadius: 8, display: "flex", gap: 5, height: 28, paddingLeft: 6, paddingRight: hasComposerEffort ? 3 : 6 } as const
    : { alignItems: "center", backgroundColor: bg, borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", display: "flex", gap: 6, height: 30, paddingInline: 10 } as const;
  // A locked chip shows only its reason: Base UI suppresses a parent tooltip over an enabled nested trigger, so the name and
  // speed hints switch off while the chip is locked.
  return (
    <div ref={ref} data-model-chip="" style={{ position: "relative", display: "flex", alignItems: "center", gap: composer ? 0 : 8, minWidth: 0, flexShrink: 1 }}>
      <HintTooltip label={lockedReason ?? undefined} describe>
        <button type="button" data-model-chip-trigger="" aria-label={t("providers.modelChip.triggerAria", { label, model: selected ? selection.model : shown })} aria-haspopup="dialog" aria-expanded={open} disabled={off}
          onClick={() => { setEffortOpen(false); setOpen((o) => !o); }} style={{ all: "unset", cursor: off ? "default" : "pointer", opacity: off ? 0.6 : 1, display: "flex", ...shrinkBox }}>
          <span data-model-chip-frame="" style={{ ...frame, ...shrinkBox }}>
            {selected ? logo : null}<HintTooltip label={lockedReason ? undefined : shown}><span data-model-chip-label="" style={nameStyle}>{shown}</span></HintTooltip>
            {tierChoice ? <HintTooltip label={lockedReason ? undefined : tierChoice.label}><span data-model-chip-speed={tierChoice.key} style={{ display: "flex", flexShrink: 0 }}><Bolt ultra={tierChoice.key === "ultrafast"} size={12} color={INK} /></span></HintTooltip> : null}
          </span>
        </button>
      </HintTooltip>
      {hasComposerEffort && reasoning ? (
        <>
          <HintTooltip label={applying ? t("modelChip.effort.pending") : effortText || undefined} describe={applying === true}>
            <button ref={effortRef} type="button" data-model-effort="" aria-label={effortText ? t("providers.modelChip.effortAria", { label, effort: effortText }) : t("providers.modelChip.effortAriaEmpty", { label })} aria-haspopup="dialog" aria-expanded={effortOpen}
              disabled={off || applying}
              onMouseEnter={() => setEffortHovered(true)}
              onMouseLeave={() => setEffortHovered(false)}
              onClick={() => { setOpen(false); setEffortOpen((value) => !value); }}
              style={{ all: "unset", ...text(13, effortOpen || effortHovered ? INK : MUTED), alignItems: "center", borderRadius: 8, cursor: off || applying ? "default" : "pointer", display: "inline-flex", flexShrink: 0, gap: 4, height: 28, justifyContent: "center", paddingLeft: 3, paddingRight: 6, transition: "color 120ms ease", whiteSpace: "nowrap", opacity: off || applying ? 0.6 : 1 }}>
              <svg data-model-effort-icon="" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ display: "none", flexShrink: 0 }}><path d="m12 14 4-4" /><path d="M3.34 19a10 10 0 1 1 17.32 0" /></svg>
              <span data-model-effort-label="">{effortText}</span>
            </button>
          </HintTooltip>
          {effortOpen && onChange ? <AnchoredPopup anchor={effortRef} popupRef={effortPopupRef} placement={{ side: "top", align: "end", gap: 8 }} zIndex={30} data-effort-popup="">
            <ComposerEffortLayer persistence={deferredSelection ? undefined : persistence} selection={selection} model={model} reasoning={reasoning} disabled={off || applying === true} focusSlider={focusEffortSlider} onPick={handlePick} />
          </AnchoredPopup> : null}
        </>
      ) : null}
      {persistence?.enabled && <PersistenceToggle choice={persistence} />}
      {applying ? <span role="status" style={{ ...text(12, FAINT), whiteSpace: "nowrap" }}>{t("providers.modelChip.applying")}</span> : null}
      {!applying && !error && deferredSelection && deferredShort ? (
        <span
          role="status"
          data-deferred-switch=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            borderRadius: 8,
            boxSizing: "border-box",
            display: "inline-flex",
            flexWrap: "wrap",
            gap: 5,
            maxWidth: "100%",
            minWidth: 0,
            padding: "2px 8px",
          }}
        >
          <span
            data-deferred-switch-notice=""
            style={{ ...text(12, MUTED), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
          >
            {t("modelChip.deferred.notice", { model: deferredShort })}
          </span>
          <span aria-hidden="true" style={text(12, FAINT)}>·</span>
          <button
            type="button"
            data-deferred-switch-now=""
            aria-label={t("modelChip.deferred.switchNowAria", { model: deferredShort })}
            onClick={handleSwitchNow}
            style={{
              all: "unset",
              ...text(12, INK, 500),
              cursor: "pointer",
              textDecoration: "underline",
              textUnderlineOffset: 2,
              whiteSpace: "nowrap",
            }}
          >
            {t("modelChip.deferred.switchNow")}
          </button>
          <span aria-hidden="true" style={text(12, FAINT)}>·</span>
          <button
            type="button"
            data-deferred-cancel=""
            aria-label={t("modelChip.deferred.cancelAria", { model: deferredShort })}
            onClick={handleCancelDeferred}
            style={{
              all: "unset",
              ...text(12, MUTED, 500),
              cursor: "pointer",
              whiteSpace: "nowrap",
            }}
          >
            {t("modelChip.deferred.cancel")}
          </button>
        </span>
      ) : null}
      {!applying && !error && !deferredSelection && handoffReady ? (
        <span
          role="status"
          data-handoff-ready=""
          style={{ ...text(12, FAINT), overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}
        >
          {t("providers.modelChip.handoffReady")}
        </span>
      ) : null}
      {error ? <HintTooltip label={localizeHostError(error)}><span role="alert" style={{ ...text(12, "var(--goat2-danger, #D83A3A)"), maxWidth: 224, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}><HostErrorText message={error} /></span></HintTooltip> : null}
      {open && onChange ? (
        <AnchoredPopup anchor={ref} popupRef={popupRef} placement={placement} zIndex={30} data-model-chip-popup="">
          <ModelPicker
            persistence={deferredSelection ? undefined : persistence}
            entries={entries}
            loaded={listed !== null}
            remote={entriesOverride !== undefined}
            selection={deferredSelection ?? selection}
            activeSelection={selection}
            width={406}
            onPick={handlePick}
            onClose={() => setOpen(false)}
            locked={locked}
            switchingStopsTurn={switchingStopsTurn}
          />
        </AnchoredPopup>
      ) : null}
    </div>
  );
}

// Adapted from GOAT 1 TraitsPicker.tsx:834-877 and parity commit 03da6becb52.
function translateTrait(label: string, t: ReturnType<typeof useWebT>): string {
  const keys: Record<string, Parameters<typeof webT>[0]> = {
    minimal: "modelChip.effort.minimal", low: "modelChip.effort.low", medium: "modelChip.effort.medium",
    normal: "modelChip.effort.normal", high: "modelChip.effort.high", xhigh: "modelChip.effort.xhigh", "x-high": "modelChip.effort.xhigh",
    "extra high": "modelChip.effort.xhigh", standard: "modelChip.effort.standard", fast: "modelChip.effort.fast",
    ultrafast: "modelChip.effort.ultrafast",
  };
  const key = keys[label.toLowerCase()];
  return key ? t(key) : label;
}

function ComposerEffortLayer({ persistence, selection: given, model, reasoning, disabled, focusSlider, onPick }: {
  persistence?: PersistenceChoice | undefined; selection: Selection; model: ServerProviderModel | undefined; reasoning: SelectDescriptor; disabled: boolean; focusSlider: (input: HTMLInputElement | null) => void; onPick: (s: Selection) => void;
}) {
  const t = useWebT();
  const selection = persisted(given, model);
  const steps = selectableProviderOptionChoices(reasoning);
  const current = optionValue(selection, reasoning);
  const selected = resolveEffortStepIndex(reasoning, typeof current === "string" ? current : null);
  const [draft, setDraft] = useState<number | null>(null);
  const index = draft ?? selected;
  const tier = descriptorsOf(model).find((d): d is SelectDescriptor => d.type === "select" && d.id === "serviceTier");
  const fast = descriptorsOf(model).find((d) => d.type === "boolean" && d.id === "fastMode");
  const thumb = 32;
  return <div role="dialog" aria-label={t("modelChip.effort.reasoning")} data-effort-layer="" style={{ backgroundColor: "var(--goat2-popover, #FFFFFF)", borderRadius: 14, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px, var(--goat2-shadow-popover, #0000001A 0px 12px 32px)", boxSizing: "border-box", display: "flex", flexDirection: "column", gap: 12, padding: 12, width: "min(256px, calc(100vw - 16px))" }}>
    <div aria-live="polite" style={{ fontFamily: FONT, fontSize: 16, color: INK, fontWeight: 600, textAlign: "center" }}>{translateTrait(steps[index]?.label ?? "", t)}</div>
    <SliderPrimitive.Root value={index} min={0} max={steps.length - 1} step={1} thumbAlignment="edge"
      onValueChange={(value) => { if (!disabled) setDraft(value as number); }}
      onValueCommitted={(value) => { const next = value as number; setDraft(null); if (!disabled && next !== selected && steps[next]) onPick(withOption(selection, reasoning.id, steps[next].id)); }} style={{ width: "100%" }}>
      <SliderPrimitive.Control style={{ alignItems: "center", cursor: "pointer", display: "flex", height: 32, position: "relative", touchAction: "none", userSelect: "none", width: "100%" }}>
        <SliderPrimitive.Track style={{ backgroundColor: "var(--goat2-effort-track, #0D0D0D14)", borderRadius: 99, height: 32, overflow: "hidden", position: "relative", width: "100%" }}>
          <span aria-hidden="true" style={{ backgroundColor: INK, borderRadius: 99, bottom: 0, left: 0, position: "absolute", top: 0, width: `calc(${thumb}px + (100% - ${thumb}px) * ${effortStepFraction(index, steps.length)})` }} />
          {steps.map((step, i) => <span key={step.id} aria-hidden="true" style={{ backgroundColor: i < index ? "var(--goat2-effort-dot-active, #FFFFFFB3)" : "var(--goat2-effort-dot-idle, #5D5D5D80)", borderRadius: 99, height: 4, left: `calc(16px + (100% - 32px) * ${effortStepFraction(i, steps.length)})`, position: "absolute", top: "50%", transform: "translate(-50%, -50%)", width: 4 }} />)}
          <SliderPrimitive.Thumb inputRef={focusSlider} aria-disabled={disabled || undefined} getAriaLabel={() => t("modelChip.effort.reasoning")} getAriaValueText={(_f, value) => translateTrait(steps[value]?.label ?? "", t)} style={{ backgroundColor: "var(--goat2-effort-thumb, #FFFFFF)", borderRadius: 99, boxShadow: "var(--goat2-shadow-effort-thumb)", height: thumb, width: thumb }} />
        </SliderPrimitive.Track>
      </SliderPrimitive.Control>
    </SliderPrimitive.Root>
    {persistence && <PersistenceToggle choice={persistence} panel />}
    {tier && selectableProviderOptionChoices(tier).length > 1 ? <div><div style={text(12, MUTED, 500)}>{t("modelChip.effort.serviceTier")}</div><div role="group" aria-label={t("modelChip.effort.serviceTier")} style={{ backgroundColor: "var(--goat2-surface-muted, #ECECEC66)", borderRadius: 8, display: "flex", gap: 2, padding: 2 }}>
      {selectableProviderOptionChoices(tier).map((choice) => <button key={choice.id} type="button" disabled={disabled} aria-pressed={optionValue(selection, tier) === choice.id} onClick={() => onPick(withOption(selection, tier.id, choice.id))} style={{ all: "unset", ...text(12, INK, 500), cursor: disabled ? "default" : "pointer", flex: 1, textAlign: "center", padding: 5, borderRadius: 6, ...(optionValue(selection, tier) === choice.id ? { backgroundColor: "var(--goat2-popover, #FFFFFF)", boxShadow: "var(--goat2-shadow-effort-thumb)" } : {}) }}>{translateTrait(choice.label, t)}</button>)}
    </div></div> : null}
    {fast ? <div style={{ alignItems: "center", display: "flex", justifyContent: "space-between" }}><span style={text(12, MUTED, 500)}>{t("modelChip.effort.fastMode")}</span><button type="button" role="switch" aria-label={t("modelChip.effort.fastMode")} aria-checked={optionValue(selection, fast) === true} disabled={disabled} onClick={() => onPick(withOption(selection, fast.id, optionValue(selection, fast) !== true))} style={{ background: optionValue(selection, fast) === true ? INK : "var(--goat2-input-border, #DFDFDF)", border: 0, borderRadius: 99, height: 16, width: 26 }}><span style={{ background: "white", borderRadius: 99, display: "block", height: 12, width: 12, transform: optionValue(selection, fast) === true ? "translateX(10px)" : "none" }} /></button></div> : null}
    <ComposerExtraOptions selection={selection} model={model} disabled={disabled} onPick={onPick} />
  </div>;
}

const EFFORT = 27; // track width and thumb size (proposal image at 2x: 54px)
/** v1 effortStopPosition turned vertical: the dots sit under each thumb stop (edge-aligned thumb), from the bottom. */
const stopPosition = (index: number, count: number) => `calc(${EFFORT / 2}px + (100% - ${EFFORT}px) * ${effortStepFraction(index, count)})`;

/**
 * The effort column (picker v2): v1 ComposerTraitsPicker's reasoning slider (TraitsPicker.tsx:834-877 @916b5ccc1b2: base-ui
 * Slider, edge-aligned thumb, ink fill up to the thumb, a dot per step) turned vertical, the step name on top and
 * "Effort" under it. It follows the selected model and is absent when the model has no reasoning steps.
 */
function EffortColumn({ selection, model, onPick }: { selection: Selection; model: ServerProviderModel | undefined; onPick: (s: Selection) => void }) {
  const t = useWebT();
  const reasoning = reasoningOf(model);
  if (!reasoning) return null;
  const steps = selectableProviderOptionChoices(reasoning);
  if (steps.length < 2) return null;
  const sel = persisted(selection, model);
  const v = optionValue(sel, reasoning);
  const index = resolveEffortStepIndex(reasoning, typeof v === "string" ? v : null);
  return (
    <div data-effort-column="" style={{ alignItems: "center", borderLeft: `1px solid ${LINE}`, boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, minWidth: 56, paddingInline: 6, paddingTop: 8 }}>
      <div aria-live="polite" style={{ fontFamily: FONT, fontSize: 13, fontWeight: 600, lineHeight: "16px", color: INK, whiteSpace: "nowrap" }}>{steps[index]?.label}</div>
      <SliderPrimitive.Root orientation="vertical" value={index} min={0} max={steps.length - 1} step={1} thumbAlignment="edge"
        onValueChange={(value) => { const option = steps[value as number]; if (option && value !== index) onPick(withOption(sel, reasoning.id, option.id)); }}
        style={{ height: 166, marginTop: 6 }}>
        <SliderPrimitive.Control style={{ cursor: "pointer", display: "flex", height: "100%", justifyContent: "center", position: "relative", touchAction: "none", userSelect: "none", width: EFFORT }}>
          <SliderPrimitive.Track style={{ backgroundColor: "var(--goat2-effort-track, #0D0D0D14)", borderRadius: 99, height: "100%", overflow: "hidden", position: "relative", width: EFFORT }}>
            <span aria-hidden="true" style={{ backgroundColor: "var(--goat2-effort-fill, #0D0D0D)", borderRadius: 99, bottom: 0, left: 0, position: "absolute", right: 0,
              height: `calc(${EFFORT}px + (100% - ${EFFORT}px) * ${effortStepFraction(index, steps.length)})` }} />
            {steps.map((option, i) => (
              <span key={option.id} aria-hidden="true" style={{ backgroundColor: i < index ? "var(--goat2-effort-dot-active, #FFFFFFB3)" : "var(--goat2-effort-dot-idle, #5D5D5D80)", borderRadius: 99, bottom: stopPosition(i, steps.length), height: 4,
                left: "50%", position: "absolute", transform: "translate(-50%, 50%)", width: 4 }} />
            ))}
            <SliderPrimitive.Thumb getAriaLabel={() => t("providers.modelChip.effort")} getAriaValueText={(_f, value) => steps[value]?.label ?? ""}
              style={{ backgroundColor: "var(--goat2-effort-thumb, #FFFFFF)", borderRadius: 99, boxShadow: "var(--goat2-shadow-effort-thumb)", height: EFFORT, width: EFFORT }} />
          </SliderPrimitive.Track>
        </SliderPrimitive.Control>
      </SliderPrimitive.Root>
      <div style={{ ...text(12, FAINT), marginTop: 6 }}>{t("providers.modelChip.effort")}</div>
    </div>
  );
}

/**
 * The speed row (picker v2): "Speed" and one compact segmented control (v1 ToggleGroup, TraitsPicker.tsx:905-933) with
 * exactly the tiers the selected model offers; absent when it offers none.
 */
function SpeedRow({ selection, model, onPick }: { selection: Selection; model: ServerProviderModel | undefined; onPick: (s: Selection) => void }) {
  const t = useWebT();
  const speed = speedOf(model);
  if (!speed) return null;
  const sel = persisted(selection, model);
  const index = speedIndex(sel, model, speed);
  return (
    <div data-speed-row="" style={{ alignItems: "center", borderTop: `1px solid ${LINE}`, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 12, height: 42, justifyContent: "space-between", paddingLeft: 12, paddingRight: 6 }}>
      <span style={text(12, FAINT)}>{t("providers.modelChip.speed")}</span>
      <div role="group" aria-label={t("providers.modelChip.speed")} style={{ backgroundColor: "var(--goat2-seg-track, #F3F3F3)", borderRadius: 6, display: "flex", gap: 2, padding: 1 }}>
        {speed.choices.map((c, i) => {
          const on = i === index;
          return (
            <HintTooltip key={c.key} label={c.description} describe>
              <button type="button" aria-pressed={on} onClick={() => { if (!on) onPick(withOption(sel, speed.id, c.value)); }}
                style={{ all: "unset", alignItems: "center", borderRadius: 5, cursor: "pointer", display: "flex", gap: 3, height: 20, paddingInline: 8,
                  ...(on ? { backgroundColor: "var(--goat2-seg-active, #FFFFFF)", boxShadow: "var(--goat2-shadow-pill, #0000001F 0px 1px 2px)" } : {}) }}>
                {i > 0 ? <Bolt ultra={c.key === "ultrafast"} size={12} color={on ? INK : MUTED} /> : null}
                <span style={{ ...text(12, on ? INK : MUTED, on ? 500 : undefined), whiteSpace: "nowrap" }}>{c.label}</span>
              </button>
            </HintTooltip>
          );
        })}
      </div>
    </div>
  );
}

/**
 * The model's other options (review of picker v2, P1): every descriptor that is neither the reasoning steps nor the speed -
 * Pi's thinking level, an ACP agent's session mode or its boolean config options, Codex Cyber Access - keeps a control,
 * as in v1's ComposerTraitsPicker (TraitsPicker.tsx:878-948: selects as the segmented ToggleGroup, booleans as ui/switch
 * size sm). One row each under the speed row, label left, control right.
 */
function OptionRows({ selection, model, onPick }: { selection: Selection; model: ServerProviderModel | undefined; onPick: (s: Selection) => void }) {
  const reasoning = reasoningOf(model);
  const speed = speedOf(model);
  // A Speed row already covers speed: a fastMode switch next to a service tier would be a second speed control (review P3).
  const rest = descriptorsOf(model).filter((d) => d.id !== "persistenceMode" && d !== reasoning && d.id !== speed?.id && !(speed && d.id === "fastMode")
    && !(d.type === "select" && selectableProviderOptionChoices(d).length < 2));
  if (rest.length === 0) return null;
  const sel = persisted(selection, model);
  const ordered = [...rest.filter((d) => d.type === "select"), ...rest.filter((d) => d.type === "boolean")];
  return (
    <>
      {ordered.map((d) => (
        <div key={d.id} data-option-row={d.id} style={{ alignItems: "center", borderTop: `1px solid ${LINE}`, boxSizing: "border-box", display: "flex", flexShrink: 0, gap: 12, minHeight: 42, justifyContent: "space-between", paddingBlock: 6, paddingLeft: 12, paddingRight: 6 }}>
          <span style={{ ...text(12, FAINT), whiteSpace: "nowrap" }}>{d.label}</span>
          {d.type === "select" ? (
            <div role="group" aria-label={d.label} style={{ backgroundColor: "var(--goat2-seg-track, #F3F3F3)", borderRadius: 6, display: "flex", flexWrap: "wrap", gap: 2, justifyContent: "flex-end", padding: 1 }}>
              {selectableProviderOptionChoices(d).map((o) => {
                const on = o.id === optionValue(sel, d);
                return (
                  <HintTooltip key={o.id} label={o.description} describe>
                    <button type="button" aria-pressed={on} onClick={() => { if (!on) onPick(withOption(sel, d.id, o.id)); }}
                      style={{ all: "unset", alignItems: "center", borderRadius: 5, cursor: "pointer", display: "flex", height: 20, paddingInline: 8, ...(on ? { backgroundColor: "var(--goat2-seg-active, #FFFFFF)", boxShadow: "var(--goat2-shadow-pill, #0000001F 0px 1px 2px)" } : {}) }}>
                      <span style={{ ...text(12, on ? INK : MUTED, on ? 500 : undefined), whiteSpace: "nowrap" }}>{o.label}</span>
                    </button>
                  </HintTooltip>
                );
              })}
            </div>
          ) : (
            <TraitSwitch on={optionValue(sel, d) === true} label={d.label} onChange={(on) => onPick(withOption(sel, d.id, on))} />
          )}
        </div>
      ))}
    </>
  );
}

/**
 * v1 ui/switch.tsx size "sm" at the desktop breakpoint (--thumb-size 14px): 26 x 16 track with 2px padding, a 12px
 * thumb that moves 10px when on, ink (--primary) on, #DFDFDF (--input) off.
 */
function TraitSwitch({ on, label, onChange }: { on: boolean; label: string; onChange: (on: boolean) => void }) {
  return (
    <button type="button" role="switch" aria-checked={on} aria-label={label} onClick={() => onChange(!on)}
      style={{ all: "unset", alignItems: "center", backgroundColor: on ? INK : "var(--goat2-toggle-off, #DFDFDF)", borderRadius: 99, boxSizing: "border-box", cursor: "pointer",
        display: "inline-flex", flexShrink: 0, height: 16, padding: 2, transition: "background-color 200ms", width: 26 }}>
      <span aria-hidden="true" style={{ backgroundColor: "var(--goat2-primary-ink, #FFFFFF)", borderRadius: 99, boxShadow: "var(--goat2-shadow-switch-thumb)", display: "block", height: 12,
        transform: on ? "translateX(10px)" : "none", transition: "transform 150ms", width: 12 }} />
    </button>
  );
}


/**
 * Single-tab model picker panel: provider rail (Favorites, enabled providers with status dots, + to add),
 * search and single-tab model list (Favorites or selected provider when search is empty, cross-provider results
 * grouped by provider when searching), vertical effort column on the right, and speed/option rows below.
 * Opens on the currently selected model's provider tab without auto-focusing Search; picking a model keeps
 * the panel open so effort and speed follow it.
 */
export function ModelPicker({ entries, loaded = true, selection, activeSelection, width, onPick, onClose, locked = null, switchingStopsTurn = false, remote = false, persistence }: {
  persistence?: PersistenceChoice | undefined;
  remote?: boolean;
  entries: ServerProviderEntry[];
  /** False while the provider list has not arrived (or another machine's read failed): nothing is known to be missing. */
  loaded?: boolean;
  selection: Selection;
  /** Currently running selection when a cross-provider switch is deferred until next turn. */
  activeSelection?: Selection;
  width: number;
  onPick: (s: Selection) => void;
  onClose: () => void;
  locked?: ProviderLock | null;
  switchingStopsTurn?: boolean;
}) {
  const t = useWebT();
  const runningSelection = activeSelection ?? selection;
  const handoffHintText = switchingStopsTurn
    ? locked?.handoff === true
      ? t("providers.modelChip.nextTurnHandoff")
      : t("providers.modelChip.nextTurn")
    : t("providers.modelChip.handoffReady");
  const favorites = useFavorites();
  const favoriteSet = new Set(favorites);
  // goat-si/goat#4257: the rail lists providers in the person's order from Settings > Providers (this machine's).
  const providerOrder = useProviderOrder({ scoped: false }).order;
  // Providers ruled out by a started thread's lock sort last and stay disabled with a clear reason.
  const added = addedProviders(entries, [], [], providerOrder).filter((e) => e.enabled);
  const providers = [...added.filter((e) => matchesProviderLock(e, locked)), ...added.filter((e) => !matchesProviderLock(e, locked))];
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  // #5664: no provider is on, so there is nothing to pick yet: the list says so (ModelPickerNoProviders.tsx). A list that
  // has not arrived says it is loading instead.
  const noProviders = providers.length === 0 && !q;
  // Default to the currently selected model's provider, falling back to first unlocked provider or Favorites.
  const defaultTab = providers.some((p) => p.instanceId === selection.instanceId && matchesProviderLock(p, locked))
    ? selection.instanceId
    : (providers.find((p) => matchesProviderLock(p, locked))?.instanceId ?? "favorites");
  const [selectedTab, setSelectedTab] = useState<string | null>(null);
  const active =
    selectedTab === "favorites"
      ? "favorites"
      : selectedTab !== null && providers.some((p) => p.instanceId === selectedTab && (matchesProviderLock(p, locked) || needsYou(p) !== null))
        ? selectedTab
        : defaultTab;
  const scroller = useRef<HTMLDivElement>(null);
  const selectTab = (key: string) => {
    if (query) setQuery("");
    setSelectedTab(key);
    if (scroller.current) scroller.current.scrollTop = 0;
  };

  type Row = { entry: ServerProviderEntry; model: ServerProviderModel };
  type Section = { key: string; title: string; entry: ServerProviderEntry | null; need: ReturnType<typeof needsYou>; handoffHint: boolean; rows: Row[] };
  // Group starred models first within a provider tab while preserving catalog order.
  const sortStarredFirst = (entry: ServerProviderEntry, models: ReadonlyArray<ServerProviderModel>): Row[] => [
    ...models.filter((m) => favoriteSet.has(favoriteKey(entry.instanceId, m.slug))),
    ...models.filter((m) => !favoriteSet.has(favoriteKey(entry.instanceId, m.slug))),
  ].map((model) => ({ entry, model }));
  const switchesProviderWithHandoff = (entry: ServerProviderEntry): boolean =>
    needsYou(entry) === null &&
    matchesProviderLock(entry, locked) &&
    entry.instanceId !== runningSelection.instanceId &&
    (locked?.handoff === true || switchingStopsTurn);

  const sections: Section[] = [];
  if (q) {
    // Non-empty search: search across all unlocked providers, grouped cleanly by provider.
    for (const p of providers) {
      if (!matchesProviderLock(p, locked)) continue;
      const matched = p.probe.models.filter((m) => `${m.name} ${m.slug} ${title(p)}`.toLowerCase().includes(q));
      if (matched.length === 0) continue;
      sections.push({ key: p.instanceId, title: title(p), entry: p, need: null, handoffHint: switchesProviderWithHandoff(p), rows: sortStarredFirst(p, matched) });
    }
  } else if (active === "favorites" && !noProviders) {
    // Dedicated Favorites tab: always reachable even when empty; lists only starred models from unlocked providers.
    const favRows: Row[] = [];
    for (const p of providers) {
      if (!matchesProviderLock(p, locked)) continue;
      for (const m of p.probe.models) {
        if (favoriteSet.has(favoriteKey(p.instanceId, m.slug))) favRows.push({ entry: p, model: m });
      }
    }
    sections.push({ key: "favorites", title: t("providers.modelChip.favorites"), entry: null, need: null, handoffHint: false, rows: favRows });
  } else {
    // Per-provider single-tab view: render ONLY the selected provider (never concatenate other providers below it).
    const p = providers.find((x) => x.instanceId === active);
    if (p) {
      sections.push({ key: p.instanceId, title: title(p), entry: p, need: needsYou(p), handoffHint: switchesProviderWithHandoff(p), rows: sortStarredFirst(p, p.probe.models) });
    }
  }

  // Arrow keys move through every pickable row of the active list (from search, rail, or rows), without hijacking Effort slider arrows.
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (isImeComposingEvent(e)) return;
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if ((e.target as HTMLElement | null)?.closest("[data-effort-column]")) return;
    const buttons = [...(scroller.current?.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)") ?? [])];
    if (buttons.length === 0) return;
    e.preventDefault();
    const activeEl = document.activeElement as HTMLElement | null;
    let at = buttons.indexOf(activeEl as HTMLButtonElement);
    if (at < 0) {
      const rowBtn = activeEl?.closest('[role="listitem"]')?.querySelector<HTMLButtonElement>("button[data-model-row]:not(:disabled)") ?? null;
      if (rowBtn) at = buttons.indexOf(rowBtn);
    }
    const next = at < 0 ? (e.key === "ArrowDown" ? 0 : buttons.length - 1) : Math.min(buttons.length - 1, Math.max(0, at + (e.key === "ArrowDown" ? 1 : -1)));
    buttons[next]?.focus();
    buttons[next]?.scrollIntoView({ block: "nearest" });
  };
  const current = findCatalogModel(entries.find((e) => e.instanceId === selection.instanceId)?.probe.models, selection.model);
  const pick = (entry: ServerProviderEntry, model: ServerProviderModel) => {
    if (entry.instanceId === selection.instanceId && (current ? current.slug === model.slug : model.slug === selection.model)) return;
    // A model with a Fast switch goes out with Fast stated, as the chip shows it (v1 withImplicitFastModeDefault).
    onPick(persisted({ instanceId: entry.instanceId, model: model.slug }, model));
  };
  const headerStyle = { ...text(11, FAINT, 500), letterSpacing: "0.04em", lineHeight: "15px", textTransform: "uppercase" } as const;
  return (
    <div role="dialog" aria-label={t("providers.modelChip.choose")} data-model-panel="" onKeyDown={onKeyDown} style={{ backgroundColor: "var(--goat2-popover, #FFFFFF)", borderRadius: 12, boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px, var(--goat2-shadow-popover, #0000001A 0px 12px 32px)", display: "flex", height: 360, overflow: "clip", width }}>
      <div role="group" aria-label={t("providers.sidebar.title")} style={{ alignItems: "center", borderRight: `1px solid ${LINE}`, boxSizing: "border-box", display: "flex", flexDirection: "column", flexShrink: 0, gap: 4, overflowY: "auto", paddingBlock: 6, width: 40 }}>
        <RailButton label={t("providers.modelChip.favorites")} active={!q && active === "favorites"} onClick={() => selectTab("favorites")}><Star filled size={12} /></RailButton>
        <div style={{ backgroundColor: "var(--goat2-border, #ECECEC)", flexShrink: 0, height: 1, marginBlock: 0.5, width: 16 }} />
        {providers.map((p) => (
          // v1 ModelPickerSidebar.tsx:149-155: an unavailable provider says why first, then a locked-out one gives the lock's reason.
          <RailButton key={p.instanceId} railId={p.instanceId} label={needsYou(p) ? t("providers.modelChip.needsYouLabel", { name: title(p) }) : matchesProviderLock(p, locked) ? title(p) : lockedProviderReason(p, locked)}
            active={!q && active === p.instanceId} onClick={() => selectTab(p.instanceId)}
            need={needsYou(p)} lockedOut={!matchesProviderLock(p, locked)}
            description={needsYou(p) && !matchesProviderLock(p, locked) ? lockedProviderReason(p, locked) : undefined}>
            <Logo icon={iconOf(p)} size={14} />
          </RailButton>
        ))}
        <div style={{ flex: "1 1 0%" }} />
        {!remote && <RailButton label={t("providers.addProvider")} active={false} onClick={() => { onClose(); openProviders({ view: "add" }); }}>
          <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4v16M4 12h16" fill="none" stroke={MUTED} strokeWidth="2" strokeLinecap="round" /></svg>
        </RailButton>}
      </div>
      {/* On very short screens keep the list usable even when the options need their own scroll. */}
      <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, overflowY: "auto" }}>
        <div style={{ display: "flex", flex: "1 1 0%", minHeight: "8rem" }}>
          <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minWidth: 0, padding: 7, paddingBottom: 0 }}>
            <label style={{ alignItems: "center", backgroundColor: "var(--goat2-input-bg, #F3F3F3)", borderRadius: 6, display: "flex", flexShrink: 0, gap: 7, height: 27, paddingInline: 8 }}>
              <svg width="12" height="12" viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="2.2" /><path d="m20 20-3.5-3.5" stroke={FAINT} strokeWidth="2.2" strokeLinecap="round" /></svg>
              <input aria-label={t("providers.modelChip.searchModels")} placeholder={t("providers.modelChip.searchModels")} value={query}
                onChange={(e) => { setQuery(e.target.value); if (scroller.current) scroller.current.scrollTop = 0; }} style={{ all: "unset", flex: 1, minWidth: 0, ...text(13) }} />
            </label>
            <div ref={scroller} data-model-list=""
              style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", minHeight: 0, overflow: "auto", paddingBottom: 6, position: "relative" }}>
              {sections.map((s) => (
                <div key={s.key} role="group" aria-label={s.title} data-model-section={s.key}>
                  <div style={{ paddingBottom: 1, paddingInline: 9, paddingTop: 9 }}>
                    <div style={{ alignItems: "center", display: "flex", gap: 6, justifyContent: "space-between" }}>
                      <div style={headerStyle}>{s.title}</div>
                      {s.entry ? <ProviderLoginBadge entry={s.entry} /> : null}
                    </div>
                    {s.handoffHint ? (
                      <div data-handoff-hint="" style={{ ...text(11, FAINT), marginTop: 1 }}>
                        {handoffHintText}
                      </div>
                    ) : null}
                  </div>
                  {s.need && s.entry ? remote ? <div style={{ ...text(12, MUTED), padding: 8 }}>{t("providers.modelChip.remoteSetup")}</div> : <NeedsYouPanel entry={s.entry} need={s.need} onDone={onClose} /> : null}
                  <div role="list" aria-label={t("providers.modelChip.sectionModels", { name: s.title })} style={{ display: "flex", flexDirection: "column" }}>
                    {s.rows.map(({ entry, model }) => {
                      const selected = entry.instanceId === selection.instanceId && (current ? current.slug === model.slug : model.slug === selection.model);
                      const fav = favoriteSet.has(favoriteKey(entry.instanceId, model.slug));
                      const lockedOut = !matchesProviderLock(entry, locked);
                      const blocked = lockedOut || needsYou(entry) !== null;
                      const rowHandoffHint = !blocked && entry.instanceId !== runningSelection.instanceId && (locked?.handoff === true || switchingStopsTurn);
                      return (
                        <div key={`${entry.instanceId}/${model.slug}`} role="listitem"
                          style={{ alignItems: "center", borderRadius: 6, display: "flex", flexShrink: 0, gap: 6, height: 27, paddingInline: 8, ...(selected ? { backgroundColor: "var(--goat2-popover-selected, #F3F3F3)" } : {}), opacity: blocked ? 0.5 : 1 }}>
                          <HintTooltip label={lockedOut ? lockedProviderReason(entry, locked) : blocked ? t("providers.modelChip.needsYouFirst", { name: title(entry) }) : rowHandoffHint ? handoffHintText : undefined} describe>
                            <button type="button" data-model-row="" aria-pressed={selected} disabled={blocked} onClick={() => pick(entry, model)}
                              style={{ all: "unset", alignItems: "center", display: "flex", flex: "1 1 0%", gap: 6, minWidth: 0, cursor: blocked ? "default" : "pointer", ...text(13, INK) }}>
                              {s.key === "favorites" ? <Logo icon={iconOf(entry)} size={12} /> : null}
                              <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                                {model.name}{s.key === "favorites" ? <span style={{ color: FAINT }}> · {title(entry)}</span> : null}
                              </span>
                            </button>
                          </HintTooltip>
                          <ModelCapabilityPills model={model} />
                          <button type="button" aria-label={fav ? t("providers.modelChip.favRemove", { model: model.name }) : t("providers.modelChip.favAdd", { model: model.name })} aria-pressed={fav}
                            onClick={() => toggleFavorite(favoriteKey(entry.instanceId, model.slug))}
                            style={{ all: "unset", alignItems: "center", cursor: "pointer", display: "flex", flexShrink: 0, height: 22, justifyContent: "center", width: 18 }}>
                            <Star filled={fav} size={11} />
                          </button>
                          <span style={{ alignItems: "center", display: "flex", flexShrink: 0, justifyContent: "center", width: 12 }}>{selected ? <svg width="11" height="11" viewBox="0 0 24 24" aria-hidden="true"><path d="M20 6 9 17l-5-5" fill="none" stroke={INK} strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round" /></svg> : null}</span>
                        </div>
                      );
                    })}
                    {s.rows.length === 0 && !s.need ? (
                      <div style={{ ...text(12, FAINT), padding: "4px 9px" }}>
                        {s.key === "favorites" ? t("providers.modelChip.starHint") : t("providers.modelChip.noModelsYet")}
                      </div>
                    ) : null}
                  </div>
                </div>
              ))}
              {noProviders ? (loaded ? <NoProvidersPanel remote={remote} onClose={onClose} /> : <div data-providers-loading="" style={{ ...text(12, FAINT), padding: "8px 9px" }}>{t("providers.modelChip.loading")}</div>) : sections.length === 0 ? <div style={{ ...text(12, FAINT), padding: "8px 9px" }}>{q ? t("providers.modelChip.noMatch") : t("providers.modelChip.starHint")}</div> : null}
            </div>
          </div>
          <EffortColumn selection={selection} model={current} onPick={onPick} />
        </div>
        <SpeedRow selection={selection} model={current} onPick={onPick} />
        {persistence && <PersistenceToggle choice={persistence} panel />}
        <OptionRows selection={selection} model={current} onPick={onPick} />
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
  const t = useWebT();
  const call = useProviderCall();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const name = titleParts(entry).name;
  const heading = need === "sign-in" ? t("providers.modelChip.needsSignIn", { name }) : need === "install" ? t("providers.modelChip.notInstalled", { name }) : t("providers.modelChip.needsRepair", { name });
  const body = need === "sign-in" ? t("providers.modelChip.bodySignIn")
    : need === "install" ? t("providers.modelChip.bodyInstall")
    : t("providers.modelChip.bodyRepair", { message: entry.probe.message ?? t("providers.modelChip.cantStart") });
  const action = need === "sign-in" ? t("providers.auth.signIn") : need === "install" ? t("providers.action.install") : t("providers.action.reinstall");
  const can = need === "sign-in" ? entry.setup?.canAuthenticate !== false : entry.setup?.canInstall === true;
  const go = async () => {
    setBusy(true); setFailure(null);
    await (async () => {
      try {
        if (need === "sign-in") await call("providerAuth.start", { instanceId: entry.instanceId });
        else await call("providerInstall.start", { instanceId: entry.instanceId });
        onDone();
        openProviders({ instanceId: entry.instanceId });
      } catch (e) {
        setFailure(e instanceof Error ? e.message : String(e));
      }
    })().finally(() => setBusy(false));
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
              <span style={text(12, "var(--goat2-primary-ink, #FFFFFF)", 600)}>{action}</span>
            </button>
          ) : null}
          <button type="button" onClick={() => { onDone(); openProviders({ instanceId: entry.instanceId }); }}
            style={{ all: "unset", alignItems: "center", borderRadius: 8, boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", cursor: "pointer", display: "flex", height: 28, paddingInline: 12 }}>
            <span style={text(12, INK, 500)}>{t("providers.modelChip.openProviders")}</span>
          </button>
        </div>
        {failure ? <div role="alert" style={text(12, "var(--goat2-danger, #D83A3A)")}>{failure}</div> : null}
      </div>
      <div style={{ backgroundColor: LINE, flexShrink: 0, height: 1, marginBottom: 4, marginInline: 10, marginTop: 2 }} />
    </>
  );
}

function Star({ filled, size = 14 }: { filled: boolean; size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <path d="m12 2 3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" fill={filled ? INK : "none"} stroke={filled ? INK : FAINT} strokeWidth="1.8" strokeLinejoin="round" />
    </svg>
  );
}

/**
 * A rail button (27px, proposal image). A provider that needs you: icon dimmed (0.55 for crisp contrast on dark
 * surfaces), red status dot at full opacity (board 2O3S-0). A provider a started thread's lock rules out: disabled at
 * half opacity (v1 ModelPickerSidebar.tsx:139-160), unless it needs you: its tab then opens the sign-in panel (owner 2026-11-30).
 */
function RailButton({ children, label, active, need = null, lockedOut = false, description, railId, onClick }: { children: ReactNode; label: string; active: boolean; need?: NeedsYou | null; lockedOut?: boolean; description?: string | undefined; railId?: string; onClick: () => void }) {
  const needs = need !== null;
  const bg = active ? "var(--goat2-popover-selected, #EDEDED)" : "var(--goat2-popover, #FFFFFF)";
  const off = lockedOut && !needs;
  return (
    <HintTooltip label={description ? `${label}. ${description}` : label}>
      <button type="button" aria-pressed={active} aria-label={label} aria-description={description} aria-disabled={off || undefined} data-locked-out={off ? "" : undefined} data-rail-provider={railId}
        onClick={off ? undefined : onClick}
        style={{ all: "unset", alignItems: "center", borderRadius: 7, display: "flex", flexShrink: 0, height: 27, justifyContent: "center", width: 27, cursor: off ? "not-allowed" : "pointer", ...(off ? { opacity: 0.5 } : {}), ...(active ? { backgroundColor: bg } : {}) }}>
        <span style={{ display: "flex", height: 14, position: "relative", width: 14 }}>
          <span style={{ display: "flex", ...(needs ? { opacity: 0.55 } : {}) }}>{children}</span>
          {need ? <StatusDot ring={bg} need={need} /> : null}
        </span>
      </button>
    </HintTooltip>
  );
}


/**
 * The selection as it goes out (start_thread, change_thread): a model with a Fast switch states Fast, so what the host
 * stores matches what the chip shows (v1 withImplicitFastModeDefault). Unknown models pass through unchanged.
 */
export function selectionToSend(selection: Selection, entries: ReadonlyArray<ServerProviderEntry>): Selection {
  const model = findCatalogModel(entries.find((e) => e.instanceId === selection.instanceId)?.probe.models, selection.model);
  return persisted(selection, model);
}
