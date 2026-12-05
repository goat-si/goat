/** The model a bot's next turn uses, with its provider's name as the person knows it. */
export interface GoatBotNextModel {
  readonly selection: { readonly instanceId: string; readonly model: string };
  readonly providerLabel: string;
}

export interface BotThreadShellLike {
  readonly modelSelection?: { readonly instanceId: string } | null;
  readonly runtime?: { readonly status: string; readonly activeRunId?: string | null } | null;
}

// threadRuntimeIsActive (client-runtime state/models.ts): a run in one of these holds the thread.
const ACTIVE_RUN = new Set(["preparing", "queued", "starting", "running", "waiting"]);

/**
 * A provider switch the host holds for the next turn: the bot's thread still runs a turn on another provider than the
 * one its next turn uses (update_bot defers a cross-provider switch while busy and applies it when the run ends, host
 * bot_provider_switch_while_running_keeps_active_turn_and_applies_on_next_turn). Null when nothing waits.
 */
export function deferredProviderSwitch(
  shell: BotThreadShellLike | null | undefined,
  next: GoatBotNextModel | null | undefined,
): { readonly providerLabel: string; readonly runId: string } | null {
  const runtime = shell?.runtime;
  if (!shell?.modelSelection || !next || !runtime || !ACTIVE_RUN.has(runtime.status)) return null;
  const runId = runtime.activeRunId;
  if (!runId || shell.modelSelection.instanceId === next.selection.instanceId) return null;
  return { providerLabel: next.providerLabel, runId };
}
