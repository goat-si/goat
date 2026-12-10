// Settings > Channels > Slack: the Slack app manifest and token helpers, shared with the phone through
// @goat2/contracts-rs (packages/contracts-rs/src/slackManifest.ts) so both build the same manifest.
export {
  DEFAULT_SLACK_APP_NAME,
  DEFAULT_SLACK_MANIFEST_PRESET,
  SLACK_AGENT_DESCRIPTION,
  SLACK_APP_NAME_MAX_LENGTH,
  SLACK_CREATE_APP_BASE_URL,
  SLACK_MANIFEST_PRESETS,
  SLACK_MANIFEST_URL_SAFE_LENGTH,
  buildSlackAppManifest,
  checkSlackTokenField,
  classifySlackToken,
  normalizeSlackAppName,
  redactSlackSecrets,
  slackCreateAppUrl,
  slackLinkCommand,
  slackManifestBundle,
  slackManifestJson,
  slackManifestYaml,
  slackTokenHome,
  slackToolOptInScopes,
  swapSlackTokens,
  type SlackAppManifest,
  type SlackManifestBundle,
  type SlackManifestPreset,
  type SlackManifestToolOptIns,
  type SlackTokenField,
  type SlackTokenFieldCheck,
  type SlackTokenKind,
  type SlackTokenPair,
} from "@goat2/contracts-rs";

/** Writes text to the clipboard; false when the browser refuses (no permission, no secure context). */
export async function copySlackText(value: string): Promise<boolean> {
  try {
    if (typeof navigator === "undefined" || !navigator.clipboard?.writeText) return false;
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    return false;
  }
}

