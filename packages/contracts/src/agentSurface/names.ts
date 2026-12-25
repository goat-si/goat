// Resolves a path or tool name to its path, resource and shipped name without the registry's descriptions, guides and
// examples, which only a server reads. The web app parses this before its first frame (#7115); names.test.ts proves every
// name resolves as resolveAgentSurfaceEntry (resolve.ts) resolves it.
import { AGENT_SURFACE_OTHER_NAMES, AGENT_SURFACE_RENAMED_PATHS, AGENT_SURFACE_VERBS } from "./names.gen.ts";

export interface AgentSurfaceName {
  readonly path: string;
  readonly resource: string;
  readonly name: string;
}

const byName = new Map<string, AgentSurfaceName>();
const otherNames = new Map(AGENT_SURFACE_OTHER_NAMES);
for (const [resource, verbs] of AGENT_SURFACE_VERBS) {
  for (const verb of verbs.split(" ")) {
    const path = `${resource}.${verb}`;
    const canonical = `goat_${resource}_${verb}`;
    const names = otherNames.get(path)?.split(" ") ?? [canonical];
    const value = { path, resource, name: names[0] ?? canonical };
    for (const name of [path, canonical, ...names]) byName.set(name, value);
  }
}
for (const [legacy, path] of AGENT_SURFACE_RENAMED_PATHS) {
  const value = byName.get(path);
  if (value !== undefined) byName.set(legacy, value);
}

/** The entry a path, canonical name, legacy tool name, or renamed path names, as far as a client needs it. */
export const resolveAgentSurfaceName = (pathOrName: string): AgentSurfaceName | undefined => byName.get(pathOrName);

/** Every name that resolves (names.test.ts). */
export const agentSurfaceNameKeys = (): ReadonlyArray<string> => [...byName.keys()];
