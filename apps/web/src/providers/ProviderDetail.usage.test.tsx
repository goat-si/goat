import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { UsageSection } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";
import { fleetRowFor } from "../usage/useFleetUsage.ts";

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

function entryWithUsage(usage?: ServerProviderEntry["usage"]): ServerProviderEntry {
  const base = demoProviderEntries(AT).find((entry) => entry.instanceId === "cursor")!;
  if (usage === undefined) {
    const { usage: _removed, ...rest } = base;
    return rest;
  }
  return { ...base, usage };
}

describe("ProviderDetail UsageSection", () => {
  it("omits the section cleanly when usage is absent or has no windows", () => {
    expect(renderToStaticMarkup(<UsageSection e={entryWithUsage(undefined)} now={NOW} />)).toBe("");
    expect(
      renderToStaticMarkup(
        <UsageSection
          e={entryWithUsage({
            providerInstanceId: "cursor",
            checkedAt: AT,
            windows: [],
          })}
          now={NOW}
        />,
      ),
    ).toBe("");
  });

  it("renders calm unavailable row with timestamp", () => {
    const html = renderToStaticMarkup(
      <UsageSection
        e={entryWithUsage({
          providerInstanceId: "cursor",
          checkedAt: AT,
          windows: [],
          status: "unavailable",
        })}
        now={NOW}
      />,
    );
    expect(html).toContain("Usage");
    expect(html).toContain("Usage limits unavailable");
    expect(html).toContain("As of ");
  });

  it("renders usage windows with progress bars, countdowns, and clamped percentages", () => {
    const html = renderToStaticMarkup(
      <UsageSection
        e={entryWithUsage({
          providerInstanceId: "cursor",
          checkedAt: AT,
          windows: [
            {
              id: "totalPercentUsed",
              kind: "monthly",
              label: "Overall",
              usedPercent: 35.4,
              resetsAt: "2026-11-30T15:30:00.000Z",
            },
            {
              id: "autoPercentUsed",
              kind: "monthly",
              label: "Cursor Models",
              usedPercent: 140,
              resetsAt: "2026-11-30T11:50:00.000Z",
            },
            {
              id: "apiPercentUsed",
              kind: "monthly",
              label: "Other Models",
              usedPercent: -20,
              resetsAt: "2026-12-02T14:00:00.000Z",
            },
          ],
        })}
        now={NOW}
      />,
    );

    expect(html).toContain("Overall");
    expect(html).toContain("65% left");
    expect(html).toContain('aria-valuenow="65"');
    expect(html).toContain("Resets in 3h 30m");

    expect(html).toContain("Cursor Models");
    expect(html).toContain("0% left");
    expect(html).toContain('aria-valuenow="0"');
    expect(html).toContain("Resetting");

    expect(html).toContain("Other Models");
    expect(html).toContain("100% left");
    expect(html).toContain('aria-valuenow="100"');
    expect(html).toContain("Resets in 2d 2h");

    expect(html).toContain("As of ");
  });

  it("marks stale snapshots calmly alongside reset status", () => {
    const html = renderToStaticMarkup(
      <UsageSection
        e={entryWithUsage({
          providerInstanceId: "muse",
          checkedAt: AT,
          status: "stale",
          windows: [
            {
              id: "session",
              kind: "session",
              label: "Session",
              usedPercent: 40,
              resetsAt: "2026-11-30T12:25:00.000Z",
            },
            {
              id: "weekly",
              kind: "weekly",
              label: "Weekly",
              usedPercent: 80,
            },
          ],
        })}
        now={NOW}
      />,
    );

    expect(html).toContain("Session");
    expect(html).toContain("60% left");
    expect(html).toContain("Stale · Resets in 25m");
    expect(html).toContain("Weekly");
    expect(html).toContain("20% left");
    expect(html).toContain(">Stale<");
  });
  it("shows the freshest reading of the same account from another machine and lists its machines", () => {
    const KEY = "acct1_209ea5a025a585fb35f58fc2277231cf";
    const e = entryWithUsage({
      providerInstanceId: "cursor",
      checkedAt: "2026-11-30T11:30:00.000Z",
      windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 10 }],
      accountKey: KEY,
      accountLabel: "d\u2022\u2022\u2022@example.com",
    });
    const row = fleetRowFor(
      "cursor",
      KEY,
      [
        {
          machine: { nodeId: "here", name: "Mac Studio" },
          state: "online",
          providers: [{ instanceId: "cursor", driver: "cursor", usage: e.usage! }],
        },
        {
          machine: { nodeId: "cc-04", name: "cc-04" },
          state: "online",
          lastSeenAt: AT,
          providers: [
            {
              instanceId: "cursor",
              driver: "cursor",
              usage: { ...e.usage!, checkedAt: "2026-11-30T11:58:00.000Z", windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 60 }] },
            },
          ],
        },
      ],
      NOW,
    );
    expect(row).not.toBeNull();
    const html = renderToStaticMarkup(<UsageSection e={e} now={NOW} fleet={{ row: row!, localNodeId: "here" }} />);
    expect(html).toContain("40% left");
    expect(html).toContain("From cc-04 \u00b7 2 min ago");
    expect(html).toContain("Same account on 2 machines: Mac Studio (this machine) \u00b7 30 min ago, cc-04 \u00b7 2 min ago");
    // Another account, or the same account on this machine alone: no fleet row.
    expect(fleetRowFor("cursor", "acct1_00112233445566778899aabbccddeeff", [], NOW)).toBeNull();
    expect(fleetRowFor("cursor", undefined, [], NOW)).toBeNull();
  });

  it("greys this machine's own reading once it is older than five minutes, like the fleet view", () => {
    const old = renderToStaticMarkup(
      <UsageSection
        e={entryWithUsage({
          providerInstanceId: "cursor",
          checkedAt: "2026-11-30T11:50:00.000Z",
          windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 10 }],
        })}
        now={NOW}
      />,
    );
    expect(old).toContain("var(--goat2-status-idle");
    expect(old).toContain("Stale");
  });
});
