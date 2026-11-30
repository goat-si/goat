import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { EDITORS } from "./externalLauncher.ts";

it("keeps desktop editor IDs and schemes aligned with the lifted v1 contract", () => {
  const source = readFileSync(new URL("../../../web/src/v1/packages/contracts/src/editor.ts", import.meta.url), "utf8");
  const match = source.match(/export const EDITORS = (\[[\s\S]*?\]) as const satisfies ReadonlyArray<EditorDefinition>;/u);
  assert.ok(match, "v1 editor list must be present");
  const contract = runInNewContext(match[1]!) as Array<{ id: string; remoteScheme?: string; jetbrainsProductCode?: string }>;
  const project = (editors: ReadonlyArray<{ id: string; remoteScheme?: string; jetbrainsProductCode?: string }>) =>
    Array.from(editors, ({ id, remoteScheme, jetbrainsProductCode }) => ({ id, remoteScheme, jetbrainsProductCode }));
  assert.deepEqual(project(EDITORS), project(contract));
});
