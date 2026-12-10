/**
 * The phone's name for the shared Plan mode switch (@goat2/client PLAN_MODE_ENABLED, owner 2026-12-05: off, every
 * thread runs in default mode; the web reads the same constant, the host has HostOptions::plan_mode_enabled).
 *
 * While it is false the GOAT 2 adapter projects every thread as default, as goat2-host serves and runs a thread saved
 * in Plan, and apps/mobile (state/legacy-plan-mode.ts re-exports it as PLAN_MODE_ENABLED) offers no Plan control.
 * Turned on, the phone follows each provider's ServerProviderEntry.planMode from the host. Tests mock this module.
 */
export { PLAN_MODE_ENABLED as GOAT2_PLAN_MODE_ENABLED } from "../planMode.ts";
