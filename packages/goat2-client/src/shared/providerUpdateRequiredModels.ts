import { compareSemverVersions, parseSemver } from "./semver.ts";

const RUNTIME_NAMES: Partial<Record<string, string>> = {
  claudeAgent: "Claude Code",
  codex: "the Codex CLI",
};
const HOMEBREW_STABLE_CASK = "brew upgrade --cask claude-code";
const HOMEBREW_LATEST_CASK =
  "brew uninstall --cask claude-code && brew install --cask claude-code@latest";
/** The parts of a server provider the notice reads (the contract's ServerProvider). */
interface UpdateRequiredProvider {
  readonly driver: string;
  readonly updateRequiredModels?:
    | ReadonlyArray<{ readonly name: string; readonly slug: string; readonly minVersion: string }>
    | undefined;
  readonly versionAdvisory?:
    | {
        readonly latestVersion?: string | null | undefined;
        readonly updateCommand?: string | null | undefined;
      }
    | undefined;
}

function matchingModels(provider: UpdateRequiredProvider, searchQuery: string) {
  const query = searchQuery.trim().toLocaleLowerCase();
  return (provider.updateRequiredModels ?? []).filter(
    (model) =>
      query.length === 0 ||
      model.name.toLocaleLowerCase().includes(query) ||
      model.slug.toLocaleLowerCase().includes(query),
  );
}
function highestMinVersion(models: ReadonlyArray<{ readonly minVersion: string }>) {
  return models
    .map((model) => model.minVersion)
    .reduce((highest, version) =>
      compareSemverVersions(version, highest) > 0 ? version : highest,
    );
}
function channelLatestBelow(provider: UpdateRequiredProvider, minVersion: string) {
  const latest = provider.versionAdvisory?.latestVersion;
  return latest &&
    parseSemver(latest) &&
    parseSemver(minVersion) &&
    compareSemverVersions(latest, minVersion) < 0
    ? latest
    : null;
}
export function providerUpdateChannelLags(
  provider: UpdateRequiredProvider,
  searchQuery = "",
): boolean {
  const models = matchingModels(provider, searchQuery);
  return models.length > 0 && channelLatestBelow(provider, highestMinVersion(models)) !== null;
}
function formatModelList(names: ReadonlyArray<string>): string {
  if (names.length <= 2) return names.join(" and ");
  return `${names.slice(0, -1).join(", ")}, and ${names[names.length - 1]}`;
}
/**
 * `providerNames` maps a driver to its display name (the contract's PROVIDER_DISPLAY_NAMES, which
 * packages/v1/client-runtime/src/providerUpdateRequiredModels.ts passes); an unknown driver shows as itself.
 */
export function formatProviderUpdateRequiredNotice(
  provider: UpdateRequiredProvider,
  searchQuery: string,
  providerNames: Readonly<Partial<Record<string, string>>>,
): string | null {
  const models = matchingModels(provider, searchQuery);
  if (models.length === 0) return null;
  const minVersion = highestMinVersion(models);
  const providerName =
    RUNTIME_NAMES[provider.driver] ?? providerNames[provider.driver] ?? provider.driver;
  const version = minVersion.startsWith("v") ? minVersion : `v${minVersion}`;
  const names = formatModelList(models.map((model) => model.name));
  const latest = channelLatestBelow(provider, minVersion);
  const latestVersion = latest === null ? null : latest.startsWith("v") ? latest : `v${latest}`;
  if (
    latest &&
    provider.driver === "claudeAgent" &&
    provider.versionAdvisory?.updateCommand === HOMEBREW_STABLE_CASK
  ) {
    return `Using ${names} requires ${providerName} ${version} or newer, but the claude-code Homebrew cask only has ${latestVersion}. Switch to the claude-code@latest cask: ${HOMEBREW_LATEST_CASK}`;
  }
  if (latest)
    return `Using ${names} requires ${providerName} ${version} or newer, but the newest this install can update to is ${latestVersion}. Install ${providerName} another way or wait for a newer release.`;
  return `Update ${providerName} to ${version} or newer to use ${names}.`;
}
