/**
 * Returns a child-process environment stripped of live GOAT runtime variables
 * (`GOAT2_*`, `GOAT_*`, `T3CODE_*`, `T3_ACP_MCP_*`, `ELECTRON_RUN_AS_NODE`)
 * so self-hosted tests running inside GOAT 2 never inherit the live host's
 * data directory, port, owner id, or bundled helpers.
 */
const SCRUBBED_PREFIXES = ["GOAT2_", "GOAT_", "T3CODE_", "T3_ACP_MCP_"] as const;
const SCRUBBED_EXACT = new Set(["ELECTRON_RUN_AS_NODE"]);

export function cleanHostTestEnv(
  overrides: Record<string, string | undefined> = {},
  baseEnv: NodeJS.ProcessEnv = process.env,
): NodeJS.ProcessEnv {
  const cleaned: NodeJS.ProcessEnv = {};
  for (const [key, value] of Object.entries(baseEnv)) {
    if (value === undefined) continue;
    const upper = key.toUpperCase();
    if (SCRUBBED_EXACT.has(upper) || SCRUBBED_PREFIXES.some((prefix) => upper.startsWith(prefix))) {
      continue;
    }
    cleaned[key] = value;
  }
  for (const [key, value] of Object.entries(overrides)) {
    if (value === undefined) delete cleaned[key];
    else cleaned[key] = value;
  }
  return cleaned;
}
