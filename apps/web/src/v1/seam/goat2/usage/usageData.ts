// Web adapter over @goat2/usage-model:
// 1. Re-exports shared pure quota/token/cost aggregation logic and types from @goat2/usage-model.
// 2. Persists local custom price overrides under "goat2:usage-price-overrides.v1".
// 3. Maps driver strings to lifted web presentation metadata (labels, colors, V1 driver kinds).
import {
  isProviderDriverKind,
  ProviderDriverKind,
  type ServerProvider,
  type UsageModelPriceOverride,
} from "@goat2/contracts";
import {
  driverToUsageProviderKind,
  parsePriceOverrides,
  sanitizePriceOverrides,
} from "@goat2/usage-model";
import { providerClients } from "../../../components/settings/providerDriverMeta";
import { PROVIDER_PRESENTATION } from "../../../components/usage/usageProviders";

export * from "@goat2/usage-model";

export const PRICE_OVERRIDES_STORAGE_KEY = "goat2:usage-price-overrides.v1";

const FALLBACK_V1_DRIVER: ServerProvider["driver"] = ProviderDriverKind.make("acpRegistry");

export function providerLabelForDriver(driver: string): string {
  const kind = driverToUsageProviderKind(driver);
  if (kind) return PROVIDER_PRESENTATION[kind].label;
  if (isProviderDriverKind(driver)) {
    return providerClients.get(driver)?.label ?? driver;
  }
  return driver;
}

export function providerColorForDriver(driver: string): string {
  const kind = driverToUsageProviderKind(driver);
  if (kind) return PROVIDER_PRESENTATION[kind].color;
  return "var(--foreground)";
}

export function asV1DriverKind(driver: string): ServerProvider["driver"] {
  const kind = driverToUsageProviderKind(driver);
  if (kind) return PROVIDER_PRESENTATION[kind].driverKind;
  // Require membership in providerClients (a Map) so Object.prototype keys like "toString" or
  // "constructor" never reach lifted ProviderInstanceIcon's plain-object icon lookup.
  if (isProviderDriverKind(driver) && providerClients.get(driver) !== undefined) {
    return driver;
  }
  return FALLBACK_V1_DRIVER;
}

export function readLocalPriceOverrides(): Record<string, UsageModelPriceOverride> {
  if (typeof window === "undefined") return {};
  try {
    const raw = window.localStorage.getItem(PRICE_OVERRIDES_STORAGE_KEY);
    if (!raw) return {};
    return parsePriceOverrides(JSON.parse(raw));
  } catch {
    return {};
  }
}

export function writeLocalPriceOverrides(
  overrides: Readonly<Record<string, UsageModelPriceOverride>>,
): boolean {
  if (typeof window === "undefined") return false;
  try {
    const safe = sanitizePriceOverrides(overrides);
    window.localStorage.setItem(PRICE_OVERRIDES_STORAGE_KEY, JSON.stringify(safe));
    return true;
  } catch {
    return false;
  }
}
