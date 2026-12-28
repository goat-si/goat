import { webT } from "../i18n/index.ts";
// GOAT 2 seam wrapper around the byte-frozen v1 `runStopBannerItem`
// (`apps/web/src/components/chat/ThreadActivityBanners.tsx`).
import type { ComposerBannerStackItem } from "../components/chat/ComposerBannerStack";
import { runStopBannerItem as v1RunStopBannerItem } from "../components/chat/ThreadActivityBanners";

export type Goat2RunStopBannerInput = Parameters<typeof v1RunStopBannerItem>[0] & {
  readonly providerDriver?:
    | string
    | { readonly acpRegistry: { readonly agentId: string } }
    | null
    | undefined;
};

/**
 * Preserves the lifted v1 OpenCode wording for OpenCode drivers and replaces the
 * non-cloud, non-force-stop unresponsive fallback with provider-neutral copy for
 * Codex, Claude, and other drivers.
 */
export function runStopBannerItem(input: Goat2RunStopBannerInput): ComposerBannerStackItem {
  const { providerDriver, ...v1Input } = input;
  const item = v1RunStopBannerItem(v1Input);
  const isOpenCode = providerDriver === "opencode" || providerDriver === "opencode2";
  if (
    input.stop.state === "unresponsive" &&
    !input.stop.cloud &&
    ((!input.stop.forceStopSupported && !isOpenCode) ||
      (input.stop.forceStopSupported && !input.canForceStop))
  ) {
    return {
      ...item,
      description: webT("composer.stopUnconfirmed"),
    };
  }
  return item;
}
