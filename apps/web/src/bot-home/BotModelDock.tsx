import { botCanSend, botSendTarget } from "./poolMainBot.ts";
// S5c-C2 (Clean-Slate Bot PRD v3 §2.4 B1-B3): the inline dock above a bot's composer when its model cannot run or its
// machine is away, and the caption under a reply saying what it ran on. Wire facts come from S5c-C1b only
// (run.finished.modelUnavailable with its resend hold, CommandError.details on a refused send, run.accepted.actualExecution,
// host_status.botModelPolicy); a host without the policy sends none of them and nothing shows. The dock names one cause
// with one action, never sends the draft by itself (B2: checking and an offline machine hold it in the box), and a
// one-reply model goes out as send_input.modelOverride with a new clientRequestId: the bot's profile and its thread's
// model are never changed here.
import { useState, type ReactNode } from "react";
import {
  botApprovedFallbacks,
  confirmedExecution,
  modelDockPlan,
  policyThreadFacts,
  replyModelOverride,
  replyOverrideCandidates,
  type LogLine,
  type MachineRef,
  type ModelDockAction,
  type ModelDockCause,
  type ModelSelection,
  type PolicyModelUnavailable,
  type ServerProviderEntry,
} from "@goat2/contracts-rs";
import { useClient, useHostSelector, useMachineOpenState } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import type { OutboxEntry } from "../host/outbox.ts";
import type { BotRowData } from "../host/store.ts";
import type { InputModeKnown } from "../host/wire.ts";
import { useBotModelPolicySupported } from "../host/botModelPolicyCapability.ts";
import { t, type WebLocale } from "../i18n/index.ts";
import type { TimestampFormat } from "@goat2/contracts/settings";
import { useClientSettings } from "../hooks/useSettings";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";
import { useProviderEntries } from "../providers/context.tsx";
import { openProviders } from "../providers/navigation.ts";
import { Button, FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { fleetMachineState } from "@goat2/client";
import { useFleetLoad } from "../surfaces.ts";
import { webModelDockActionLabel, webModelDockText, webReplyCaptionAriaPrefix, webReplyFallbackLabel, webReplyOverrideModelLabel } from "./botModelDockCopy.ts";
import { FallbackChipGlyph, MachineChipGlyph, ModelChipGlyph, StatusAlertGlyph, StatusCheckingGlyph } from "./BotSvgChips.tsx";

const OFFLINE_STATES = new Set(["offline", "goat_off", "switched_off"]);
const NO_CAPTIONS: ReadonlyMap<string, ReactNode> = new Map();

function formatChecked(iso: string | null | undefined, locale: WebLocale, timestampFormat: TimestampFormat): string | null {
  if (!iso) return null;
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return null;
  return uiDateTimeFormat({ month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }, locale, timestampFormat).format(at);
}

const providerName = (entries: ReadonlyArray<ServerProviderEntry> | null, instanceId: string): string => {
  const entry = entries?.find((e) => e.instanceId === instanceId);
  return entry?.displayName?.trim() || entry?.accountName?.trim() || instanceId;
};

const modelName = (entries: ReadonlyArray<ServerProviderEntry> | null, s: ModelSelection): string =>
  entries?.find((e) => e.instanceId === s.instanceId)?.probe.models.find((m) => m.slug === s.model)?.name?.trim() || s.model;

/** A refusal and where it came from: a refused send still in the outbox, or a run held behind its resend request. */
type RefusalSource =
  | { readonly kind: "outbox"; readonly entry: OutboxEntry; readonly unavailable: PolicyModelUnavailable }
  | {
      readonly kind: "run";
      readonly unavailable: PolicyModelUnavailable;
      readonly requestId: string | null;
      readonly text: string;
      readonly resendable: boolean;
    };

export interface BotModelDockArgs {
  readonly bot: BotRowData;
  readonly lines: ReadonlyArray<LogLine> | undefined;
  /** This bot's outbox entries (BotChat's filtered list). */
  readonly outbox: ReadonlyArray<OutboxEntry>;
  readonly locale: WebLocale;
  /** The send mode a new message to this bot takes now. */
  readonly mode: InputModeKnown;
  readonly onOpenModelPicker: () => void;
  readonly onOpenBotSettings?: (() => void) | undefined;
  readonly onOpenProviderSettings?: ((instanceId: string) => void) | undefined;
}

export interface BotModelDockState {
  /** The dock above the composer, or null when nothing is wrong. */
  readonly element: ReactNode;
  /** True while the composer must keep its draft (checking, or the bot's machine is offline). */
  readonly holdsDraft: boolean;
  /** Caption under the last reply of each run whose actualExecution confirms something, by assistant item id. */
  readonly captions: ReadonlyMap<string, ReactNode>;
}

export function useBotModelDock(args: BotModelDockArgs): BotModelDockState {
  const { bot, lines, outbox, locale, mode } = args;
  const client = useClient();
  const supported = useBotModelPolicySupported(client);
  const providers = useProviderEntries();
  const profile = useHostSelector((s) => bot.poolProfile ?? s.state.bots[bot.botId] ?? null, Object.is);
  const connected = useHostSelector((s) => s.connection === "open", Object.is);
  const facts = policyThreadFacts(lines);
  const machine: MachineRef | null = bot.card?.machine ?? null;
  const needsMachineNames = [...facts.executions.values()].some((e) => e.machine.status === "confirmed" && e.machine.value !== machine?.nodeId);
  const fleet = useFleetLoad(machine !== null || needsMachineNames);
  const opening = useMachineOpenState(machine?.nodeId ?? null);
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const [pick, setPick] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const fleetMachine = machine ? fleet.snapshot?.machines.find((m) => m.status.machine.nodeId === machine.nodeId) ?? null : null;
  const outboxRefusal = [...outbox].reverse().find((e) => e.status === "failed" && e.modelUnavailable);
  const refusal: RefusalSource | null = outboxRefusal?.modelUnavailable
    ? { kind: "outbox", entry: outboxRefusal, unavailable: outboxRefusal.modelUnavailable }
    : facts.refusal
      ? {
          kind: "run",
          unavailable: facts.refusal.unavailable,
          requestId: facts.refusal.requestId,
          text: facts.refusal.inputs.map((i) => i.text).join("\n\n"),
          resendable: facts.refusal.inputs.length > 0 && facts.refusal.inputs.every((i) => !i.extras && i.text.trim().length > 0),
        }
      : null;

  let cause: ModelDockCause | null = null;
  const pinnedState = fleetMachine ? fleetMachineState(fleetMachine.status) : undefined;
  // Switched Off here (#4778) wins over an open in flight: no open can reach it, so the dock never shows Check again.
  if (machine && connected && pinnedState === "switched_off") {
    cause = { kind: "machine_offline", machineName: machine.name || null, lastCheckedAt: fleetMachine?.status.lastSeenAt ?? null };
  } else if (machine && connected && opening.status === "opening") {
    cause = { kind: "checking" };
  } else if (machine && connected && fleetMachine && pinnedState !== undefined && OFFLINE_STATES.has(pinnedState)) {
    cause = { kind: "machine_offline", machineName: machine.name || null, lastCheckedAt: fleetMachine.status.lastSeenAt ?? null };
  } else if (refusal) {
    cause = { kind: "refusal", unavailable: refusal.unavailable };
  }

  const captions = replyCaptions(facts, providers, (nodeId) => machineLabel(nodeId, machine, fleet.snapshot), locale);
  if (cause === null) return { element: null, holdsDraft: false, captions };

  const unavailable = cause.kind === "refusal" ? cause.unavailable : null;
  const catalog = unavailable ? providers?.find((e) => e.instanceId === unavailable.selection.instanceId)?.probe.models.map((m) => m.slug) ?? [] : [];
  const candidates = unavailable ? replyOverrideCandidates(unavailable, botApprovedFallbacks(profile), catalog) : [];
  const resendable = refusal?.kind === "outbox" || (refusal?.kind === "run" && refusal.resendable);
  const canOverride = supported === true && resendable && candidates.length > 0;
  const plan = modelDockPlan(cause, { canOverride, hasMachine: machine !== null });
  // Switched Off here (#4778): this host keeps no link to the machine, so Reconnect cannot reach it; the person switches
  // it on in Settings > Machines. The draft stays held like any other unreachable machine.
  const switchedOff = cause.kind === "machine_offline" && pinnedState === "switched_off";
  const chosen = candidates[Math.min(pick, candidates.length - 1)] ?? null;
  const target = botSendTarget(bot);
  const threadProvider = bot.card?.engine.modelSelection.instanceId ?? unavailable?.selection.instanceId ?? "";

  const run = async (work: () => Promise<string | null>) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const problem = await work();
      if (problem) setError(problem);
    } catch (error) {
      setBusy(false);
      throw error;
    }
    setBusy(false);
  };
  const resolveHold = (outcome: "resend" | "dropped") => async (): Promise<string | null> => {
    if (refusal?.kind !== "run" || !refusal.requestId || !bot.threadId) return null;
    const r = await client.command({ type: "resolve_request", threadId: bot.threadId, requestId: refusal.requestId, outcome, ...(machine ? { machine } : {}) } as Parameters<HostClient["command"]>[0]);
    return r.ok ? null : (r.error?.message ? localizeHostError(r.error.message, locale) : t("botHome.modelDock.error.hostRefused", undefined, locale));
  };
  const useForReply = async (): Promise<string | null> => {
    if (!chosen || !refusal || supported !== true) return null;
    const override = replyModelOverride(chosen, threadProvider);
    // Another provider than the thread's needs one_reply consent, which this host refuses today
    // (cross_provider_unsupported): say so instead of sending a request bound to fail.
    if (!override) return t("botHome.modelDock.error.crossProvider", undefined, locale);
    if (refusal.kind === "outbox") {
      const e = refusal.entry;
      client.discard(e.clientRequestId);
      client.sendMessage(target, e.text, e.mode, e.attachments, e.contextRecords, override);
      return null;
    }
    const dropped = await resolveHold("dropped")();
    if (dropped || !botCanSend(client, bot)) return dropped;
    client.sendMessage(target, refusal.text, mode, undefined, undefined, override);
    return null;
  };
  const act = (action: ModelDockAction) => {
    if (!botCanSend(client, bot)) return;
    switch (action) {
      case "sign_in":
      case "setup_guide": {
        const instanceId = unavailable?.selection.instanceId ?? threadProvider;
        if (args.onOpenProviderSettings) args.onOpenProviderSettings(instanceId);
        else openProviders({ instanceId, scopeMachine: machine?.nodeId ?? null });
        return;
      }
      case "view_models":
      case "choose_chat_model":
        args.onOpenModelPicker();
        return;
      case "bot_settings":
        args.onOpenBotSettings?.();
        return;
      case "reconnect_machine":
        if (machine) void run(async () => { const r = await client.openMachine(machine); return r.ok ? null : (r.error?.message ? localizeHostError(r.error.message, locale) : null); });
        return;
      case "check_again":
        if (refusal?.kind === "run" && refusal.requestId) void run(resolveHold("resend"));
        // A refused send in the outbox (nothing was written): the same message again as a new send, so the host checks
        // anew instead of answering a reused clientRequestId with its earlier refusal.
        else if (refusal?.kind === "outbox") {
          const e = refusal.entry;
          client.discard(e.clientRequestId);
          client.sendMessage(target, e.text, e.mode, e.attachments, e.contextRecords, e.modelOverride);
        }
        else if (machine) void run(async () => { const r = await client.openMachine(machine); return r.ok ? null : (r.error?.message ? localizeHostError(r.error.message, locale) : null); });
        return;
      case "use_for_reply":
        void run(useForReply);
        return;
    }
  };
  // An action this surface cannot take is not offered.
  const available = (a: ModelDockAction | null): ModelDockAction | null => {
    if (a === "bot_settings" && !args.onOpenBotSettings) return null;
    if (a === "check_again" && !(refusal?.kind === "run" && refusal.requestId) && refusal?.kind !== "outbox" && !machine) return null;
    return a;
  };
  const primary = switchedOff ? null : available(plan.primary);
  const secondary = available(plan.secondary);
  const facts2 = {
    provider: unavailable ? providerName(providers, unavailable.selection.instanceId) : providerName(providers, threadProvider),
    model: unavailable ? modelName(providers, unavailable.selection) : "",
    options: unavailable?.unsupportedOptions?.join(", ") ?? "",
    machine: machine?.name || null,
    lastChecked: formatChecked(cause.kind === "machine_offline" ? cause.lastCheckedAt : unavailable?.checkedAt, locale, timestampFormat),
  };
  const copy = switchedOff
    ? {
        title: t("botHome.modelDock.switchedOffTitle", { machine: machine?.name || fleetMachine?.status.machine.name || machine?.nodeId || "" }, locale),
        detail: t("botHome.modelDock.switchedOffDetail", undefined, locale),
      }
    : webModelDockText(plan.variant, facts2, locale);
  const checking = plan.variant === "checking" || plan.variant === "unknown";
  const dockIcon =
    plan.variant === "machine_offline" ? (
      <MachineChipGlyph size={16} />
    ) : checking ? (
      <StatusCheckingGlyph size={16} />
    ) : (
      <StatusAlertGlyph size={16} />
    );
  const element = (
    <div data-composer-lane="" style={{ paddingBottom: 8 }}><div data-bot-model-dock="" data-variant={plan.variant} data-switched-off={switchedOff ? "" : undefined} role={checking ? "status" : "alert"} aria-live="polite"
      aria-busy={checking || busy ? "true" : undefined}
      style={{ alignItems: "center", backgroundColor: "var(--surface-code-well, var(--goat2-surface-subtle, #F7F7F8))", border: "1px solid var(--border-subtle, var(--goat2-border, #ECECEE))", borderRadius: "var(--radius-card)", boxSizing: "border-box", display: "flex", flexWrap: "wrap", gap: 10, justifyContent: "space-between", padding: "10px 14px" }}>
      <div style={{ alignItems: "flex-start", display: "flex", flex: "1 1 220px", gap: 8, minWidth: 0 }}>
        <span data-model-dock-icon="" style={{ alignItems: "center", color: MUTED, display: "inline-flex", flexShrink: 0, marginTop: 1 }}>{dockIcon}</span>
        <div style={{ display: "flex", flex: 1, flexDirection: "column", gap: 2, minWidth: 0 }}>
          <div data-model-dock-title="" style={text(13, INK, 500)}>{copy.title}</div>
          {copy.detail ? <div data-model-dock-detail="" style={text(12, MUTED)}>{copy.detail}</div> : null}
          {error ? <div role="alert" data-model-dock-error="" style={text(12, MUTED)}>{error}</div> : null}
        </div>
      </div>
      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 6 }}>
        {primary === "use_for_reply" && candidates.length > 1 ? (
          <select className="goat2-select" aria-label={webReplyOverrideModelLabel(locale)} data-model-dock-pick="" value={String(Math.min(pick, candidates.length - 1))} disabled={busy}
            onChange={(e) => setPick(Number(e.target.value))}
            style={{ ...text(12, INK, 500), backgroundColor: "var(--goat2-surface-subtle, #F7F7F8)", border: "1px solid var(--goat2-input-border, #DFDFDF)", borderRadius: "calc(var(--radius-mark) + 1px)", height: 28, maxWidth: 180, padding: "0 28px 0 8px" }}>
            {candidates.map((c, i) => <option key={i} value={String(i)}>{modelName(providers, c)}</option>)}
          </select>
        ) : primary === "use_for_reply" && chosen ? (
          <span data-model-dock-pick-label="" style={text(12, MUTED)}>{modelName(providers, chosen)}</span>
        ) : null}
        {secondary ? <span data-model-dock-secondary=""><Button onClick={() => act(secondary)} disabled={busy}>{webModelDockActionLabel(secondary, locale)}</Button></span> : null}
        {primary ? <span data-model-dock-primary=""><Button primary onClick={() => act(primary)} disabled={busy}>{webModelDockActionLabel(primary, locale)}</Button></span> : null}
      </div>
    </div></div>
  );
  return { element, holdsDraft: plan.holdsDraft, captions };
}

function machineLabel(nodeId: string, machine: MachineRef | null, snapshot: ReturnType<typeof useFleetLoad>["snapshot"]): string {
  if (machine?.nodeId === nodeId && machine.name.trim()) return machine.name;
  const fleetName = snapshot?.machines.find((m) => m.status.machine.nodeId === nodeId)?.status.machine.name?.trim();
  if (fleetName) return fleetName;
  const local = findLocalFleetMachine(snapshot);
  return local?.status.machine.nodeId === nodeId && local.status.machine.name.trim() ? local.status.machine.name : nodeId;
}

export interface ExecutionChipItem {
  readonly kind: "model" | "provider" | "machine" | "fallback";
  readonly label: string;
}

function executionChipItems(
  execution: Parameters<typeof confirmedExecution>[0],
  providers: ReadonlyArray<ServerProviderEntry> | null,
  machine: (nodeId: string) => string,
  locale: WebLocale,
): ExecutionChipItem[] {
  const c = confirmedExecution(execution);
  const items: ExecutionChipItem[] = [];
  if (c.model !== null) items.push({ kind: "model", label: c.model });
  else if (c.provider !== null) items.push({ kind: "provider", label: providerName(providers, c.provider) });
  if (c.machine !== null) items.push({ kind: "machine", label: machine(c.machine) });
  if (c.fallback !== null) items.push({ kind: "fallback", label: webReplyFallbackLabel(c.fallback, locale) });
  return items;
}

function replyCaptions(
  facts: ReturnType<typeof policyThreadFacts>,
  providers: ReadonlyArray<ServerProviderEntry> | null,
  machine: (nodeId: string) => string,
  locale: WebLocale,
): ReadonlyMap<string, ReactNode> {
  if (facts.executions.size === 0) return NO_CAPTIONS;
  const out = new Map<string, ReactNode>();
  for (const [runId, execution] of facts.executions) {
    const itemId = facts.lastReplyByRun.get(runId);
    if (!itemId) continue;
    const items = executionChipItems(execution, providers, machine, locale);
    if (items.length === 0) continue;
    out.set(itemId, <ReplyExecutionCaption items={items} locale={locale} />);
  }
  return out;
}

function executionChipGlyph(kind: ExecutionChipItem["kind"]): ReactNode {
  switch (kind) {
    case "model":
    case "provider":
      return <ModelChipGlyph size={14} />;
    case "machine":
      return <MachineChipGlyph size={14} />;
    case "fallback":
      return <FallbackChipGlyph size={14} />;
  }
}

/** Confirmed execution provenance under a bot reply: hairline monochrome SVG micro-chips, strictly confirmed facts only. */
export function ReplyExecutionCaption({
  parts,
  items,
  locale,
}: {
  readonly parts?: ReadonlyArray<string>;
  readonly items?: ReadonlyArray<ExecutionChipItem>;
  readonly locale: WebLocale;
}): ReactNode {
  const resolved: ReadonlyArray<ExecutionChipItem> =
    items && items.length > 0
      ? items
      : (parts ?? []).map((label, index) => ({ kind: index === 0 ? "model" : index === 1 ? "machine" : "fallback", label }));
  const line = resolved.map((item) => item.label).join(" · ");
  return (
    <div
      data-reply-execution=""
      className="bot-execution-chips"
      aria-label={webReplyCaptionAriaPrefix(locale) + ": " + line}
      style={{ color: FAINT }}
    >
      {resolved.map((item, index) => (
        <span key={`${item.kind}-${index}`} style={{ display: "contents" }}>
          {index > 0 ? <span className="bot-chip-sep" aria-hidden="true"> · </span> : null}
          <span className="bot-meta-chip" data-execution-chip={item.kind}>
            <span className="bot-chip-icon">{executionChipGlyph(item.kind)}</span>
            <span>{item.label}</span>
          </span>
        </span>
      ))}
    </div>
  );
}
