// Lane T2 wiring: the Terminals rail destination (last by default, shown unless hidden, every older destination keeping
// its place) and the entry budget rule that the whole workspace loads only through its lazy route.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { GOAT2_RAIL_DESTINATIONS, resolveGoat2RailDestinations, setGoat2RailDestinationShown } from "../sidebar/railPrefs.ts";

const src = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const STATIC_IMPORT = /^\s*(?:import|export)\s+(?!type\s)(?:[^"';]*?\sfrom\s+)?["']([^"']+)["']/gm;

function staticGraph(entry: string): Set<string> {
  const seen = new Set<string>([entry]);
  const stack = [entry];
  while (stack.length > 0) {
    const file = stack.pop()!;
    for (const match of readFileSync(file, "utf8").matchAll(STATIC_IMPORT)) {
      const spec = match[1]!;
      const base = spec.startsWith("~/") ? join(src, spec.slice(2)) : spec.startsWith(".") ? resolve(dirname(file), spec) : null;
      if (!base) continue;
      const next = [base, base + ".ts", base + ".tsx", join(base, "index.ts"), join(base, "index.tsx")].find((c) => /\.(ts|tsx)$/.test(c) && existsSync(c));
      if (next && !seen.has(next)) { seen.add(next); stack.push(next); }
    }
  }
  return seen;
}

describe("Terminals rail destination", () => {
  it("comes last in the default order so older destinations keep their places and rail-jump slots", () => {
    expect(GOAT2_RAIL_DESTINATIONS.slice(0, -1)).toEqual(["decisions", "usage", "pullRequests", "memory", "scheduled", "fleet", "artifacts", "media"]);
    expect(GOAT2_RAIL_DESTINATIONS.at(-1)).toBe("terminals");
  });

  it("is shown by default and stays hidden once the person hides it", () => {
    expect(resolveGoat2RailDestinations(undefined).find((d) => d.id === "terminals")?.shown).toBe(true);
    const hidden = setGoat2RailDestinationShown(undefined, "terminals", false);
    expect(resolveGoat2RailDestinations(hidden).find((d) => d.id === "terminals")?.shown).toBe(false);
    const back = setGoat2RailDestinationShown(hidden, "terminals", true);
    expect(resolveGoat2RailDestinations(back).find((d) => d.id === "terminals")?.shown).toBe(true);
  });

  it("keeps a saved order from before Terminals existed and appends Terminals after it", () => {
    const saved = { order: ["media", "decisions", "usage"], shown: [], hidden: [] };
    expect(resolveGoat2RailDestinations(saved).map((d) => d.id).slice(0, 3)).toEqual(["media", "decisions", "usage"]);
    expect(resolveGoat2RailDestinations(saved).at(-1)?.id).toBe("terminals");
  });
});

describe("Terminals entry isolation", () => {
  it("reaches the workspace only through its lazy route (no module of src/terminals in the static entry graph)", () => {
    const graph = staticGraph(join(src, "main.tsx"));
    expect(graph.size).toBeGreaterThan(500);
    expect([...graph].filter((file) => file.includes("/src/terminals/")).map((file) => file.slice(src.length + 1))).toEqual([]);
    expect([...graph].some((file) => file.endsWith("i18n/groups/terminals.ts"))).toBe(false);
  });
});
