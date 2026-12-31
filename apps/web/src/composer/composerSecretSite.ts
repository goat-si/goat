// Where a saved key may be used. The agent's tool compares this with the host it calls and refuses an entry without one.

/** The API host of keys whose shape names one provider. */
const KNOWN_SITES: ReadonlyArray<readonly [prefix: string, site: string]> = [
  ["sk-ant-", "api.anthropic.com"],
  ["sk-or-", "openrouter.ai"],
  ["sk-proj-", "api.openai.com"],
  ["ghp_", "api.github.com"],
  ["gho_", "api.github.com"],
  ["ghu_", "api.github.com"],
  ["ghs_", "api.github.com"],
  ["github_pat_", "api.github.com"],
  ["xai-", "api.x.ai"],
  ["gsk_", "api.groq.com"],
  ["pplx-", "api.perplexity.ai"],
  ["lin_api_", "api.linear.app"],
  ["sk_live_", "api.stripe.com"],
  ["rk_live_", "api.stripe.com"],
  ["xox", "slack.com"],
  ["hf_", "huggingface.co"],
  ["npm_", "registry.npmjs.org"],
];

export function knownSiteOf(value: string): string {
  return KNOWN_SITES.find(([prefix]) => value.startsWith(prefix))?.[1] ?? "";
}

/** What the host stores: a host name, or an https origin when it has its own port. Empty stays empty, and null is no site. */
export function readSite(typed: string): string | null {
  const text = typed.trim();
  if (text === "") return "";
  const full = text.includes("://") ? text : "https://" + text;
  if (!URL.canParse(full)) return null;
  const url = new URL(full);
  // The host compares exact public names, so an address, a pattern, a name without a dot or an empty part never matches.
  const named = /^(?:[a-z0-9-]+\.)+[a-z][a-z0-9-]*$/.test(url.hostname);
  if (url.protocol !== "https:" || !named || url.username !== "" || url.password !== "") return null;
  return url.port === "" ? url.hostname : url.origin;
}
