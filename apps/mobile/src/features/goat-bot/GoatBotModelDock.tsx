// S5c-C2 (PRD v3 §2.4 B1-B3) on the phone: the inline dock above a bot's message box and the caption under its replies.
// One verified cause, one action: a sign-in or setup goes to Provider accounts, a model that cannot run offers one reply
// on another model of the same provider (send_input.modelOverride, never a change to the bot or its thread), a member
// bot's machine that is away keeps its pin and offers Reconnect, and while it checks nothing leaves the box. The causes
// come from S5c-C1b (run.finished.modelUnavailable with its resend hold, run.accepted.actualExecution) and from the
// app's own connection state; nothing here guesses a cause or promises a send that is not queued anywhere.
import { replyOverrideClientRequestId } from "@goat2/client-runtime/goatBot";
import {
  confirmedExecution,
  executionCaptionParts,
  modelDockActionLabel,
  modelDockPlan,
  modelDockText,
  replyCaptionAriaPrefix,
  replyFallbackLabel,
  replyOverrideCandidates,
  replyOverrideModelLabel,
  type ModelDockAction,
  type ModelDockCause,
  type ModelDockLocale,
  type PolicyApprovedFallback,
  type PolicyModelSelection,
  type PolicyThreadFacts,
} from "@goat2/client/bot-model-policy";
import { useState, type ReactNode } from "react";
import { Pressable, Text, View } from "react-native";

import {
  MobileBotMetaChip,
  MobileBotSvgIcon,
  type MobileBotSvgIconName,
} from "./MobileBotSvgChips";
import type { MobileBotModelPolicy } from "./useMobileBotModelPolicy";

function dockStateGlyph(variant: ReturnType<typeof modelDockPlan>["variant"]): {
  readonly icon: MobileBotSvgIconName;
  readonly colorClassName: string;
} {
  if (variant === "checking" || variant === "unknown") {
    return { icon: "refresh", colorClassName: "accent-icon-muted" };
  }
  if (variant === "machine_offline") {
    return { icon: "wifi-off", colorClassName: "accent-warning-foreground" };
  }
  return { icon: "alert-circle", colorClassName: "accent-warning-foreground" };
}

export const mobileDockLocale = (formattingLocale: string): ModelDockLocale =>
  formattingLocale.toLowerCase().startsWith("ko") ? "ko" : "en";

export interface ProviderCatalog {
  readonly name: (instanceId: string) => string;
  readonly modelName: (selection: PolicyModelSelection) => string;
  readonly models: (instanceId: string) => ReadonlyArray<string>;
}

export interface GoatBotModelDockInput {
  readonly policy: MobileBotModelPolicy;
  readonly threadId: string | null;
  /** A member bot's pinned machine (its environment) when the app knows it is away or still connecting. */
  readonly machine: { readonly name: string | null; readonly state: "offline" | "connecting" } | null;
  readonly approvedFallbacks: ReadonlyArray<PolicyApprovedFallback>;
  readonly catalog: ProviderCatalog;
  readonly locale: ModelDockLocale;
  readonly onReconnect: () => void;
  readonly onOpenProviderSettings: (instanceId: string) => void;
  readonly onOpenBotSettings: () => void;
}

export interface GoatBotModelDockState {
  readonly dock: ReactNode;
  readonly holdsDraft: boolean;
}

export function useGoatBotModelDock(input: GoatBotModelDockInput): GoatBotModelDockState {
  const { policy, threadId, machine, locale, catalog } = input;
  const [pick, setPick] = useState(0);
  // The refused run whose one-reply attempt already went out, and its model: later tries repeat that model only.
  const [attempted, setAttempted] = useState<{ readonly runId: string; readonly selection: PolicyModelSelection } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const refusal = policy.facts.refusal;
  const cause: ModelDockCause | null =
    machine?.state === "connecting"
      ? { kind: "checking" }
      : machine?.state === "offline"
        ? { kind: "machine_offline", machineName: machine.name, lastCheckedAt: null }
        : refusal
          ? { kind: "refusal", unavailable: refusal.unavailable }
          : null;
  if (cause === null) return { dock: null, holdsDraft: false };
  const unavailable = cause.kind === "refusal" ? cause.unavailable : null;
  const candidates = unavailable ? replyOverrideCandidates(unavailable, input.approvedFallbacks, catalog.models(unavailable.selection.instanceId)) : [];
  const resendable = refusal !== null && refusal.inputs.length > 0 && refusal.inputs.every((i) => !i.extras && i.text.trim().length > 0);
  const canOverride = policy.supported === true && resendable && candidates.length > 0 && threadId !== null;
  const plan = modelDockPlan(cause, { canOverride, hasMachine: machine !== null });
  const locked = attempted !== null && refusal !== null && attempted.runId === refusal.runId ? attempted.selection : null;
  const lockedIndex = locked ? candidates.findIndex((c) => c.instanceId === locked.instanceId && c.model === locked.model && JSON.stringify(c.options ?? []) === JSON.stringify(locked.options ?? [])) : -1;
  const chosen = locked ? (candidates[lockedIndex] ?? locked) : (candidates[Math.min(pick, candidates.length - 1)] ?? null);
  const run = (work: () => Promise<{ ok: boolean; message?: string }>) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    void work()
      .then((r) => { if (!r.ok) setError(r.message ?? null); })
      .finally(() => setBusy(false));
  };
  const act = (action: ModelDockAction) => {
    switch (action) {
      case "sign_in":
      case "setup_guide":
        input.onOpenProviderSettings(unavailable?.selection.instanceId ?? "");
        return;
      case "view_models":
      case "choose_chat_model":
      case "bot_settings":
        input.onOpenBotSettings();
        return;
      case "reconnect_machine":
        input.onReconnect();
        return;
      case "check_again":
        if (refusal?.requestId && threadId) run(() => policy.resend(threadId, refusal.requestId ?? ""));
        else input.onReconnect();
        return;
      case "use_for_reply":
        if (!chosen || !refusal || !threadId) return;
        setAttempted({ runId: refusal.runId, selection: chosen });
        run(() => policy.replyOverride({
          threadId,
          text: refusal.inputs.map((i) => i.text).join("\n\n"),
          selection: chosen,
          threadProvider: refusal.unavailable.selection.instanceId,
          requestId: refusal.requestId,
          // One id per refused run, whatever the model: a retry is deduplicated by the host, and another model under it
          // is refused (idempotency_conflict), so the held text is never queued twice.
          clientRequestId: replyOverrideClientRequestId(refusal.runId),
        }));
        return;
    }
  };
  const copy = modelDockText(plan.variant, {
    provider: unavailable ? catalog.name(unavailable.selection.instanceId) : "",
    model: unavailable ? catalog.modelName(unavailable.selection) : "",
    options: unavailable?.unsupportedOptions?.join(", ") ?? "",
    machine: machine?.name ?? null,
    lastChecked: null,
  }, locale);
  const checking = plan.variant === "checking" || plan.variant === "unknown";
  const glyph = dockStateGlyph(plan.variant);
  const button = (action: ModelDockAction, primary: boolean) => (
    <Pressable
      key={action}
      accessibilityRole="button"
      accessibilityState={{ disabled: busy }}
      disabled={busy}
      onPress={() => act(action)}
      testID={primary ? "goat-bot-model-dock-primary" : "goat-bot-model-dock-secondary"}
      className="min-h-[44px] justify-center rounded-full border border-border bg-grouped-card px-3.5 py-2 active:opacity-75"
    >
      <Text className={primary ? "text-sm font-semibold text-foreground" : "text-sm text-foreground"}>
        {modelDockActionLabel(action, locale)}
      </Text>
    </Pressable>
  );
  const dock = (
    <View
      testID="goat-bot-model-dock"
      accessibilityRole={checking ? undefined : "alert"}
      accessibilityLiveRegion="polite"
      accessibilityState={{ busy: checking || busy }}
      className="gap-2 rounded-2xl border border-border bg-card-alt px-3 py-3"
    >
      <View className="gap-1">
        <View className="flex-row items-center gap-2">
          <MobileBotSvgIcon
            name={glyph.icon}
            size={16}
            colorClassName={glyph.colorClassName}
            testID="goat-bot-model-dock-icon"
          />
          <Text testID="goat-bot-model-dock-title" className="flex-1 text-sm font-semibold text-foreground">
            {copy.title}
          </Text>
        </View>
        {copy.detail ? <Text className="text-sm text-foreground-muted">{copy.detail}</Text> : null}
        {error ? <Text accessibilityRole="alert" className="text-sm text-foreground-muted">{error}</Text> : null}
      </View>
      {plan.primary === "use_for_reply" && candidates.length > 0 ? (
        <View accessibilityLabel={replyOverrideModelLabel(locale)} className="flex-row flex-wrap gap-2">
          {candidates.map((c, i) => {
            const on = locked ? i === lockedIndex : i === Math.min(pick, candidates.length - 1);
            return (
              <Pressable
                key={c.instanceId + "::" + c.model + "::" + i}
                accessibilityRole="radio"
                accessibilityState={{ selected: on, disabled: busy || (locked !== null && !on) }}
                disabled={busy || (locked !== null && !on)}
                onPress={() => setPick(i)}
                className={on ? "rounded-full border border-foreground px-3 py-1" : "rounded-full border border-border px-3 py-1"}
              >
                <Text className="text-xs text-foreground">{catalog.modelName(c)}</Text>
              </Pressable>
            );
          })}
        </View>
      ) : null}
      <View className="flex-row flex-wrap gap-2">
        {plan.primary ? button(plan.primary, true) : null}
        {plan.secondary ? button(plan.secondary, false) : null}
      </View>
    </View>
  );
  return { dock, holdsDraft: plan.holdsDraft };
}

/** Caption parts under each run's last reply whose actualExecution confirms something, by reply id. */
export function goatBotReplyCaptions(
  facts: PolicyThreadFacts,
  catalog: Pick<ProviderCatalog, "name">,
  locale: ModelDockLocale,
): ReadonlyMap<string, string> {
  const out = new Map<string, string>();
  for (const [runId, execution] of facts.executions) {
    const itemId = facts.lastReplyByRun.get(runId);
    if (!itemId) continue;
    const parts = executionCaptionParts(execution, { provider: catalog.name, machine: (nodeId) => nodeId });
    const fallback = confirmedExecution(execution).fallback;
    if (fallback) parts.push(replyFallbackLabel(fallback, locale));
    if (parts.length > 0) out.set(itemId, parts.join(" · "));
  }
  return out;
}

export function GoatBotReplyExecutionCaption({ text, locale }: { readonly text: string; readonly locale: ModelDockLocale }) {
  const parts = text
    .split(" · ")
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
  return (
    <View
      testID="goat-bot-reply-execution"
      accessible
      accessibilityLabel={replyCaptionAriaPrefix(locale) + ": " + text}
      className="flex-row flex-wrap items-center gap-1.5"
      style={{ marginLeft: 14 }}
    >
      {parts.map((part, index) => (
        <MobileBotMetaChip
          key={`${index}:${part}`}
          testID={`execution-chip-${index}`}
          icon={index === 0 ? "cpu" : index === 1 ? "laptop" : "repeat"}
          label={part}
        />
      ))}
    </View>
  );
}
