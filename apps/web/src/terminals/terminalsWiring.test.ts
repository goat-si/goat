// New rail destinations append after Terminals so existing shortcuts keep their slots.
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
  it("keeps every earlier rail-jump slot, with Apps immediately after Terminals", () => {
    expect(GOAT2_RAIL_DESTINATIONS.slice(0, -2)).toEqual(["decisions", "usage", "pullRequests", "memory", "scheduled", "fleet", "artifacts", "media"]);
    expect(GOAT2_RAIL_DESTINATIONS.slice(-2)).toEqual(["terminals", "apps"]);
  });

  it("is shown by default and stays hidden once the person hides it", () => {
    expect(resolveGoat2RailDestinations(undefined).find((d) => d.id === "terminals")?.shown).toBe(true);
    const hidden = setGoat2RailDestinationShown(undefined, "terminals", false);
    expect(resolveGoat2RailDestinations(hidden).find((d) => d.id === "terminals")?.shown).toBe(false);
    const back = setGoat2RailDestinationShown(hidden, "terminals", true);
    expect(resolveGoat2RailDestinations(back).find((d) => d.id === "terminals")?.shown).toBe(true);
  });

  it("keeps a saved order from before Terminals existed and appends Terminals and Apps in order", () => {
    const saved = { order: ["media", "decisions", "usage"], shown: [], hidden: [] };
    expect(resolveGoat2RailDestinations(saved).map((d) => d.id).slice(0, 3)).toEqual(["media", "decisions", "usage"]);
    expect(resolveGoat2RailDestinations(saved).slice(-2).map(d => d.id)).toEqual(["terminals", "apps"]);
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
