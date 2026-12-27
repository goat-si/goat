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

// An inaccessible collection (including a 404) must never look like an absent variable.
export async function readRepositoryVariables(repo: string, readPage: (endpoint: string) => unknown): Promise<ReadonlyMap<string, string>> {
  const seen = new Map<string, string>();
  let total: number | undefined;
  for (let page = 1; ; page++) {
    const data = await readPage(`repos/${repo}/actions/variables?per_page=100&page=${page}`) as {
      total_count?: number;
      variables?: { name: string; value: string }[];
    };
    const count = data?.total_count;
    if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 0 ||
        !Array.isArray(data.variables) || (total !== undefined && total !== count)) {
      throw new Error("Invalid or changing repository variable list.");
    }
    total = count;
    for (const variable of data.variables) {
      if (typeof variable?.name !== "string" || !variable.name || typeof variable.value !== "string") {
        throw new Error("Invalid repository variable.");
      }
      const name = variable.name.toUpperCase();
      if (seen.has(name)) throw new Error("Duplicate repository variable.");
      seen.set(name, variable.value);
    }
    if (seen.size === total) return seen;
    if (seen.size > total || !data.variables.length) throw new Error("Incomplete repository variable list.");
  }
}

// A workflow's vars snapshot can predate a hold.
export async function assertLiveHoldsClear(repo: string): Promise<void> {
  const token = process.env.GOAT2_STABLE_HOLD_READ_TOKEN || process.env.GH_TOKEN;
  if (!token || repo !== "goat-si/goat") throw new Error("Cannot verify live Stable holds on the source repository.");
  const variables = await readRepositoryVariables(repo, async (endpoint) => {
    const response = await fetch(`https://api.github.com/${endpoint}`, {
      headers: { Authorization: `Bearer ${token}`, "Cache-Control": "no-cache" },
      redirect: "error",
      signal: AbortSignal.timeout(15_000),
    });
    if (!response.ok) throw new Error(`Cannot read live Stable holds (HTTP ${response.status}). Check Variables read access.`);
    return response.json();
  });
  for (const name of HOLD_NAMES) {
    if (isStableHoldActive(variables.get(name))) throw new Error(`Stable blocked: ${name} is active.`);
  }
}

if (import.meta.main) {
  const name = environmentHold(process.env);
  if (name) {
    console.error(`Stable releases are on hold (repository variable ${name})`);
    process.exitCode = 1;
  } else if (process.argv.includes("--live")) {
    await assertLiveHoldsClear("goat-si/goat");
  }
}
