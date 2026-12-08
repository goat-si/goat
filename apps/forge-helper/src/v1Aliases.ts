// One alias map for both Vite and the generated paths in tsconfig.v1.json.
// Values are relative to apps/forge-helper and point into the workspace packages under packages/v1 (or the web
// lift for the browser-side modules aliases.json maps). Only exact v1 package exports are mapped.
// Regenerate the TypeScript projection with: node scripts/check-v1.ts --write-paths
import { readFileSync } from "node:fs";

const webAliases = JSON.parse(
  readFileSync(new URL("../../web/src/v1/aliases.json", import.meta.url), "utf8"),
) as Record<string, string>;

const aliases: Record<string, string> = Object.fromEntries(
  Object.entries(webAliases)
    .filter(([name]) => name.startsWith("@goat/"))
    .map(([name, target]) => [name, `../../${target}`]),
);

// These are the actual package.json exports at the pin, not wildcard aliases to internals.
const coreServerExports = [
  "diffFileRevisions", "discovery", "driver", "mergeMessage", "pullRequestChecks",
  "PullRequestProvider", "SourceControlHost", "firstFetchUrl", "SourceControlProvider",
  "SourceControlRateLimit",
];
for (const name of coreServerExports) {
  aliases[`@goat/source-control-core/server/${name}`] =
    `../../packages/v1/source-control-core/src/server/${name}.ts`;
}
for (const name of ["github", "gitlab", "forgejo", "bitbucket", "azure-devops", "gitcafe", "cursor-origin"]) {
  aliases[`@goat/source-control-${name}/server/driver`] =
    `../../packages/v1/source-control-${name}/src/server/driver.ts`;
}
aliases["@goat/source-control-github/server/gitHubMediaFetch.testkit"] =
  "../../packages/v1/source-control-github/src/server/gitHubMediaFetch.testkit.ts";
for (const name of ["TestSourceControlHost", "fakeSourceControlDriver"]) {
  aliases[`@goat/source-control-testing/${name}`] = `../../packages/v1/source-control-testing/src/${name}.ts`;
}
for (const name of ["HostProcess", "collectStreamText", "diffCutLines", "gitPatchPath", "randomUuid", "shell", "testing/symlinks"]) {
  aliases[`@goat/shared/${name}`] = `../../packages/v1/shared/src/${name}.ts`;
}
// The web lift uses this file in place too, but its browser alias map does not need this export.
aliases["@goat/shared/schemaJson"] = "../../packages/v1/shared/src/schemaJson.ts";

export const v1Aliases: Readonly<Record<string, string>> = Object.freeze(aliases);

export function v1TypeScriptPaths(): Record<string, string[]> {
  return Object.fromEntries(Object.entries(v1Aliases).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0)
    .map(([name, target]) => [name, [target]]));
}
