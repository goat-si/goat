import {
  defaultInstanceIdForDriver,
  PROVIDER_DISPLAY_NAMES,
  type ProviderDriverKind,
  type ServerProvider,
} from "@goat2/contracts";

function humanizeSlug(slug: string): string {
  return slug
    .replace(/([a-z])([A-Z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .trim()
    .replace(/\b\w/g, (char) => char.toUpperCase());
}

/** The name the person typed, else what the sign-in says the account is, else the slot. An extra account called like
 *  its provider still reads "Codex 2", never a second "Codex". */
export function resolveProviderInstanceDisplayName(
  snapshot: Pick<ServerProvider, "instanceId" | "driver" | "displayName" | "accountName" | "codexRoute">,
): string {
  const trimmedSnapshotName = snapshot.displayName?.trim();
  const accountName = snapshot.driver === "acpRegistry" ? undefined : snapshot.accountName?.trim();
  const kindLabel = PROVIDER_DISPLAY_NAMES[snapshot.driver] ?? humanizeSlug(snapshot.driver);
  const label =
    trimmedSnapshotName && trimmedSnapshotName !== kindLabel
      ? trimmedSnapshotName
      : accountName
        ? accountName
        : snapshot.instanceId !== defaultInstanceIdForDriver(snapshot.driver)
          ? humanizeSlug(snapshot.instanceId) || trimmedSnapshotName || kindLabel
          : trimmedSnapshotName || kindLabel;
  return snapshot.driver === "codex" &&
    snapshot.codexRoute?.modelRoute === "opencodex" &&
    !label.endsWith("OpenCodex Home")
    ? `${label} · OpenCodex Home`
    : label;
}

export function providerInstanceInitials(label: string): string {
  // Punctuation separates words so "Codex (hub)" reads CH, not C(. An apostrophe
  // inside a word stays ("Theo's Codex" is TC); a quoting one does not
  // ("Codex 'hub'" is CH). A single camel-case word splits at its humps, so
  // "ClaudeProx" is CP, but "ClaudeProx Work" keeps its own words and is CW.
  const toWords = (text: string) =>
    text
      .split(/\s+/u)
      .map((word) => word.replace(/^['’]+|['’]+$/gu, ""))
      .filter(Boolean);
  let words = toWords(label.replace(/[^\P{P}'’]+/gu, " "));
  if (words.length === 1) words = toWords((words[0] ?? "").replace(/(\p{Ll})(\p{Lu})/gu, "$1 $2"));
  const [firstWord] = words;
  if (firstWord === undefined) return "";
  if (words.length === 1) return Array.from(firstWord).slice(0, 2).join("").toUpperCase();
  return words
    .slice(0, 2)
    .map((word) => Array.from(word)[0]?.toUpperCase() ?? "")
    .join("");
}

export function normalizeProviderAccentColor(value: string | undefined): string | undefined {
  const trimmed = value?.trim();
  if (!trimmed) return undefined;
  return /^#[0-9a-fA-F]{6}$/u.test(trimmed) ? trimmed : undefined;
}

export function providerAccentForegroundColor(accentColor: string) {
  const linearChannel = (offset: number) => {
    const value = Number.parseInt(accentColor.slice(offset, offset + 2), 16) / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  };
  const luminance =
    0.2126 * linearChannel(1) + 0.7152 * linearChannel(3) + 0.0722 * linearChannel(5);
  const blackContrast = (luminance + 0.05) / 0.05;
  const whiteContrast = 1.05 / (luminance + 0.05);
  return blackContrast >= whiteContrast ? "#000000" : "#ffffff";
}

export function shouldShowInstanceBadge(
  entry: {
    readonly driverKind: ProviderDriverKind;
    readonly accentColor?: string | undefined;
    readonly acpRegistryAgentId?: string | undefined;
    readonly enabled: boolean;
  },
  entries: Iterable<{
    readonly driverKind: ProviderDriverKind;
    readonly acpRegistryAgentId?: string | undefined;
    readonly enabled: boolean;
  }>,
): boolean {
  if (normalizeProviderAccentColor(entry.accentColor)) return true;
  let sharedProviderCount = 0;
  for (const candidate of entries) {
    if (candidate.driverKind !== entry.driverKind) continue;
    // Historical threads still need to distinguish accounts that are all disabled.
    if (entry.enabled && !candidate.enabled) continue;
    if (
      entry.driverKind === "acpRegistry" &&
      candidate.acpRegistryAgentId !== entry.acpRegistryAgentId
    ) {
      continue;
    }
    if (++sharedProviderCount > 1) return true;
  }
  return false;
}

type FormatRouteText = (source: string, values?: Record<string, string>) => string;

const englishRouteText: FormatRouteText = (source, values) =>
  source.replace(/\{(\w+)\}/g, (placeholder, name: string) => values?.[name] ?? placeholder);

/** Observed route status; a missing snapshot never implies a working Home link. */
export function openCodexRouteSummary(
  route: ServerProvider["codexRoute"],
  gt: FormatRouteText = englishRouteText,
): string | undefined {
  if (!route) return undefined;
  if (route.modelRoute === "default") {
    return gt("Uses Codex's own settings · {endpoint}", {
      endpoint: route.effectiveBaseUrl ?? gt("Endpoint not verified"),
    });
  }
  switch (route.state) {
    case "connected":
      return route.homeLabel
        ? gt("Home connected ({home})", { home: route.homeLabel })
        : gt("Home connected");
    case "home":
      return gt("This machine is your OpenCodex Home.");
    case "reconnecting":
      return gt("Reconnecting to Home…");
    case "failed":
      return gt("Home link failed: {reason}", {
        reason: route.reason ?? gt("Check OpenCodex and try again."),
      });
    case "not_linked":
      return gt("Not linked to Home.");
    case "not_running":
      return gt("OpenCodex isn't running on this machine.");
    default:
      return gt("OpenCodex Home status not checked. Check status.");
  }
}

/** The four adapters with an explicit Home route; every other provider keeps its own sign-in. */
export function supportsProviderHome(driver: string): boolean {
  return driver === "codex" || driver === "claudeAgent" || driver === "opencode" || driver === "pi";
}
