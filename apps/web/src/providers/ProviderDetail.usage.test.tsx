// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { UsageSection } from "./ProviderDetail.tsx";
import type { MachineRef } from "@goat2/contracts-rs";
import { webT } from "../i18n/index.ts";
import { installProviderPort } from "../providerPort.ts";
import { ScopedProviderEntries } from "./context.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

function entryWithUsage(usage?: ServerProviderEntry["usage"]): ServerProviderEntry {
  const base = demoProviderEntries(AT).find((entry) => entry.instanceId === "opencode")!;
  if (usage === undefined) {
    const { usage: _removed, ...rest } = base;
    return rest;
  }
  return { ...base, usage };
}

describe("ProviderDetail UsageSection", () => {
  it("lists Antigravity's Gemini windows only, and nothing when it reports no Gemini window", () => {
    const claude = { id: "3p-weekly", kind: "weekly" as const, label: "Claude and GPT models · Weekly", usedPercent: 96 };
    const gemini = { id: "gemini-weekly", kind: "weekly" as const, label: "Gemini Models · Weekly", usedPercent: 14 };
    const html = (...windows: Array<typeof claude | typeof gemini>) => renderToStaticMarkup(
      <UsageSection e={{ ...entryWithUsage({ providerInstanceId: "antigravity", checkedAt: AT, windows }), driver: "antigravity" }} now={NOW} />);
    expect(html(gemini, claude)).toContain("86% left");
    expect(html(gemini, claude)).not.toContain("Claude and GPT");
    expect(html(claude)).toBe("");
  });

  it("omits Aside built-in subscription weekly windows while still rendering spendable add-on credits", () => {
    const weekly = { id: "weekly", kind: "weekly" as const, label: "Free · Weekly", usedPercent: 100, exhausted: true };
    expect(
      renderToStaticMarkup(
        <UsageSection
          e={{ ...entryWithUsage({ providerInstanceId: "aside", checkedAt: AT, windows: [weekly] }), instanceId: "aside", driver: "aside" }}
          now={NOW}
        />,
      ),
    ).toBe("");
    const withCredits = renderToStaticMarkup(
      <UsageSection
        e={{
          ...entryWithUsage({
            providerInstanceId: "aside",
            checkedAt: AT,
            windows: [weekly],
            credits: { hasCredits: true, unlimited: false, balance: "12.5" },
          }),
          instanceId: "aside",
          driver: "aside",
        }}
        now={NOW}
      />,
    );
    expect(withCredits).toContain("Extra credits: 12.5");
    expect(withCredits).not.toContain("Free");
    expect(withCredits).not.toContain("Weekly");
  });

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

  describe("credits and limit resets", () => {
    const ANA = "acct1_0123456789abcdef0123456789abcdef";
    const BEA = "acct1_fedcba9876543210fedcba9876543210";
    const codex = (usage: Partial<NonNullable<ServerProviderEntry["usage"]>>): ServerProviderEntry =>
      ({ ...entryWithUsage({ providerInstanceId: "codex", checkedAt: AT, windows: [], accountKey: ANA, ...usage }), instanceId: "codex", driver: "codex" });
    let root: Root | null = null;
    let container: HTMLElement;
    const show = async (e: ServerProviderEntry, machine: MachineRef | null = null) => {
      root ??= createRoot(container);
      await act(async () => root?.render(<ScopedProviderEntries entries={[e]} machine={machine}><UsageSection e={e} now={NOW} /></ScopedProviderEntries>));
    };
    const render = async (e: ServerProviderEntry, machine: MachineRef | null = null) => { await show(e, machine); return container.innerHTML; };
    const press = async (name: string) => {
      const button = [...document.querySelectorAll("button")].find((b) => b.textContent === name);
      expect(button, name).toBeDefined();
      await act(async () => button?.click());
    };
    beforeEach(() => { container = document.body.appendChild(document.createElement("div")); });
    afterEach(async () => {
      await act(async () => root?.unmount());
      root = null;
      container.remove();
      installProviderPort(null);
    });
    const resetCredits = { availableCount: 2, nextExpiresAt: "2026-11-30T13:00:00.000Z", nextCreditId: "credit-1" };

    it("shows extra credits and offers a reset, also when the account reports no window", async () => {
      const html = await render(codex({ credits: { hasCredits: true, unlimited: false, balance: "$5" }, resetCredits }));
      expect(html).toContain("Extra credits: $5");
      expect(html).toContain("2 reset credits banked");
      expect(html).toContain("Use reset");
      expect(html).toContain("As of ");
    });

    it("shows each of them alone", async () => {
      const credits = await render(codex({ credits: { hasCredits: true, unlimited: true } }));
      expect(credits).toContain("Extra credits: Unlimited");
      expect(credits).not.toContain("reset");
      expect(await render(codex({ resetCredits }))).not.toContain("Extra credits");
    });

    it("stays away when there is nothing to spend", async () => {
      expect(await render(codex({ credits: { hasCredits: false, unlimited: false } }))).toBe("");
      expect(await render(codex({ resetCredits: { availableCount: 0 } }))).toBe("");
    });

    it("only counts the resets where this host cannot use them", async () => {
      const html = await render(codex({ resetCredits }), { nodeId: "n2", name: "Studio" });
      expect(html).toContain("Limit resets left: 2");
      expect(html).not.toContain("<button");
      const other = { ...codex({ resetCredits }), driver: "cursor" };
      expect(await render(other)).not.toContain("<button");
      const unnamed = codex({ resetCredits });
      delete unnamed.usage?.accountKey;
      expect(await render(unnamed)).not.toContain("<button");
    });

    it("uses a reset only after the person confirmed, and says so once none is left", async () => {
      const call = vi.fn(async () => ({ outcome: "reset" }));
      installProviderPort({ call, subscribe: () => () => {}, watch: () => () => {} });
      await show(codex({ resetCredits: { ...resetCredits, availableCount: 1 } }));
      await press("Use reset");
      expect(call).not.toHaveBeenCalled();
      await press("Use credit");
      expect(call.mock.calls).toEqual([["provider.consumeResetCredit", { instanceId: "codex", accountKey: ANA, creditId: "credit-1" }]]);
      const window = { id: "primary", kind: "session" as const, label: "Session", usedPercent: 0 };
      for (const read of [{ windows: [window] }, {}, { status: "unavailable" as const }]) {
        await show(codex(read));
        expect(container.textContent).toContain(webT("usageView.creditReset"));
        expect(container.textContent).not.toContain("Use reset");
      }
    });

    it("does not carry a confirmation over to the account that signs in meanwhile", async () => {
      const call = vi.fn(async () => ({ outcome: "reset" }));
      installProviderPort({ call, subscribe: () => () => {}, watch: () => () => {} });
      await show(codex({ resetCredits }));
      await press("Use reset");
      const confirm = [...document.querySelectorAll("button")].find((b) => b.textContent === "Use credit");
      await show(codex({ resetCredits, accountKey: BEA }));
      await act(async () => confirm?.click());
      expect(call).not.toHaveBeenCalledWith("provider.consumeResetCredit", expect.objectContaining({ accountKey: BEA }));
      expect(container.textContent).toContain("Use reset");
    });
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
});
