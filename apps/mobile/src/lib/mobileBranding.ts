import type { BrandChannel } from "@goat2/client/brand-channels";

export function resolveMobileBrandChannel(appVariant: unknown): BrandChannel {
  if (appVariant === "development") return "dev";
  if (appVariant === "preview") return "nightly";
  return "stable";
}
