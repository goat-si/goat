import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// Lane F (owner 2026-11-30: two-line rows like v1 mobile ThreadListV2's card; recorded in scripts/v1-lift.d/sidebar.txt): v1
// SidebarThreadRow takes one optional mobileCard prop. Without the adaptation's hunks the lifted file is v1's byte for byte.
const V1_SHA256 = "cbdac5acf070dd7af2ab153a03f80d08972cfc6b06185b6db66c2656c3435336";
const LIFTED = fileURLToPath(new URL("../../../components/sidebar/SidebarThreadRow.tsx", import.meta.url));
const HUNKS: ReadonlyArray<readonly [adapted: string, v1: string]> = [
  [
    "type SidebarThreadRowProps = {\n  thread: SidebarThreadSummary;\n  // GOAT 2 adaptation (lane F, owner 2026-11-30, docs/DECISIONS.md; recorded in scripts/v1-lift.d/sidebar.txt): the card\n  // laid out like v1 mobile ThreadListV2's card row, scaled to desktop: the project icon leads the title, the meta line is\n  // inset under the title and ends with the provider icon. Two lines, as v1.\n  mobileCard?: boolean | undefined;\n",
    "type SidebarThreadRowProps = {\n  thread: SidebarThreadSummary;\n"
  ],
  [
    "            <div className=\"flex h-5 min-w-0 items-center gap-1.5\">\n              {props.mobileCard && props.project ? (\n                <ProjectFavicon project={props.project} className=\"size-[15px] shrink-0\" />\n              ) : null}\n              {providerEntry && !props.mobileCard ? (",
    "            <div className=\"flex h-5 min-w-0 items-center gap-1.5\">\n              {providerEntry ? ("
  ],
  [
    "            <div className={cn(\"mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label\", props.mobileCard && props.project && \"pl-[21px]\")}>",
    "            <div className=\"mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label\">"
  ],
  [
    "                  {shortDeviceName ? (\n                    // oxlint-disable goat/no-native-title-tooltip -- The approved device abbreviation keeps the full label in a native title.\n                    <span className=\"min-w-0 truncate\" title={props.environmentLabel ?? undefined}>\n                      {shortDeviceName}\n                    </span>\n                  ) : // oxlint-enable goat/no-native-title-tooltip\n                  null}\n                </span>\n                {providerEntry && props.mobileCard ? (\n                  <ProviderInstanceIcon\n                    driverKind={providerEntry.driverKind}\n                    displayName={providerEntry.displayName}\n                    accentColor={providerEntry.accentColor}\n                    acpRegistryAgentId={providerEntry.acpRegistryAgentId}\n                    acpRegistryIconUrl={providerEntry.acpRegistryIconUrl}\n                    showBadge={showInstanceBadge}\n                    badgeContent=\"none\"\n                    badgeClassName=\"h-2 min-w-2 px-0\"\n                    iconClassName=\"size-3.5 shrink-0 opacity-60\"\n                  />\n                ) : null}\n              </span>\n            </div>",
    "                  {shortDeviceName ? (\n                    // oxlint-disable goat/no-native-title-tooltip -- The approved device abbreviation keeps the full label in a native title.\n                    <span className=\"min-w-0 truncate\" title={props.environmentLabel ?? undefined}>\n                      {shortDeviceName}\n                    </span>\n                  ) : // oxlint-enable goat/no-native-title-tooltip\n                  null}\n                </span>\n              </span>\n            </div>"
  ]
];

describe("SidebarThreadRow mobile card layout (recorded adaptation)", () => {
  it("is the only change to the lifted file: without it the file is v1's byte for byte", () => {
    let source = readFileSync(LIFTED, "utf8");
    for (const [adapted, v1] of HUNKS) {
      expect(source.includes(adapted)).toBe(true);
      source = source.replace(adapted, v1);
    }
    expect(createHash("sha256").update(source).digest("hex")).toBe(V1_SHA256);
  });
});
