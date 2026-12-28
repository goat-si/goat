// Web shim over @goat2/client followUpMode (the send-mode rule lives there); Web adds the composer send button labels.
import type { FollowUpBehaviorSetting } from "@goat2/client";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { t, type WebLocale } from "../i18n/index.ts";
import type { ThreadCard } from "./wire.ts";

export { followUpModeOf, type FollowUpBehaviorSetting, type ResolveFollowUpModeOptions } from "@goat2/client";

/** Reads whether the provider supports active steering from its capability manifest or turn capabilities. */
export function providerSupportsActiveSteering(
  provider: Pick<ServerProviderEntry, "capabilityManifest" | "capabilities"> | null | undefined,
): boolean | undefined {
  if (!provider) return undefined;
  if (typeof provider.capabilityManifest?.supportsActiveSteering === "boolean") {
    return provider.capabilityManifest.supportsActiveSteering;
  }
  if (typeof provider.capabilities?.turns?.supportsActiveSteering === "boolean") {
    return provider.capabilities.turns.supportsActiveSteering;
  }
  return undefined;
}

/** The send button's accessible name and hint in the app's language (#5620); `locale` is the caller's useWebLocale(). */
export function followUpSendButtonLabels(input: {
  readonly editing: boolean;
  readonly running: boolean;
  readonly card: (Pick<ThreadCard, "followUpMode"> & Partial<Pick<ThreadCard, "canPromoteToSteer">>) | null | undefined;
  readonly followUpBehavior: FollowUpBehaviorSetting;
  readonly canPromoteToSteer?: boolean | undefined;
  readonly macPlatform: boolean;
  readonly locale: WebLocale;
}): { readonly ariaLabel: string; readonly title?: string } {
  const { locale } = input;
  if (input.editing) return { ariaLabel: t("composer.send.saveQueued", undefined, locale) };
  if (!input.running) return { ariaLabel: t("composer.send.label", undefined, locale) };
  if (input.card?.followUpMode === "collect") return { ariaLabel: t("composer.send.label", undefined, locale) };
  if (input.card?.canPromoteToSteer === false || input.canPromoteToSteer === false) {
    return { ariaLabel: t("composer.send.queue", undefined, locale) };
  }
  const modifier = input.macPlatform ? "⌘" : "Ctrl";
  const steer = input.followUpBehavior === "steer";
  return {
    ariaLabel: t(steer ? "composer.send.steer" : "composer.send.queue", undefined, locale),
    title: t(steer ? "composer.send.clickSteer" : "composer.send.clickQueue", { modifier }, locale),
  };
}
