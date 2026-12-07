/**
 * The one switch for Plan mode in every GOAT 2 client (owner 2026-12-05: Plan mode is off; every thread runs in default
 * mode). The web and desktop app (apps/web threads/planMode.ts) and the phone (client-runtime goat2/planModeSwitch.ts,
 * apps/mobile state/legacy-plan-mode.ts) both read it, so one flip turns Plan on for web and phone together; flip it with
 * the host's HostOptions::plan_mode_enabled, which refuses Plan on its own while that is off.
 */
export const PLAN_MODE_ENABLED: boolean = false;
