// Both names can freeze Stable. Only the canonical name is written by rollback.
export const HOLD_NAMES: readonly string[] = ["GOAT2_STABLE_HOLD", "GOAT_STABLE_HOLD"];
const INACTIVE_HOLD_VALUES = new Set(["", "false", "0", "off"]);

export function isStableHoldActive(raw: string | null | undefined): boolean {
  return !INACTIVE_HOLD_VALUES.has(raw?.trim().toLowerCase() ?? "");
}

export async function repositoryHold(ports: { getRepoVariable(name: string): Promise<string | null> }) {
  for (const name of HOLD_NAMES) {
    const value = await ports.getRepoVariable(name);
    if (isStableHoldActive(value)) return { name, value };
  }
  return null;
}

// Actions binds absent repository variables as empty strings. An absent binding means the workflow drifted.
export function holdVariable(env: NodeJS.ProcessEnv, name: string): string | null {
  const value = env[name];
  if (env.GITHUB_ACTIONS === "true" && value === undefined) throw new Error(`Missing workflow binding for ${name}`);
  return value ?? null;
}

export function environmentHold(env: NodeJS.ProcessEnv) {
  return HOLD_NAMES.find((name) => isStableHoldActive(holdVariable(env, name)));
}

if (import.meta.main) {
  const name = environmentHold(process.env);
  if (name) {
    console.error(`Stable releases are on hold (repository variable ${name})`);
    process.exitCode = 1;
  }
}
