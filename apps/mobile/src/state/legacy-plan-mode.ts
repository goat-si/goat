import {
  DEFAULT_PROVIDER_INTERACTION_MODE,
  type ProviderInteractionMode,
  type ServerProvider,
} from "@goat/contracts";

type InteractionModeProvider = Pick<ServerProvider, "showInteractionModeToggle">;

/**
 * The one off switch for Plan mode on the phone (owner 2026-12-05: Plan mode is disabled; every thread runs in
 * default mode). While it is false the Settings > Threads "Plan Mode" switch is hidden, a saved preference is ignored,
 * the /plan and /default commands are not offered, and every draft, queued message and saved plan thread resolves to
 * default. goat2-host refuses Plan on its own. Kept (not deleted) so Plan can return by flipping this.
 */
export const PLAN_MODE_ENABLED: boolean = false;

export function resolveProviderInteractionMode(
  provider: InteractionModeProvider | null | undefined,
  interactionMode: ProviderInteractionMode | null | undefined,
): ProviderInteractionMode {
  return !PLAN_MODE_ENABLED || provider?.showInteractionModeToggle === false
    ? DEFAULT_PROVIDER_INTERACTION_MODE
    : (interactionMode ?? DEFAULT_PROVIDER_INTERACTION_MODE);
}

export function resolveLegacyPlanModeEnabled(input: {
  readonly loaded: boolean;
  readonly preference: boolean | undefined;
}): boolean {
  return PLAN_MODE_ENABLED && input.loaded && input.preference === true;
}

export function resolvePendingTaskInteractionMode(input: {
  readonly preferenceLoaded: boolean;
  readonly planModeEnabled: boolean;
  readonly draftInteractionMode: ProviderInteractionMode | undefined;
  readonly queuedInteractionMode: ProviderInteractionMode | undefined;
  readonly provider?: InteractionModeProvider | null;
}): ProviderInteractionMode {
  if (!PLAN_MODE_ENABLED || input.provider?.showInteractionModeToggle === false) {
    return DEFAULT_PROVIDER_INTERACTION_MODE;
  }
  if (input.planModeEnabled) {
    return input.draftInteractionMode ?? DEFAULT_PROVIDER_INTERACTION_MODE;
  }
  if (!input.preferenceLoaded) {
    return input.queuedInteractionMode ?? DEFAULT_PROVIDER_INTERACTION_MODE;
  }
  return DEFAULT_PROVIDER_INTERACTION_MODE;
}
