// Real Chromium 280px screen test for Option D ThreadDetailsTelemetryStrip wrapped in V1Boundary ([data-v1] CSS):
// verifies exact 1-line compact height inside THREAD_DETAILS_CARD_WIDTH (280px), zero horizontal overflow
// in both healthy and strained states, full-width 256px popover viewports, and interactive hover popovers.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { FleetSnapshot } from "@goat2/contracts-rs";

const feed = vi.hoisted(() => ({ snapshot: null as unknown }));
vi.mock("../../hostLoad", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../hostLoad")>()),
  useFleetLoad: (enabled = true) => ({ snapshot: enabled ? feed.snapshot : null, connected: enabled }),
}));

import { V1Boundary } from "../../V1Boundary";
import { ThreadDetailsTelemetryStrip, type QuotaWindowMetric } from "./ThreadDetailsTelemetry";

const cleanup: Array<() => void> = [];
afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  document.body.innerHTML = "";
});

function buildSnapshot(strained: boolean) {
  const since = "2026-12-06T00:00:00Z";
  return {
    machines: [
      {
        status: { machine: { nodeId: "here", name: "Studio" }, state: "online", path: null, protocolVersion: 1 },
        sample: {
          cpuPercent: strained ? 94 : 13,
          memoryUsedBytes: (strained ? 59.5 : 39.2) * 1024 ** 3,
          memoryTotalBytes: 64 * 1024 ** 3,
          loadPerCore: strained ? 12.1 : 0.2,
          disk: {
            level: strained ? "critical" : "ok",
            since,
            availableBytes: (strained ? 36 : 290) * 1024 ** 3,
            totalBytes: 1000 * 1024 ** 3,
          },
          maxThreads: null,
          heavySlots: 0,
          pressure: {
            level: strained ? "critical" : "ok",
            since,
            reasons: strained ? [{ signal: "memory", level: "critical", message: "memory high" }] : [],
            loadPerCore: strained ? 12.1 : 0.2,
            eventLoopDelayMs: null,
          },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
        },
      },
    ],
  } as unknown as FleetSnapshot;
}

/**
 * Moves the pointer to a fixed spot outside every trigger. The Playwright pointer survives across test files in the
 * shared Chromium page and stays where the last hover left it, so a strip can render under a resting pointer:
 * Chromium then fires mouseenter on the new trigger after layout and Base UI opens the popover before any hover.
 * The spot is hovered by its test id: a locator built from the element is positional (`div:nth-child(3)`) and matches
 * popover rows as well once a popover opens or closes before the hover lands.
 */
async function parkPointer(): Promise<void> {
  if (document.querySelector('[data-testid="thread-details-pointer-park"]') === null) {
    const spot = document.createElement("div");
    spot.dataset.testid = "thread-details-pointer-park";
    spot.style.cssText = "position:fixed;right:0;bottom:0;width:8px;height:8px;";
    document.body.append(spot);
  }
  await userEvent.hover(page.getByTestId("thread-details-pointer-park"));
}

/**
 * Mounts the strip in a 280px card. remount() renders the same props under a new key, so the strip gets a fresh
 * TooltipProvider: its delay group is cold and the next open pays the trigger's own delay, never the instant phase
 * (Base UI opens a tooltip with no delay for 300 ms after another tooltip of the same provider closes).
 */
function mountStrip(now: number) {
  const card = document.createElement("div");
  card.style.cssText = "width:280px;margin:24px auto;border:1px solid #ddd;border-radius:12px;";
  document.body.append(card);
  const root = createRoot(card);
  let generation = 0;
  let props: { showMachineLoad: boolean; quota: readonly QuotaWindowMetric[] } = { showMachineLoad: true, quota: [] };
  const draw = () =>
    act(async () =>
      root.render(
        <V1Boundary key={generation}>
          <ThreadDetailsTelemetryStrip
            quotaWindows={props.quota}
            machineNodeId={null}
            showMachineLoad={props.showMachineLoad}
            now={now}
          />
        </V1Boundary>,
      ),
    );
  cleanup.push(() => {
    root.unmount();
    card.remove();
  });
  return {
    card,
    render: (showMachineLoad: boolean, quota: readonly QuotaWindowMetric[]) => {
      props = { showMachineLoad, quota };
      return draw();
    },
    remount: () => {
      generation += 1;
      return draw();
    },
  };
}

/**
 * Milliseconds from the trigger's pointerenter to the popover's first appearance: the strip's own cold open latency.
 * Base UI's hover delay starts at pointerenter, which happens inside userEvent.hover(); that call's own round trip
 * to the browser took 400-490 ms on a loaded runner, so a clock started before or after it would either fail on
 * runner load or hide part of a real delay. The popover itself opens about 8 ms after the pointer enters.
 * The pointer is parked before the strip remounts: a strip rendered under a resting pointer opens its popover
 * before the observer starts, which adds no node later and fires no pointerenter on hover (ci-full 48717857800
 * failed that way). The remount also drops any open popover and gives the strip a cold delay group.
 */
async function hoverOpenLatency(
  strip: { readonly card: HTMLElement; readonly remount: () => Promise<void> },
  triggerSelector: string,
  popoverSelector: string,
): Promise<number> {
  await parkPointer();
  await strip.remount();
  await expect.poll(() => document.querySelector(popoverSelector)).toBeNull();
  const trigger = strip.card.querySelector<HTMLElement>(triggerSelector)!;
  let enteredAt: number | null = null;
  let openedAt: number | null = null;
  const onEnter = () => {
    enteredAt ??= performance.now();
  };
  trigger.addEventListener("pointerenter", onEnter);
  const observer = new MutationObserver(() => {
    if (openedAt === null && document.querySelector(popoverSelector)) openedAt = performance.now();
  });
  observer.observe(document.body, { childList: true, subtree: true });
  try {
    await userEvent.hover(trigger);
    await expect.poll(() => openedAt, { timeout: 2000 }).not.toBeNull();
  } finally {
    observer.disconnect();
    trigger.removeEventListener("pointerenter", onEnter);
  }
  if (enteredAt === null || openedAt === null) throw new Error(`no pointerenter or no ${popoverSelector} after hover`);
  return openedAt - enteredAt;
}

it("fits 1-line inside real [data-v1] 280px card in both healthy and strained states and fills 256px hover popovers", async () => {
  await page.viewport(640, 480);
  const now = Date.parse("2026-12-06T12:00:00Z");
  feed.snapshot = buildSnapshot(false);
  const windows: QuotaWindowMetric[] = [
    { id: "wk", label: "Gemini Models · Weekly", shortLabel: "7d", remaining: 86, resetsAt: "2026-12-09T16:00:00Z" },
    { id: "5h", label: "Gemini Models · 5-hour", shortLabel: "5h", remaining: 43, resetsAt: "2026-12-06T14:18:00Z" },
  ];

  const strip = mountStrip(now);
  const { card, render } = strip;

  await render(true, windows);
  const row = () => card.querySelector<HTMLElement>("[data-thread-details-telemetry]")!;
  expect(row()).not.toBeNull();
  expect(row().getBoundingClientRect().height).toBeLessThan(48);
  expect(row().scrollWidth).toBeLessThanOrEqual(row().clientWidth);

  // Hover Quota capsule -> opens immediately (never Base UI's 600ms fallback) and shows localized reset duration.
  const quotaOpenMs = await hoverOpenLatency(strip, "[data-telemetry-quota]", "[data-telemetry-quota-popover]");
  await expect.poll(() => document.querySelector("[data-telemetry-quota-popover]")?.textContent ?? "").toContain("Gemini Models · Weekly");
  expect(quotaOpenMs).toBeLessThan(400);
  const quotaPopover = document.querySelector<HTMLElement>("[data-telemetry-quota-popover]")!;
  expect(quotaPopover.textContent).toContain("43% left");
  expect(quotaPopover.textContent).toContain("2h 18m");
  expect(quotaPopover.getBoundingClientRect().width).toBeGreaterThan(220);

  // Hover Host 3-ring capsule -> opens immediately (never Base UI's 600ms fallback) and lists CPU, Memory, Disk.
  const hostOpenMs = await hoverOpenLatency(strip, "[data-machine-load='local']", "[data-machine-load-popover]");
  await expect.poll(() => document.querySelector("[data-machine-load-popover]")?.textContent ?? "").toContain("13%");
  expect(hostOpenMs).toBeLessThan(400);
  const hostPopover = document.querySelector<HTMLElement>("[data-machine-load-popover]")!;
  expect(hostPopover.textContent).toContain("64");
  expect(hostPopover.textContent).toContain("290");
  expect(hostPopover.getBoundingClientRect().width).toBeGreaterThan(220);

  // Under critical load (Quota + strained Host badge), strip stays 1-line and never overflows 280px.
  feed.snapshot = buildSnapshot(true);
  await render(true, [
    { id: "5h", label: "Gemini Models · 5-hour", shortLabel: "5h", remaining: 6, resetsAt: "2026-12-06T12:19:00Z" },
  ]);
  expect(row().getBoundingClientRect().height).toBeLessThan(48);
  expect(row().scrollWidth).toBeLessThanOrEqual(row().clientWidth);
  expect(card.querySelector("[data-machine-load='local']")?.textContent).toContain("96%");

  // Under long composite labels ("Claude and GPT models · Weekly" vs "· 5-hour"), both window suffixes stay unclipped.
  await render(true, [
    { id: "wk-long", label: "Claude and GPT models · Weekly", shortLabel: "7d", remaining: 100, resetsAt: "2026-12-09T16:00:00Z" },
    { id: "5h-long", label: "Claude and GPT models · 5-hour", shortLabel: "5h", remaining: 100, resetsAt: "2026-12-06T14:18:00Z" },
  ]);
  await hoverOpenLatency(strip, "[data-telemetry-quota]", "[data-telemetry-quota-popover]");
  const suffixes = [...document.querySelectorAll<HTMLElement>("[data-telemetry-quota-window-suffix]")];
  expect(suffixes.map((el) => el.textContent)).toEqual(["Weekly", "5-hour"]);
  for (const suffix of suffixes) {
    expect(suffix.scrollWidth).toBeLessThanOrEqual(suffix.clientWidth + 1);
  }

  // Single-capsule modes (Quota-only, Host-only) stay compact inside 280px.
  await render(false, windows);
  expect(card.querySelector("[data-telemetry-quota]")).not.toBeNull();
  expect(card.querySelector("[data-machine-load]")).toBeNull();
  expect(row().getBoundingClientRect().height).toBeLessThan(48);

  await render(true, []);
  expect(card.querySelector("[data-telemetry-quota]")).toBeNull();
  expect(card.querySelector("[data-machine-load='local']")).not.toBeNull();
  expect(row().getBoundingClientRect().height).toBeLessThan(48);
});

it("times a cold open when the strip renders under a resting pointer", async () => {
  // The pointer outlives a test file, so a strip can mount under it; Chromium then opens the popover after layout.
  await page.viewport(640, 480);
  feed.snapshot = buildSnapshot(false);
  const strip = mountStrip(Date.parse("2026-12-06T12:00:00Z"));
  await strip.render(false, [
    { id: "wk", label: "Gemini Models · Weekly", shortLabel: "7d", remaining: 86, resetsAt: "2026-12-09T16:00:00Z" },
  ]);
  await userEvent.hover(strip.card.querySelector<HTMLElement>("[data-telemetry-quota]")!);
  await expect.poll(() => document.querySelector("[data-telemetry-quota-popover]")).not.toBeNull();
  await strip.remount();
  await expect.poll(() => document.querySelector("[data-telemetry-quota-popover]")).not.toBeNull();

  const openMs = await hoverOpenLatency(strip, "[data-telemetry-quota]", "[data-telemetry-quota-popover]");
  expect(openMs).toBeLessThan(400);
});
