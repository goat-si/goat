import { describe, expect, it } from "@effect/vitest";
import { CALL_TOOL_NAME, DESCRIBE_TOOL_NAME } from "./callArguments.ts";
import { AGENT_SURFACE_OTHER_NAMES, AGENT_SURFACE_RENAMED_PATHS, AGENT_SURFACE_VERBS } from "./names.gen.ts";
import { resolveAgentSurfaceName } from "./names.ts";
import { agentSurfaceRegistry, type AgentSurfaceRegistryEntry } from "./registry.ts";
import { canonicalToolName, legacyAgentSurfacePaths, resolveAgentSurfaceEntry } from "./resolve.ts";
import { metaSurfaceEntries } from "./surfaceEntries.ts";

const entries = Object.values(agentSurfaceRegistry) as ReadonlyArray<AgentSurfaceRegistryEntry>;
const keys = new Set([
  ...entries.flatMap((entry) => [entry.path, canonicalToolName(entry), entry.name, ...entry.legacyNames]),
  ...legacyAgentSurfacePaths.keys(),
]);

describe("agent surface names", () => {
  it("knows exactly the names the registry resolves (else node scripts/agent-surface-names-codegen.ts --write)", () => {
    const paths = AGENT_SURFACE_VERBS.flatMap(([resource, verbs]) => verbs.split(" ").map((verb) => [resource, verb] as const));
    const table = new Set([
      ...paths.flatMap(([resource, verb]) => [resource + "." + verb, "goat_" + resource + "_" + verb]),
      ...AGENT_SURFACE_OTHER_NAMES.flatMap(([, names]) => names.split(" ")),
      ...AGENT_SURFACE_RENAMED_PATHS.map(([legacy]) => legacy),
    ]);
    expect([...table].sort()).toEqual([...keys].sort());
  });

  it("resolves every name to the registry entry's path, resource and shipped name", () => {
    for (const key of keys) {
      const entry = resolveAgentSurfaceEntry(key);
      expect(resolveAgentSurfaceName(key), key).toEqual({ path: entry?.path, resource: entry?.resource, name: entry?.name });
    }
  });

  it("does not resolve unknown names or object members", () => {
    for (const key of ["", "thread", "thread.nope", "constructor", "__proto__", "toString"]) {
      expect(resolveAgentSurfaceName(key), key).toBeUndefined();
    }
  });

  it("names the two meta tools callArguments.ts reads as the registry does", () => {
    expect([CALL_TOOL_NAME, DESCRIBE_TOOL_NAME]).toEqual([metaSurfaceEntries.call.name, metaSurfaceEntries.describe.name]);
  });
});
