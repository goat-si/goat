import { act } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { afterEach, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostClient } from "../host/client.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { BotRowData } from "../host/store.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { loadWebLocale, setWebLocaleForTest } from "../i18n/index.ts";
import { BotSidebar } from "./BotSidebar.tsx";
import { ThreadHeaderBreadcrumb } from "../ThreadHeaderBreadcrumb.tsx";
import { RemainingView } from "../usage/RemainingView.tsx";
import { FleetScreen } from "../fleet/FleetScreen.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FIXED_NOW = () => new Date("2026-12-13T12:00:00Z");

const SAMPLE_BOTS: readonly BotRowData[] = [
  {
    botId: "bot-main",
    name: "GOAT",
    role: "main",
    purpose: "Main assistant",
    threadId: "thr-main",
    state: "idle",
    line: "Ready to help",
    updatedAt: "2026-12-13T11:55:00Z",
    face: { shape: "squircle", color: "goat", goat: true },
    card: null,
  },
  {
    botId: "bot-ops",
    name: "Ops Runner",
    role: "member",
    purpose: "Deploy checks",
    threadId: "thr-ops",
    state: "idle",
    line: "Monitoring fleet",
    updatedAt: "2026-12-13T11:50:00Z",
    face: { shape: "circle", color: "cobalt", goat: false },
    card: null,
  },
];

afterEach(() => {
  setWebLocaleForTest(null);
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-reduced-motion");
});

it("BotSidebar renders delayed loading skeleton, handles pinned-bot search cleanly, and offers Clear search on zero matches", async () => {
  await page.viewport(420, 720);
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  host.style.width = "260px";
  host.style.height = "640px";
  document.body.append(host);
  const root = createRoot(host);
  const ui = {
    ...DEFAULT_UI,
    mode: "bots" as const,
    botId: "bot-main",
    pinned: ["bot-main"],
  };

  try {
    // 1. Loading skeleton when connecting with empty rows
    await act(async () => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: FIXED_NOW }}>
          <BotSidebar
            rows={[]}
            ui={ui}
            setUi={() => {}}
            connection="connecting"
            onNewBot={() => {}}
            onOpenPalette={() => {}}
            owner={null} onOpenRoom={() => {}}
          />
        </HostProvider>,
      );
    });
    const loading = host.querySelector('[data-bot-roster-state="loading"]');
    expect(loading?.getAttribute("aria-busy")).toBe("true");
    expect(loading?.querySelector("[data-goat-skeleton-delay]")).not.toBeNull();

    // 2. Loaded with pinned bot: searching for pinned bot must NOT trigger empty state
    await act(async () => {
      root.render(
        <HostProvider value={{ client, desktop: false, build: null, now: FIXED_NOW }}>
          <BotSidebar
            rows={SAMPLE_BOTS}
            ui={ui}
            setUi={() => {}}
            connection="open"
            onNewBot={() => {}}
            onOpenPalette={() => {}}
            owner={null} onOpenRoom={() => {}}
          />
        </HostProvider>,
      );
    });
    const input = host.querySelector<HTMLInputElement>("[data-bot-sidebar-search]");
    expect(input).not.toBeNull();
    await page.elementLocator(input!).fill("GOAT");
    expect(host.querySelector('[data-bot-row="bot-main"]')).not.toBeNull();
    expect(host.querySelector("[data-bot-search-empty]")).toBeNull();

    // 3. Searching with 0 matches shows actionable Clear search empty state
    await page.elementLocator(input!).fill("nonexistent-xyz");
    const empty = host.querySelector("[data-bot-search-empty]");
    expect(empty?.textContent).toContain("No bots or chats match this search.");
    const clearBtn = host.querySelector<HTMLButtonElement>("[data-bot-search-empty-clear]");
    expect(clearBtn).not.toBeNull();
    expect(getComputedStyle(clearBtn!).borderTopStyle).toBe("solid");
    expect(parseFloat(getComputedStyle(clearBtn!).borderRadius)).toBeGreaterThan(0);
    await act(async () => clearBtn?.click());
    expect(input?.value).toBe("");
    expect(host.querySelector("[data-bot-search-empty]")).toBeNull();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.close();
  }
});

it("renders localized ThreadHeaderBreadcrumb, RemainingView UX states, and honors reduced-motion in Light and Dark", async () => {
  await page.viewport(960, 720);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const onRefresh = vi.fn();
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.width = "900px";
  document.body.append(host);
  const root = createRoot(host);

  try {
    for (const theme of ["light", "dark"] as const) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      await act(async () => {
        root.render(
          <div style={{ display: "flex", flexDirection: "column", gap: 16, padding: 16 }}>
            <ThreadHeaderBreadcrumb
              project="goat2"
              title="UI Polish"
              launchedBy={{ threadId: "p-1" }}
              onOpenThread={() => {}}
            />
            <RemainingView
              entries={null}
              providersRefused={null}
              quotaView={{ sections: [], quiet: [], reportingCount: 0, eligibleCount: 0 }}
              hasActiveFilter={false}
              now={FIXED_NOW().getTime()}
              timestampFormat="24-hour"
              refreshing={false}
              onRefresh={onRefresh}
              onClearProviderFilters={() => {}}
            />
            <RemainingView
              entries={[]}
              providersRefused="Not connected to the host."
              quotaView={{ sections: [], quiet: [], reportingCount: 0, eligibleCount: 0 }}
              hasActiveFilter={false}
              now={FIXED_NOW().getTime()}
              timestampFormat="24-hour"
              refreshing={false}
              onRefresh={onRefresh}
              onClearProviderFilters={() => {}}
            />
            <FleetScreen
              snapshot={null}
              unavailable={null}
              live
              tab="table"
              onTab={() => {}}
              selectedMachineId={null}
              onSelectMachine={() => {}}
              onOpenSettings={() => {}}
              updateCheck={null}
            />
          </div>,
        );
      });

      const nav = host.querySelector('nav[aria-label="스레드 경로"]');
      expect(nav).not.toBeNull();
      expect(host.textContent).toContain("상위 스레드");
      expect(host.textContent).not.toContain("Parent thread");

      const skeleton = host.querySelector("[data-usage-remaining-skeleton]");
      expect(skeleton?.getAttribute("aria-busy")).toBe("true");

      const alert = host.querySelector("[data-usage-providers-refused]");
      expect(alert?.getAttribute("role")).toBe("alert");
      expect(alert?.textContent).not.toContain("Not connected to the host.");

      // Verify reduced-motion switch disables view-enter/skeleton-delay animations cleanly
      document.documentElement.setAttribute("data-reduced-motion", "true");
      const delayed = host.querySelector("[data-goat-skeleton-delay]");
      expect(delayed).not.toBeNull();
      expect(getComputedStyle(delayed!).animationName).toBe("none");
      document.documentElement.removeAttribute("data-reduced-motion");
    }
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
