// The one-line forwarders that Part 13 leaves behind when a module moves into @goat2/client
// (export * from "@goat2/client/..."): each must hand its callers the moved module itself. Same export names, so
// nothing was lost on the way (a default export would be: export * does not forward it), and the same bindings, so the
// resolver loads one module instance and module state (caches, registries, undo stacks) stays shared.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";

const packagesDir = NodePath.resolve(NodePath.dirname(fileURLToPath(import.meta.url)), "../..");
const FORWARDER = /^(?:[ \t]*\/\/[^\n]*\n|[ \t]*\n)*export \* from "(@goat2\/client\/[^"]+)";\s*$/u;

function forwardersIn(dir: string): Array<{ readonly file: string; readonly target: string }> {
  const found: Array<{ readonly file: string; readonly target: string }> = [];
  for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
    const path = NodePath.join(dir, entry.name);
    if (entry.isDirectory()) {
      found.push(...forwardersIn(path));
    } else if (entry.name.endsWith(".ts") && !entry.name.endsWith(".d.ts") && !entry.name.includes(".test.")) {
      const target = FORWARDER.exec(NodeFS.readFileSync(path, "utf8"))?.[1];
      if (target !== undefined) found.push({ file: path, target });
    }
  }
  return found;
}

const forwarders = ["client-runtime", "shared"].flatMap((pkg) => forwardersIn(NodePath.join(packagesDir, pkg, "src")));

describe("forwarders into @goat2/client", () => {
  it("finds the forwarders the moves left behind", () => {
    expect(forwarders.length).toBeGreaterThan(100);
  });

  it.each(forwarders.map(({ file, target }) => [NodePath.relative(packagesDir, file), file, target] as const))(
    "%s re-exports its target's own bindings",
    async (_name, file, target) => {
      const viaForwarder = (await import(file)) as Record<string, unknown>;
      const moved = (await import(target)) as Record<string, unknown>;
      expect(Object.keys(viaForwarder).sort()).toEqual(Object.keys(moved).sort());
      for (const name of Object.keys(moved)) expect(viaForwarder[name], name).toBe(moved[name]);
    },
  );
});
