import {
  DEFAULT_PROVIDER_INTERACTION_MODE,
  type ProviderInteractionMode,
  type ServerProvider,
} from "@goat/contracts";
import { GOAT2_PLAN_MODE_ENABLED } from "@goat/client-runtime/goat2/plan-mode-switch";

type InteractionModeProvider = Pick<ServerProvider, "showInteractionModeToggle">;

/**
 * The one off switch for Plan mode on the phone (owner 2026-12-05: Plan mode is disabled; every thread runs in
 * default mode). It lives in the GOAT 2 adapter (client-runtime goat2/planModeSwitch.ts) so the thread projections
 * follow it too. While it is false no Build/Plan control, /plan or /default command or Plan note is shown, and every
 * draft, queued message and saved Plan thread resolves to default; goat2-host refuses Plan on its own. Turned on, Plan
 * is offered per provider from the host's ServerProviderEntry.planMode (projected as showInteractionModeToggle).
 */
export { GOAT2_PLAN_MODE_ENABLED as PLAN_MODE_ENABLED } from "@goat/client-runtime/goat2/plan-mode-switch";

/** Whether the phone offers Build/Plan for this provider: the switch is on and the host says the provider enforces Plan. */
export function providerOffersPlan(provider: InteractionModeProvider | null | undefined): boolean {
  return GOAT2_PLAN_MODE_ENABLED && provider?.showInteractionModeToggle === true;
}

export function resolveProviderInteractionMode(
  provider: InteractionModeProvider | null | undefined,
  interactionMode: ProviderInteractionMode | null | undefined,
): ProviderInteractionMode {
  return providerOffersPlan(provider)
    ? (interactionMode ?? DEFAULT_PROVIDER_INTERACTION_MODE)
    : DEFAULT_PROVIDER_INTERACTION_MODE;
}

/**
 * The mode a queued send or a resume asks the host for. Switch off: always default, as before Plan returned. Switch
 * on: the requested mode where the provider offers Plan, otherwise the thread's own mode, so a thread the host keeps
 * in Plan is never pushed to Build just because this phone cannot offer the control.
 */
export function resolveSendInteractionMode(
  provider: InteractionModeProvider | null | undefined,
  requested: ProviderInteractionMode | null | undefined,
  threadMode: ProviderInteractionMode,
): ProviderInteractionMode {
  if (!GOAT2_PLAN_MODE_ENABLED) return DEFAULT_PROVIDER_INTERACTION_MODE;
  return providerOffersPlan(provider) ? (requested ?? threadMode) : threadMode;
}
