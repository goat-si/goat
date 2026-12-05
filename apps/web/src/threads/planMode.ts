/**
 * The one off switch for Plan mode in the web and desktop app (owner 2026-12-05: Plan mode is disabled; every
 * thread runs in default mode). While it is false no surface offers Plan: the composer's Plan/Build toggle, the
 * /plan and /default commands, and the start_thread interactionMode are all gated on interactionModeAvailable, and a
 * thread saved in plan mode shows and sends as default. The host refuses Plan on its own (HostOptions::plan_mode_enabled).
 * The code behind it is kept so Plan can come back by flipping this and the host option together.
 */
export const PLAN_MODE_ENABLED: boolean = false;

export function interactionModeAvailable(input: { supported: boolean; remote: boolean; bot: boolean }): boolean {
  return PLAN_MODE_ENABLED && input.supported && !input.remote && !input.bot;
}
