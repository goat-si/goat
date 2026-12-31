import { localizeHostError } from "../i18n/hostErrors";
import { HostErrorText } from "../i18n/HostErrorText";
// The composer's model control (composer controls v23, Wave 5E; picker v2 Jun 2026-11-30, docs/DECISIONS.md): on the
// rail one phrase "⚡ <logo> <model> <effort>" - the monochrome bolt cycles the speed in one click, the model opens the
// 3-column picker (ModelPickerPanel.tsx) and the effort label (or ∞ while Persistent) opens the compact effort popover
// (ComposerEffortPopover.tsx). A provider that needs you offers its sign-in in place of its list (principle 8: pickers
// pick; the flow continues in Settings > Providers). The choice applies from the thread's next turn through
// change_thread (docs/part2/provider-wire.md); a composer without a thread yet keeps it for start_thread.
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useClient } from "../host/HostProvider.tsx";
import { commandKeepingUncertainKey } from "../host/uncertainWrites.ts";
import { setRefusedSwitch, workspaceRefusalOfError } from "../workspace-transfer/workspaceRefusal.ts";
import { resolveModelShortName } from "@goat2/client/model-short-name";
import { driverNamedByInstance } from "@goat2/client/subagents";
import { modelSelectionsEqual } from "./modelTraits.ts";
import { useProviderEntries, useProvidersMachine } from "./context.tsx";
import { iconOf, title, titleParts } from "./view.ts";
import { driverLabel } from "./catalogMeta.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";
import type { MachineRef } from "@goat2/contracts-rs";
import { findCatalogModel, type Selection } from "./defaultSelection.ts";
import { FAINT, INK, Logo, MUTED, text } from "./ui.tsx";
import { shouldDeferProviderSwitch, type ProviderLock } from "./lock.ts";
import { useWebT, webT } from "../i18n/index.ts";
import { useDocumentListener } from "../hooks/useGlobalListener.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import { consumeEscape } from "../ui-state/escapeStack.ts";
import { AnchoredPopup } from "../popup/AnchoredPopup.tsx";
import { translateTrait } from "./ModelCatalogBadges.tsx";
import type { PersistenceChoice } from "./PersistenceToggle.tsx";
import { HintTooltip } from "../HintTooltip.tsx";
import { PROVIDERS_CHOICE, cycleSpeed, persisted, resolveEffortTrack, resolveSpeed } from "./effortModel.ts";
import { ComposerEffortPopover, ModelPicker } from "./deferredModelPicker.ts";
import { accountIndexOf } from "./accounts.ts";
import { useDefaultAccounts } from "./accountView.ts";
import { StatusDot, setupUnderWay, needsYou } from "./modelPickerStatus.tsx";
import { InfinityGlyph, SpeedGlyph } from "./composerGlyphs.tsx";
import "./composerControls.css";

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
  send: ((selection: Selection) => Promise<{ readonly ok: boolean; readonly applied?: Selection | undefined; readonly error?: { readonly message?: string; readonly details?: unknown } }>) | null,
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
    setRefusedSwitch(queueKey, null);
    const mine = ++latest.current;
    const settle = (patch: { readonly pending?: Selection; readonly error: string | null } | { readonly pending: null; readonly error: string }) =>
      setQueued((s) => (s.epoch === epoch && mine === latest.current ? { ...s, ...patch } : s));
    const next = (inflight.get(queueKey) ?? Promise.resolve(true)).then(async (tookSoFar) => {
      const r = await send(selection);
      // The chat offers the way out next to the composer; the chip only has room for the reason.
      const refusal = r.ok ? null : workspaceRefusalOfError(r.error);
      if (mine === latest.current) setRefusedSwitch(queueKey, refusal === null ? null : {
        // update_bot can return the host's sentence without the structured account id.
        refusal: { ...refusal, instanceId: refusal.instanceId ?? selection.instanceId },
        again: () => change?.(selection),
      });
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

/** The rail's effort label: the reasoning step's name ("High", "Ultracode"), a thinking switch's name while it is on,
 * or null. A choice left to the provider is silent, as every default is. */
function effortLabel(selection: Selection, m: ServerProviderModel | undefined): string | null {
  const track = resolveEffortTrack(selection, m);
  if (!track || (track.kind === "boolean" && track.index === 0)) return null;
  const step = track.steps[track.index];
  return track.kind === "boolean" ? track.label : step && step.id !== PROVIDERS_CHOICE ? step.label : null;
}

const EMPTY_SELECTION: Selection = { instanceId: "", model: "" };

export function ModelChip({ selection: selected, onChange, onSwitchNow = null, label, disabled, error, applying, handoffReady = false, switchingStopsTurn = false, scopeKey = null, locked = null, variant = "composer", popupAlign, openRequestNonce, entriesOverride, machine, onOpenProviders, lockedReason = null, persistence, accountScope = "here", deferRequest = null }: {
  /** A switch asked for outside the picker while a turn runs (the rate-limit bar): it waits here for the next turn, once per
   * object. */
  deferRequest?: Selection | null;
  /** "thread": the picker says an account other than the default applies to this thread only. */
  accountScope?: "thread" | "here";
  persistence?: PersistenceChoice | undefined;
  /** The machine `entriesOverride` came from: a provider that needs a step is set up there. Without it, the machine of the
   * page's provider context (RemoteProvidersScope, ScopedProviderEntries), which is none for this machine. */
  machine?: MachineRef | null;
  /** Runs before the picker opens Settings > Providers: a dialog over the page closes itself here. */
  onOpenProviders?: () => void;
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
  const contextMachine = useProvidersMachine();
  const listed = entriesOverride === undefined ? localEntries : entriesOverride;
  const entries = listed ?? [];
  const [open, setOpen] = useState(false);
  const [effortOpen, setEffortOpen] = useState(false);
  const effortRef = useRef<HTMLButtonElement>(null);
  const [focusEffortControl] = useState(() => (button: HTMLElement | null) => {
    if (button) queueMicrotask(() => {
      if (button.isConnected && document.activeElement === effortRef.current) button.focus();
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
  const [seenDefer, setSeenDefer] = useState(deferRequest);
  if (deferRequest !== seenDefer) {
    setSeenDefer(deferRequest);
    if (deferRequest && !off) setDeferredSelection(deferRequest);
  }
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
  // Escape closed the effort popup while a change was applied and the button was disabled: it gets the focus back once it
  // is enabled again, unless the person went elsewhere.
  const attachEffort = (button: HTMLButtonElement | null) => {
    effortRef.current = button;
    if (!button || applying || !restoreEffortFocus.current) return;
    restoreEffortFocus.current = false;
    if (document.activeElement === document.body && !off) button.focus();
  };
  const popupOpen = open || effortOpen;
  useDocumentListener("mousedown", (e) => { const target = e.target as Node; if (!ref.current?.contains(target) && !popupRef.current?.contains(target) && !effortPopupRef.current?.contains(target)) { setOpen(false); setEffortOpen(false); } }, { enabled: popupOpen });
  useDocumentListener("keydown", (e) => {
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
  }, { enabled: popupOpen });
  const entry = entries.find((e) => e.instanceId === selection.instanceId);
  const model = findCatalogModel(entry?.probe.models, selection.model);
  const short = model ? resolveModelShortName(model, entry?.driver) ?? model.name : selection.model;
  const deferredEntry = deferredSelection ? entries.find((e) => e.instanceId === deferredSelection.instanceId) : undefined;
  const deferredModel = deferredSelection ? findCatalogModel(deferredEntry?.probe.models, deferredSelection.model) : undefined;
  const deferredShort = deferredSelection
    ? (deferredModel ? resolveModelShortName(deferredModel, deferredEntry?.driver) ?? deferredModel.name : deferredSelection.model)
    : null;
  // Another account of the same provider often runs the same model, so the waiting switch names the account too.
  const deferredAccount = deferredEntry && entry && deferredEntry.driver === entry.driver && deferredEntry.driver !== "acpRegistry" ? titleParts(deferredEntry).account : null;
  const deferredName = [deferredShort, deferredAccount].filter(Boolean).join(" \u00b7 ");
  const effort = effortLabel(selection, model);
  const speed = resolveSpeed(selection, model);
  const tierChoice = speed && speed.index > 0 ? speed.choices[speed.index] : undefined;
  const driver = entry?.driver ?? driverNamedByInstance(selection.instanceId) ?? (selection.instanceId.split(/[-_:]/)[0] || "codex");
  const composer = variant === "composer";
  const bg = composer
    ? (open ? "var(--goat2-selected-strong, #E8E8E8)" : "var(--goat2-surface-muted, #F3F3F3)")
    : "var(--goat2-surface, #FFFFFF)";
  const logoSize = composer ? 13 : 16;
  const chipNeed = needsYou(entry);
  // The default account keeps the plain mark; another one carries its number, and its name joins the hint and the label.
  const owner = machine === undefined ? contextMachine : machine;
  const accountView = useDefaultAccounts({ elsewhere: entriesOverride !== undefined || owner !== null, machine: owner });
  const accountIndex = accountIndexOf(entries, selection.instanceId, accountView);
  const otherAccount = accountIndex !== undefined && accountIndex > 1 && entry ? titleParts(entry).account ?? t("providers.detail.accountN", { count: accountIndex }) : null;
  const logo = (
    <span data-model-chip-logo="" style={{ alignItems: "center", display: "flex", flexShrink: 0, height: logoSize, justifyContent: "center", position: "relative", width: logoSize }}>
      <Logo icon={entry ? iconOf(entry) : { driver }} size={logoSize} accountIndex={accountIndex} />
      {chipNeed ? <StatusDot ring={bg} need={chipNeed} underWay={setupUnderWay(entry)} /> : null}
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
  const effortText = translateTrait(effort ?? "", t);
  const shown = selected ? [...(composer ? [] : [entry ? title(entry) : driverLabel(selection.instanceId)]), short, ...(!composer && effort ? [effortText] : [])].join(" \u00b7 ") : t("welcome.defaults.chooseModel");
  // v23 rail: one phrase "⚡ <logo> <model> <effort>"; Persistent shows only ∞ in the effort slot.
  const persistent = persistence?.supported === true && persistence.enabled;
  // While a model change waits for the host, Persistence would be built from the selection before it (C-Gate P2): lock it.
  const persistenceChoice = persistence && applying ? { ...persistence, disabled: true } : persistence;
  const hasComposerEffort = composer && selected !== null && (effort !== null || persistent);
  const speedLabel = speed ? translateTrait(speed.choices[speed.index]?.label ?? "", t) : "";
  const frame = composer
    ? { alignItems: "center", ...(open ? { backgroundColor: "var(--surface-row-selected, var(--goat2-selected-strong))" } : {}), borderRadius: "calc(var(--radius-mark) + 1px)", display: "flex", gap: 5, height: 26, paddingLeft: 4, paddingRight: hasComposerEffort ? 2 : 6 } as const
    : { alignItems: "center", backgroundColor: bg, borderRadius: "calc(var(--radius-control) - 2px)", boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset", display: "flex", gap: 6, height: 30, paddingInline: 10 } as const;
  // A locked chip shows only its reason: Base UI suppresses a parent tooltip over an enabled nested trigger, so the name and
  // speed hints switch off while the chip is locked.
  return (
    <div ref={ref} data-model-chip="" data-model-chip-variant={variant} style={{ position: "relative", display: "flex", alignItems: "center", gap: composer ? 0 : 8, minWidth: 0, flexShrink: 1 }}>
      {/* The rail shows the bolt only for Fast and Ultrafast (owner 2026-12-18); Standard is set from the popover or picker. */}
      {composer && selected && speed && tierChoice ? (
        <HintTooltip label={lockedReason ? undefined : t("modelChip.speed.cycle", { speed: speedLabel })}>
          <button type="button" data-model-speed-cycle={tierChoice.level} data-model-chip-speed={tierChoice.key}
            aria-label={t("modelChip.speed.cycle", { speed: speedLabel })} disabled={off || applying}
            onClick={() => { setOpen(false); setEffortOpen(false); handlePick(cycleSpeed(selection, model)); }}>
            <SpeedGlyph level={tierChoice.level} size={13} />
          </button>
        </HintTooltip>
      ) : null}
      <HintTooltip label={lockedReason ?? undefined} describe>
        <button type="button" data-model-chip-trigger="" aria-label={t("providers.modelChip.triggerAria", { label, model: selected ? [selection.model === PROVIDERS_CHOICE ? short : selection.model, otherAccount].filter(Boolean).join(" \u00b7 ") : shown })} aria-haspopup="dialog" aria-expanded={open} disabled={off}
          onClick={() => { setEffortOpen(false); setOpen((o) => !o); }} style={{ all: "unset", cursor: off ? "default" : "pointer", opacity: off ? 0.6 : 1, display: "flex", ...shrinkBox }}>
          <span data-model-chip-frame="" style={{ ...frame, ...shrinkBox }}>
            {selected ? logo : null}<HintTooltip label={lockedReason ? undefined : composer && otherAccount ? shown + " \u00b7 " + otherAccount : shown}><span data-model-chip-label="" style={nameStyle}>{shown}</span></HintTooltip>
            {!composer && tierChoice ? <HintTooltip label={lockedReason ? undefined : tierChoice.label}><span data-model-chip-speed={tierChoice.key} style={{ color: INK, display: "flex", flexShrink: 0 }}><SpeedGlyph level={tierChoice.level} size={12} /></span></HintTooltip> : null}
          </span>
        </button>
      </HintTooltip>
      {hasComposerEffort ? (
        <>
          <HintTooltip label={applying ? t("modelChip.effort.pending") : persistent ? t("modelChip.persistent") : effortText || undefined} describe={applying === true}>
            <button ref={attachEffort} type="button" data-model-effort="" data-persistent={persistent ? "" : undefined}
              aria-label={persistent ? t("providers.modelChip.effortAria", { label, effort: t("modelChip.persistent") }) : effortText ? t("providers.modelChip.effortAria", { label, effort: effortText }) : t("providers.modelChip.effortAriaEmpty", { label })} aria-haspopup="dialog" aria-expanded={effortOpen}
              disabled={off || applying}
              onClick={() => { setOpen(false); setEffortOpen((value) => !value); }}
              style={{ opacity: off || applying ? 0.6 : 1, cursor: off || applying ? "default" : "pointer" }}>
              {persistent ? <InfinityGlyph size={15} /> : <>
                <svg data-model-effort-icon="" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ display: "none", flexShrink: 0 }}><path d="m12 14 4-4" /><path d="M3.34 19a10 10 0 1 1 17.32 0" /></svg>
                <span data-model-effort-label="">{effortText}</span>
              </>}
            </button>
          </HintTooltip>
          {effortOpen && onChange ? <AnchoredPopup anchor={effortRef} popupRef={effortPopupRef} placement={{ side: "top", align: "end", gap: 8 }} zIndex={30} data-effort-popup="">
            <ComposerEffortPopover persistence={deferredSelection ? undefined : persistenceChoice} selection={selection} model={model} modelName={short} disabled={off || applying === true}
              sliderRef={focusEffortControl} onPick={handlePick} onOpenPicker={() => { setEffortOpen(false); setOpen(true); }} />
          </AnchoredPopup> : null}
        </>
      ) : null}

      {applying ? <span role="status" style={{ ...text(12, FAINT), whiteSpace: "nowrap" }}>{t("providers.modelChip.applying")}</span> : null}
      {!applying && !error && deferredSelection && deferredShort ? (
        <span
          role="status"
          data-deferred-switch=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
            border: "1px solid var(--goat2-border, #ECECEC)",
            borderRadius: "calc(var(--radius-control) - 2px)",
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
            {t("modelChip.deferred.notice", { model: deferredName })}
          </span>
          <span aria-hidden="true" style={text(12, FAINT)}>·</span>
          <button
            type="button"
            data-deferred-switch-now=""
            aria-label={t("modelChip.deferred.switchNowAria", { model: deferredName })}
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
            aria-label={t("modelChip.deferred.cancelAria", { model: deferredName })}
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
            persistence={deferredSelection ? undefined : persistenceChoice}
            accountScope={accountScope}
            entries={entries}
            loaded={listed !== null}
            remote={entriesOverride !== undefined}
            machine={owner}
            onOpenProviders={onOpenProviders}
            selection={deferredSelection ?? selection}
            activeSelection={selection}
            width={420}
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

/**
 * The selection as it goes out (start_thread, change_thread): a model with a Fast switch states Fast, so what the host
 * stores matches what the chip shows (v1 withImplicitFastModeDefault). Unknown models pass through unchanged.
 */
export function selectionToSend(selection: Selection, entries: ReadonlyArray<ServerProviderEntry>): Selection {
  const model = findCatalogModel(entries.find((e) => e.instanceId === selection.instanceId)?.probe.models, selection.model);
  return persisted(selection, model);
}
