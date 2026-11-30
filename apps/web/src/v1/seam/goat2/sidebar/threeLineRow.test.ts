import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// Lane F (owner 2026-11-30, three-line rows like v1 mobile ThreadListV2; recorded in scripts/v1-lift.d/sidebar.txt): v1 SidebarThreadRow
// takes one optional preview prop. Without the adaptation's hunks the lifted file is v1's byte for byte.
const V1_SHA256 = "cbdac5acf070dd7af2ab153a03f80d08972cfc6b06185b6db66c2656c3435336";
const LIFTED = fileURLToPath(new URL("../../../components/sidebar/SidebarThreadRow.tsx", import.meta.url));
const HUNKS: ReadonlyArray<readonly [adapted: string, v1: string]> = [
  [
    "type SidebarThreadRowProps = {\n  thread: SidebarThreadSummary;\n  // GOAT 2 adaptation (lane F, owner 2026-11-30, docs/DECISIONS.md; recorded in scripts/v1-lift.d/sidebar.txt): a third\n  // line like v1 mobile ThreadListV2. Set (null included), the card row is three lines: the title with its status, this\n  // one-line preview, then the meta line led by the project icon and branch and ended by the provider icon.\n  preview?: string | null | undefined;\n",
    "type SidebarThreadRowProps = {\n  thread: SidebarThreadSummary;\n"
  ],
  [
    "                props.preview !== undefined\n                  ? \"[content-visibility:auto] [contain-intrinsic-size:auto_74px]\"\n                  : \"[content-visibility:auto] [contain-intrinsic-size:auto_54px]\",",
    "                \"[content-visibility:auto] [contain-intrinsic-size:auto_54px]\","
  ],
  [
    "          <div className={cn(\"relative z-10 px-(--sidebar-row-content-inset) py-(--sidebar-content-inset)\", props.preview !== undefined ? \"h-[4.625rem]\" : \"h-[3.375rem]\")}>\n            <div className=\"flex h-5 min-w-0 items-center gap-1.5\">\n              {providerEntry && props.preview === undefined ? (",
    "          <div className=\"relative z-10 h-[3.375rem] px-(--sidebar-row-content-inset) py-(--sidebar-content-inset)\">\n            <div className=\"flex h-5 min-w-0 items-center gap-1.5\">\n              {providerEntry ? ("
  ],
  [
    "            {props.preview !== undefined ? (\n              <div className=\"mt-0.5 flex h-4 min-w-0 items-center text-xs text-muted-foreground\">\n                <span className=\"min-w-0 flex-1 truncate\" data-sidebar-row-preview=\"\">\n                  {props.preview}\n                </span>\n              </div>\n            ) : null}\n            <div className=\"mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label\">\n              {props.preview !== undefined && props.project ? (\n                <ProjectFavicon project={props.project} className=\"size-[15px] shrink-0\" />\n              ) : null}\n              <span className=\"min-w-0 flex-1 truncate\">\n                {sidebarFolderName(props.project?.workspaceRoot) ?? props.projectDisplayName}\n                {props.preview !== undefined && thread.branch ? ` · ${thread.branch}` : null}\n              </span>",
    "            <div className=\"mt-0.5 flex h-4 min-w-0 items-center gap-1.5 text-xs text-secondary-label\">\n              <span className=\"min-w-0 flex-1 truncate\">\n                {sidebarFolderName(props.project?.workspaceRoot) ?? props.projectDisplayName}\n              </span>"
  ],
  [
    "                  {shortDeviceName ? (\n                    // oxlint-disable goat/no-native-title-tooltip -- The approved device abbreviation keeps the full label in a native title.\n                    <span className=\"min-w-0 truncate\" title={props.environmentLabel ?? undefined}>\n                      {shortDeviceName}\n                    </span>\n                  ) : // oxlint-enable goat/no-native-title-tooltip\n                  null}\n                </span>\n                {providerEntry && props.preview !== undefined ? (\n                  <ProviderInstanceIcon\n                    driverKind={providerEntry.driverKind}\n                    displayName={providerEntry.displayName}\n                    accentColor={providerEntry.accentColor}\n                    acpRegistryAgentId={providerEntry.acpRegistryAgentId}\n                    acpRegistryIconUrl={providerEntry.acpRegistryIconUrl}\n                    showBadge={showInstanceBadge}\n                    badgeContent=\"none\"\n                    badgeClassName=\"h-2 min-w-2 px-0\"\n                    iconClassName=\"size-3.5 shrink-0 opacity-60\"\n                  />\n                ) : null}\n              </span>\n            </div>",
    "                  {shortDeviceName ? (\n                    // oxlint-disable goat/no-native-title-tooltip -- The approved device abbreviation keeps the full label in a native title.\n                    <span className=\"min-w-0 truncate\" title={props.environmentLabel ?? undefined}>\n                      {shortDeviceName}\n                    </span>\n                  ) : // oxlint-enable goat/no-native-title-tooltip\n                  null}\n                </span>\n              </span>\n            </div>"
  ],
  [
    "        : status === \"approval\"\n          ? {\n              label: \"Approval\",\n              icon: \"approval\" as const,\n              // GOAT 2 three-line rows (owner 2026-11-30): only Input and Approval are blue.\n              className: props.preview !== undefined ? \"text-info-foreground\" : \"text-warning-foreground\",\n            }",
    "        : status === \"approval\"\n          ? {\n              label: \"Approval\",\n              icon: \"approval\" as const,\n              className: \"text-warning-foreground\",\n            }"
  ]
];

describe("SidebarThreadRow preview line (recorded adaptation)", () => {
  it("is the only change to the lifted file: without it the file is v1's byte for byte", () => {
    let source = readFileSync(LIFTED, "utf8");
    for (const [adapted, v1] of HUNKS) {
      expect(source.includes(adapted)).toBe(true);
      source = source.replace(adapted, v1);
    }
    expect(createHash("sha256").update(source).digest("hex")).toBe(V1_SHA256);
  });
});
