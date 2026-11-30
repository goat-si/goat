import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

// Lane F (owner 2026-11-30: desktop thread rows are GOAT 1's mobile ThreadListV2 card as is; recorded in
// scripts/v1-lift.d/sidebar.txt): v1 SidebarThreadRow takes one optional renderCard prop (the seam ThreadListV2Card draws
// the card from the row's own derived state). Without the adaptation's four hunks the lifted file is v1's byte for byte.
const V1_SHA256 = "cbdac5acf070dd7af2ab153a03f80d08972cfc6b06185b6db66c2656c3435336";
const LIFTED = fileURLToPath(new URL("../../../components/sidebar/SidebarThreadRow.tsx", import.meta.url));
const HUNKS: ReadonlyArray<readonly [adapted: string, v1: string]> = [
  [
    "  thread: SidebarThreadSummary;\n  // GOAT 2 adaptation (lane F, owner 2026-11-30, docs/DECISIONS.md; recorded in scripts/v1-lift.d/sidebar.txt): the card's\n  // content comes from GOAT 1's mobile ThreadListV2 card (seam ThreadListV2Card), given the row's own derived state; the\n  // row's surface, interaction and the rest stay v1's.\n  renderCard?: ((row: SidebarRowCardState) => ReactNode) | undefined;\n",
    "  thread: SidebarThreadSummary;\n"
  ],
  [
    "  );\n}\n\n/** What a GOAT 2 card renderer gets from the row (see SidebarThreadRowProps.renderCard). */\nexport interface SidebarRowCardState {\n  readonly props: SidebarThreadRowProps;\n  readonly renameInput: ReactNode | null;\n  readonly status: ReturnType<typeof resolveSidebarRowStatus>;\n  readonly isUnread: boolean;\n  readonly isWoke: boolean;\n  readonly showPin: boolean;\n  readonly isRegeneratingTitle: boolean;\n  readonly onAcknowledgeWoke: (event: ReactMouseEvent) => void;\n  readonly onOpenPullRequest: (event: ReactMouseEvent<HTMLElement>) => void;\n  readonly pr: NonNullable<ReturnType<typeof useLinkedThreadPullRequest>>[\"pr\"] | null;\n  readonly prProvider: NonNullable<ReturnType<typeof useLinkedThreadPullRequest>>[\"sourceControlProvider\"] | undefined;\n  readonly providerEntry: SidebarProviderEntry | null;\n  readonly showInstanceBadge: boolean;\n",
    "  );\n"
  ],
  [
    "        >\n          {props.renderCard ? props.renderCard({ props, renameInput: isRenaming ? title : null, status, isUnread, isWoke, showPin, isRegeneratingTitle, onAcknowledgeWoke: handleAcknowledgeWokeClick, onOpenPullRequest: handlePrClick, pr, prProvider: linkedPullRequestStatus?.sourceControlProvider, providerEntry, showInstanceBadge }) : (\n",
    "        >\n"
  ],
  [
    "          </div>\n          )}\n",
    "          </div>\n"
  ]
];

describe("SidebarThreadRow renderCard (recorded adaptation)", () => {
  it("is the only change to the lifted file: without it the file is v1's byte for byte", () => {
    let source = readFileSync(LIFTED, "utf8");
    for (const [adapted, v1] of HUNKS) {
      expect(source.split(adapted).length - 1).toBe(1);
      source = source.replace(adapted, () => v1);
    }
    expect(createHash("sha256").update(source).digest("hex")).toBe(V1_SHA256);
  });
});
