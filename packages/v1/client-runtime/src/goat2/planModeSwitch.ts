/**
 * The phone's one switch for Plan mode (owner 2026-12-05: Plan mode is off by default and every thread runs in
 * default mode; the same switch is PLAN_MODE_ENABLED on web and HostOptions::plan_mode_enabled on goat2-host).
 *
 * While it is false the GOAT 2 adapter projects every thread as default, as goat2-host serves and runs a thread saved
 * in Plan, and apps/mobile (state/legacy-plan-mode.ts re-exports it as PLAN_MODE_ENABLED) offers no Plan control.
 * Turned on, the phone follows each provider's ServerProviderEntry.planMode from the host.
 */
export const GOAT2_PLAN_MODE_ENABLED: boolean = false;
