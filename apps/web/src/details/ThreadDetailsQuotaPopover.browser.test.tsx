// Real Chromium Light & Dark proof for thread-level Usage limits on a secondary account:
// primary account sits at 76% while this thread's secondary account ("Work Google") shows its own 86% 7d
// capsule and open Usage limits popover with the account label and zero leakage from the primary account.
// Antigravity shows its Gemini windows only, and the capsule its Gemini week (owner, 2026-12-26).
import "../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { memoryStorage } from "../host/outbox.ts";
import { OfflineTransport } from "../host/transport.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort, PortProviderState } from "../providers/hostProviderPort.ts";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel.tsx";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import { V1StartedThreadCanvas, V1StartedThreadDetailsProvider, V1ThreadDetailsPopover } from "./V1ThreadDetailsPopover.tsx";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
  document.documentElement.classList.remove("dark");
  document.documentElement.style.colorScheme = "";
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function antigravityEntry(instanceId: string, displayName: string, geminiUsed: number, geminiFiveHourUsed: number, claudeGptUsed: number): ServerProviderEntry {
  const base = demoProviderEntries("2026-12-13T12:00:00.000Z").find((item) => item.instanceId === "codex")!;
  const { usage: _ignoredUsage, ...baseWithoutUsage } = base;
  return {
    ...baseWithoutUsage,
    instanceId,
    driver: "antigravity",
    displayName,
    usage: {
      providerInstanceId: instanceId,
      checkedAt: "2026-12-13T12:00:00.000Z",
      windows: [
        {
          id: "gemini-weekly",
          kind: "weekly",
          label: "Gemini Models · Weekly",
          usedPercent: geminiUsed,
          resetsAt: "2026-12-18T12:00:00.000Z",
        },
        {
          id: "gemini-5h",
          kind: "session",
          label: "Gemini Models · 5-hour",
          usedPercent: geminiFiveHourUsed,
          resetsAt: "2026-12-13T15:00:00.000Z",
        },
        {
          id: "3p-weekly",
          kind: "weekly",
          label: "Claude and GPT models · Weekly",
          usedPercent: claudeGptUsed,
          resetsAt: "2026-12-18T12:00:00.000Z",
        },
        {
          id: "3p-5h",
          kind: "session",
          label: "Claude and GPT models · 5-hour",
          usedPercent: claudeGptUsed + 2,
          resetsAt: "2026-12-13T15:00:00.000Z",
        },
      ],
    },
  };
}

function providerPort(entries: ReadonlyArray<ServerProviderEntry>): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: (listener: (state: PortProviderState) => void) => {
      listener({ generation: 1, status: "live", providers: [...entries], refusal: null, providerHandoff: false });
      return () => {};
    },
    call: vi.fn(),
    dispose: vi.fn(),
  } as unknown as HostProviderPort;
}

for (const theme of ["light", "dark"] as const) {
  it(`${theme}: secondary-account thread shows its own Usage limits capsule and popover`, async () => {
    await page.viewport(420, 420);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");

    const primary = antigravityEntry("antigravity", "Primary Google", 24, 28, 30);
    const secondary = antigravityEntry("antigravity-work", "Work Google", 14, 57, 96);
    const baseCard = thread_card__example as unknown as ThreadCard;
    const secondaryCard = {
      ...baseCard,
      id: `thr-secondary-${theme}`,
      title: "Secondary Account Thread",
      engine: {
        ...baseCard.engine,
        providerInstanceId: "antigravity-work",
        modelSelection: { instanceId: "antigravity-work", model: "gemini-4-neon" },
      },
    } as ThreadCard;

    const ref = rightPanelThreadRef(secondaryCard.id);
    useRightPanelStore.getState().setThreadPanelOpen(ref, "inline", false);
    useRightPanelStore.getState().setThreadPanelOpen(ref, "popover", false);

    const frame = document.createElement("div");
    frame.style.cssText =
      "display:flex;flex-direction:column;height:420px;width:420px;position:relative;background:var(--goat2-canvas);color:var(--foreground);";
    document.body.append(frame);
    const root = createRoot(frame);
    const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
    cleanups.push(() => {
      root.unmount();
      useRightPanelStore.getState().removeThread(ref);
      client.close();
      frame.remove();
    });

    root.render(
      <HostProvider value={{ client, now: () => new Date("2026-12-13T12:00:00.000Z"), desktop: false, build: null }}>
        <ProvidersProvider port={providerPort([primary, secondary])}>
          <V1StartedThreadDetailsProvider>
            <div
              data-chat-header=""
              style={{
                alignItems: "center",
                display: "flex",
                flexShrink: 0,
                height: 44,
                justifyContent: "flex-end",
                paddingRight: 16,
              }}
            >
              <V1ThreadDetailsPopover
                threadId={secondaryCard.id}
                card={secondaryCard}
                cards={{ [secondaryCard.id]: secondaryCard }}
              />
            </div>
            <V1StartedThreadCanvas
              threadId={secondaryCard.id}
              card={secondaryCard}
              cards={{ [secondaryCard.id]: secondaryCard }}
            >
              <div style={{ flex: 1 }} />
            </V1StartedThreadCanvas>
          </V1StartedThreadDetailsProvider>
        </ProvidersProvider>
      </HostProvider>,
    );

    const toggle = () => frame.querySelector<HTMLButtonElement>('[aria-label="Toggle thread details panel"]');
    await expect.poll(toggle).not.toBeNull();
    await userEvent.click(toggle()!);

    const quotaCapsule = () => document.querySelector<HTMLElement>('[data-thread-details-panel="popover"] [data-telemetry-quota]');
    await expect.poll(quotaCapsule).not.toBeNull();
    expect(quotaCapsule()?.textContent).toBe("86%7d");
    expect(quotaCapsule()?.textContent).not.toContain("76%");
    expect(quotaCapsule()?.textContent).not.toContain("72%");

    await userEvent.hover(quotaCapsule()!);
    const popover = () => document.querySelector<HTMLElement>("[data-telemetry-quota-popover]");
    await expect.poll(popover).not.toBeNull();
    await expect
      .poll(() => {
        const popupEl = popover()?.closest<HTMLElement>('[data-slot="tooltip-popup"]');
        return popupEl ? Number.parseFloat(getComputedStyle(popupEl).opacity) : 0;
      })
      .toBeGreaterThanOrEqual(0.99);
    expect(document.querySelector("[data-telemetry-quota-account]")?.textContent).toBe("Work Google");
    expect(popover()?.textContent).toContain("Gemini Models");
    expect(popover()?.textContent).toContain("86%");
    expect(popover()?.textContent).toContain("43%");
    expect(popover()?.textContent).not.toContain("Claude");
    expect(quotaCapsule()?.getAttribute("aria-label")).not.toContain("Claude");

    await page.screenshot({ path: `../../.vitest/thread-usage-limits-${theme}.png` });
  });
}
