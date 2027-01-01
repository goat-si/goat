// Model selection, runtime mode and plan mode of a thread column (split from ThreadMode.tsx).
import { withoutPersistence } from "@goat2/client/persistence";
import { supportsProviderPlanMode } from "@goat2/client";
import { useWelcomeDefault } from "../../onboarding/useWelcomeDefault.ts";
import { createElement, useEffect, useEffectEvent, useState, type ComponentProps } from "react";
import { firstHealthyProviderSelection, useLastUsedModelSelection, writePersistedLastUsedModel } from "../../surfaces.ts";
import { useNewThreadTarget } from "../../surfaces.threadColumn.ts";
import type { MachineRef, RuntimeModeKnown } from "@goat2/contracts-rs";
import type { ThreadCard } from "../../host/wire.ts";
import { startableSelection, useThreadModelChange, type Selection } from "../../providers/ModelChip.tsx";
import { onDefaultAccount, takenForThread } from "../../providers/newChatAccount.ts";
import { isPaused } from "../../providers/accounts.ts";
import { useProviderLock } from "../../providers/lock.ts";
import { useDefaultAccounts } from "../../providers/accountView.ts";
import { ThreadRateLimitRecovery } from "../../providers/deferredRateLimitRecovery.ts";
import type { StatusBanners } from "../StatusBanners.tsx";
import { interactionModeAvailable } from "../planMode.ts";
import { selectionForMachine } from "../newThreadRemote.ts";
import type { ThreadColumnRun, ThreadMachineArg, ThreadProviderEntries } from "./threadColumnHelpers.ts";

/** The model shown and chosen in a thread column: an open thread's model change, or a new thread's pick. */
export function useThreadModelSelection({ card, newTarget, providerEntries }: {
  readonly card: ThreadCard | null;
  readonly newTarget: ReturnType<typeof useNewThreadTarget>;
  readonly providerEntries: ThreadProviderEntries;
}) {
  const modelChange = useThreadModelChange(card?.id ?? null, card?.engine.modelSelection, card?.machine);
  // Gap G9 / G16: once the thread has started, its provider is locked unless the host advertises `providerHandoff: true`
  // and both providers support context handoff; a new thread picks freely.
  const providerLock = useProviderLock(card);
  // NEW-CHAT-MODEL-01: pre-select last-used model/effort on New Chat (falling back to welcome default or first healthy provider).
  const [pickedNewSelection, setPickedNewSelection] = useState<{ machine: string; selection: Selection } | null>(null);
  const selectionMachine = JSON.stringify([newTarget.selectionMachineKey, newTarget.projectId]);
  const setNewSelection = (selection: Selection | null) => {
    setPickedNewSelection(selection ? { machine: selectionMachine, selection } : null);
    if (selection && !newTarget.machine) writePersistedLastUsedModel(selection);
  };
  const lastUsedModel = useLastUsedModelSelection();
  const welcome = useWelcomeDefault();
  const savedDefault = welcome ? withoutPersistence(welcome) : null;
  const targetMachine = (card ? card.machine : newTarget.machine) ?? null;
  // The last-used model may have run on an account picked for one thread only; a new chat starts on the default account
  // of the target machine (local or remote). The default chosen at setup names its account on purpose on this machine.
  const accountView = useDefaultAccounts({ elsewhere: targetMachine !== null, machine: targetMachine });
  const canUse = (s: Selection | null): s is Selection => {
    if (!s) return false;
    if (providerEntries === null) return !newTarget.machine;
    if (!startableSelection(s, providerEntries, null).ok) return false;
    const entry = providerEntries.find((e) => e.instanceId === s.instanceId);
    return entry !== undefined && !isPaused(entry, accountView);
  };
  const onDefault = (s: Selection) => onDefaultAccount(s, providerEntries, accountView);
  const newChatFallback: Selection | null = newTarget.machine && providerEntries === null
    ? null
    : canUse(lastUsedModel)
      ? onDefault(lastUsedModel)
      : canUse(savedDefault)
        ? (newTarget.machine ? onDefault(savedDefault) : savedDefault)
        : firstHealthyProviderSelection(providerEntries, accountView, lastUsedModel?.instanceId ?? null);
  const effectivePicked =
    pickedNewSelection && pickedNewSelection.machine !== selectionMachine
      ? canUse(pickedNewSelection.selection)
        ? { machine: pickedNewSelection.machine, selection: onDefault(pickedNewSelection.selection) }
        : null
      : pickedNewSelection;
  const newSelection =
    selectionForMachine(effectivePicked, selectionMachine, providerEntries, !card && newTarget.machine !== null, newChatFallback) ??
    (newTarget.machine ? null : newChatFallback);
  const displayedSelection = card ? modelChange.selection ?? card.engine.modelSelection : newSelection;
  // New chats start from the model an open thread uses, but not on a costly account that was taken for that thread.
  const rememberFromThread = (used: Selection) => {
    if (card && !card.machine && !takenForThread(providerEntries, used.instanceId, accountView)) writePersistedLastUsedModel(used);
  };
  const handleThreadModelChange = modelChange.change
    ? (next: Selection) => {
        rememberFromThread(next);
        modelChange.change?.(next);
      }
    : null;
  return { modelChange, providerLock, setNewSelection, newSelection, displayedSelection, handleThreadModelChange, rememberFromThread, usageMachine: targetMachine };
}

/** The model change a person can make in the composer, and the rate-limit bar, which makes the same change to another
 * account. "change" is one value for both, so renderRateLimit stays the same while text streams. */
export function useThreadModelPick({ change, locked, selection, entries, threadId, machine, running }: {
  readonly change: ((selection: Selection) => void) | null;
  /** The model cannot change now: Persistent keeps it while a turn runs. */
  readonly locked: boolean;
  readonly selection: Selection | null;
  readonly entries: ThreadProviderEntries;
  readonly threadId: string | null;
  readonly machine: MachineRef | null;
  readonly running: boolean;
}) {
  // A switch chosen in the bar while a turn runs: the model chip holds it until the turn ends.
  const [accountSwitch, setAccountSwitch] = useState<Selection | null>(null);
  const onChange = locked ? null : change;
  const renderRateLimit: ComponentProps<typeof StatusBanners>["renderRateLimit"] = (item, openPicker) => createElement(ThreadRateLimitRecovery, {
    label: item.label, detail: item.detail, selection, entries, threadId, machine, running, onDefer: setAccountSwitch, onChange, onOtherProvider: openPicker,
  });
  return { pickModel: change, modelLocked: locked, accountSwitch, renderRateLimit };
}

/** Runtime mode and plan mode of a thread column: a new thread's choice, or an open thread's mode applied from its next turn. */
export function useThreadModes({ card, newTarget, setNewSelection, run, threadMachine, providerEntries, displayedSelection }: {
  readonly card: ThreadCard | null;
  readonly newTarget: ReturnType<typeof useNewThreadTarget>;
  readonly setNewSelection: (selection: Selection | null) => void;
  readonly run: ThreadColumnRun;
  readonly threadMachine: ThreadMachineArg;
  readonly providerEntries: ThreadProviderEntries;
  readonly displayedSelection: Selection | null | undefined;
}) {
  // The new thread's project (v1 draft hero): its folder is start_thread's cwd, and choosing it applies its default model
  // as v1 applies project defaults to a fresh draft.
  const applyProjectModel = useEffectEvent(() => {
    const m = newTarget.modelSelection;
    if (m) setNewSelection(withoutPersistence({ instanceId: m.instanceId, model: m.model, ...(m.options ? { options: m.options.map((o) => ({ id: o.id, value: o.value })) } : {}) }));
  });
  // Keyed by value (project + default), so a re-sent projects frame keeps a model the person picked.
  useEffect(() => {
    applyProjectModel();
  }, [newTarget.modelKey]);
  // Runtime mode (v1 ComposerFooterModeControls): a new thread starts in Full access (owner 2026-11-29, goat2 2bcd4d9);
  // an open thread shows its own mode, and a change applies from its next turn (change_thread runtimeMode).
  const [newRuntimeMode, setNewRuntimeMode] = useState<RuntimeModeKnown>("full-access");
  const [modePending, setModePending] = useState<{ threadId: string; mode: RuntimeModeKnown } | null>(null);
  const cardMode = card?.engine.runtimeMode;
  // A pending change ends once the card shows it (or another thread is open): settled during render.
  if (modePending && (modePending.threadId !== card?.id || modePending.mode === cardMode)) setModePending(null);
  const runtimeMode = card ? (modePending?.threadId === card.id ? modePending.mode : card.engine.runtimeMode) : newRuntimeMode;
  const changeRuntimeMode = (mode: RuntimeModeKnown) => {
    if (!card) { setNewRuntimeMode(mode); return; }
    if (mode === runtimeMode) return;
    const threadId = card.id;
    setModePending({ threadId, mode });
    void run({ type: "change_thread", threadId, runtimeMode: mode, ...threadMachine }).then((r) => {
      if (!r.ok) setModePending((p) => (p?.threadId === threadId && p.mode === mode ? null : p));
    });
  };
  const [newInteractionMode, setNewInteractionMode] = useState<"default" | "plan">("default");
  const [interactionPending, setInteractionPending] = useState<{ threadId: string; mode: "default" | "plan" } | null>(null);
  const effectiveCardMode = card?.interactionMode === "plan" ? "plan" : "default";
  // ratchet-allow react-effect-hooks -- Clear optimistic state when the host acknowledges the mode or the thread changes.
  useEffect(() => {
    if (interactionPending && (interactionPending.threadId !== card?.id || interactionPending.mode === effectiveCardMode)) setInteractionPending(null);
  }, [interactionPending, card?.id, effectiveCardMode]);
  const planModeEnabled = interactionModeAvailable({
    bot: card?.kind === "bot",
    remote: Boolean(card ? card.machine : newTarget.machine),
    supported: supportsProviderPlanMode(providerEntries?.find((p) => p.instanceId === displayedSelection?.instanceId)),
  });
  const interactionMode = !planModeEnabled ? "default" : card
    ? (interactionPending?.threadId === card.id ? interactionPending.mode : effectiveCardMode)
    : newInteractionMode;
  const changeInteractionMode = (mode: "default" | "plan") => {
    if (!planModeEnabled) return;
    if (!card) { setNewInteractionMode(mode); return; }
    if (mode === interactionMode) return;
    const threadId = card.id;
    setInteractionPending({ threadId, mode });
    void run({ type: "change_thread", threadId, interactionMode: mode, ...threadMachine }).then((r) => {
      if (!r.ok) setInteractionPending((p) => p?.threadId === threadId && p.mode === mode ? null : p);
    });
  };
  return { newRuntimeMode, runtimeMode, changeRuntimeMode, newInteractionMode, planModeEnabled, interactionMode, changeInteractionMode };
}
