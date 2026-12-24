import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { demoProviderEntries } from "./host/fakeProviders.ts";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { ProvidersProvider } from "./providers/context.tsx";
import type { HostProviderPort } from "./providers/hostProviderPort.ts";
import { ContextUsageRing } from "./threads/ContextUsageRing.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

it("keeps the composer footer and input position fixed when usage updates and the popover opens", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const render = (used: number) => <div style={{ width: 480 }}><div data-editor style={{ height: 80 }}>Composer</div><div data-footer style={{ display: "flex", alignItems: "center" }}><ContextUsageRing usage={{ usedTokens: used, maxTokens: 100 }} onCompact={() => {}} /></div></div>;
  try {
    await act(async () => root.render(render(10)));
    const footer = host.querySelector<HTMLElement>("[data-footer]")!;
    const editor = host.querySelector<HTMLElement>("[data-editor]")!;
    const before = { footer: footer.getBoundingClientRect().height, editor: editor.getBoundingClientRect().top };
    await act(async () => root.render(render(95)));
    const button = host.querySelector<HTMLButtonElement>("[data-context-usage-ring] button")!;
    await act(async () => button.click());
    expect(document.querySelector("[data-context-usage-popover]")).not.toBeNull();
    expect(footer.getBoundingClientRect().height).toBe(before.footer);
    expect(editor.getBoundingClientRect().top).toBe(before.editor);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

const claude = { ...demoProviderEntries("2026-12-24T00:00:00Z").find((entry) => entry.driver === "claudeAgent")!, config: ["autoCompactWindow"], autoCompactWindow: 400_000 };
const popover = () => document.querySelector<HTMLElement>("[data-context-usage-popover]");
// The popover closes on a 150 ms timer; proving that it stayed open needs that time to pass.
// discipline-allow: test-fixed-sleep waits out the ring's own 150 ms close timer, no child process or deadline
const settle = (ms = 260) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });

async function claudeRing(run: (call: ReturnType<typeof vi.fn>) => Promise<void>, props: Partial<Parameters<typeof ContextUsageRing>[0]> = {}) {
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;inset:auto 40px 40px auto;display:flex;gap:8px";
  document.body.append(host);
  const root = createRoot(host);
  const call = vi.fn(async () => undefined);
  const port = {
    subscribe: (listener: (list: unknown[]) => void) => { listener([claude]); return () => {}; },
    onRefused: () => () => {}, watchState: () => () => {}, call,
  } as unknown as HostProviderPort;
  try {
    await act(async () => root.render(
      <ProvidersProvider port={port}>
        <ContextUsageRing provider={claude} usage={{ usedTokens: 275_000, maxTokens: 1_000_000, autoCompactThreshold: 367_000, compactsAutomatically: true }} {...props} />
        <button type="button" data-next="">Next</button>
      </ProvidersProvider>,
    ));
    await run(call);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
}

it("stays open while a preset or plain text in the popover is pressed, and closes once the pointer leaves", async () => {
  await page.viewport(800, 600);
  await claudeRing(async (call) => {
    const ring = document.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!;
    await act(async () => ring.focus());
    expect(popover()).not.toBeNull();
    // A browser that does not focus pressed buttons (Safari): the press only takes focus from the ring.
    const preset = document.querySelector<HTMLButtonElement>('[data-auto-compact-preset="200000"]')!;
    preset.addEventListener("mousedown", (event) => { event.preventDefault(); ring.blur(); });
    await act(async () => userEvent.click(preset));
    await settle();
    expect(call).toHaveBeenCalledTimes(1);
    expect(popover()).not.toBeNull();
    await act(async () => userEvent.click(document.querySelector(".context-usage-title")!));
    await settle();
    expect(popover()).not.toBeNull();
    await act(async () => userEvent.click(document.querySelector("[data-next]")!));
    await settle();
    expect(popover()).toBeNull();
  });
});

it("reaches the presets by keyboard when compaction is unavailable, and Tab leaves through the ring", async () => {
  await claudeRing(async (call) => {
    const ring = document.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!;
    await act(async () => ring.focus());
    await act(async () => userEvent.keyboard("{Enter}"));
    await settle(60);
    expect(document.activeElement?.getAttribute("data-auto-compact-preset")).toBe("400000");
    await act(async () => userEvent.keyboard("{Tab}"));
    expect(document.activeElement?.getAttribute("data-auto-compact-preset")).toBe("1000000");
    await act(async () => userEvent.keyboard("{Enter}"));
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", expect.objectContaining({ config: { autoCompactWindow: "1000000" } }));
    await settle();
    expect(popover()).not.toBeNull();
    await act(async () => userEvent.keyboard("{Tab}"));
    await settle();
    expect(document.activeElement).toBe(ring);
    expect(popover()).toBeNull();
    await act(async () => userEvent.keyboard("{Tab}"));
    expect(document.activeElement?.hasAttribute("data-next")).toBe(true);
  }, { onCompact: () => {}, compactDisabled: true, compactDisabledReason: "Start the thread first" });
});

it("leaves the caret in the composer when Escape closes a popover opened by hover", async () => {
  await claudeRing(async () => {
    const field = document.querySelector<HTMLButtonElement>("[data-next]")!;
    await act(async () => field.focus());
    await act(async () => userEvent.hover(document.querySelector("[data-context-usage-btn]")!));
    expect(popover()).not.toBeNull();
    await act(async () => userEvent.keyboard("{Escape}"));
    expect(popover()).toBeNull();
    expect(document.activeElement).toBe(field);
  });
});

/** Any CSS colour as painted sRGB bytes over an opaque backdrop. */
function painted(color: string, under: readonly number[] = [255, 255, 255]): number[] {
  const context = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d", { willReadFrequently: true })!;
  context.fillStyle = `rgb(${under.join(" ")})`;
  context.fillRect(0, 0, 1, 1);
  context.fillStyle = color;
  context.fillRect(0, 0, 1, 1);
  return [...context.getImageData(0, 0, 1, 1).data].slice(0, 3);
}
function backdrop(node: Element): number[] {
  const parent = node.parentElement;
  return painted(getComputedStyle(node).backgroundColor, parent ? backdrop(parent) : undefined);
}
const luminance = (rgb: number[]) => rgb.map((byte) => byte / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
  .reduce((sum, c, index) => sum + c * [0.2126, 0.7152, 0.0722][index]!, 0);
function contrast(node: Element) {
  const under = backdrop(node);
  const [high, low] = [luminance(painted(getComputedStyle(node).color, under)), luminance(under)].sort((a, b) => b - a) as [number, number];
  return (high + 0.05) / (low + 0.05);
}

for (const theme of ["light", "dark"]) {
  it(`keeps every text at AA contrast and fits a narrow window, ${theme}`, async () => {
    document.documentElement.classList.toggle("dark", theme === "dark");
    try {
      for (const locale of ["en", "ru", "de"] as const) for (const usedTokens of [275_000, 345_000, 950_000]) {
        await page.viewport(320, 640);
        await act(async () => setWebLocaleForTest(locale));
        await claudeRing(async () => {
          await act(async () => document.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!.click());
          await settle(400);
          const box = popover()!.getBoundingClientRect();
          expect(box.left).toBeGreaterThanOrEqual(0);
          expect(box.right).toBeLessThanOrEqual(320);
          for (const node of popover()!.querySelectorAll("*")) {
            const text = [...node.childNodes].some((child) => child.nodeType === Node.TEXT_NODE && child.textContent!.trim());
            if (!text || node.matches(".context-usage-sr")) continue;
            expect(contrast(node), `${locale} ${usedTokens} ${node.textContent}`).toBeGreaterThanOrEqual(4.5);
            const own = node.getBoundingClientRect();
            expect(own.right, `${locale} ${node.textContent}`).toBeLessThanOrEqual(box.right);
          }
          for (const button of popover()!.querySelectorAll("button")) expect(button.scrollWidth, `${locale} ${button.textContent}`).toBeLessThanOrEqual(button.clientWidth);
        }, {
          usage: { usedTokens, maxTokens: 1_000_000, autoCompactThreshold: 367_000, compactsAutomatically: true, totalProcessedTokens: 1_240_000, cacheMissCause: "system_prompt_changed" },
          onCompact: () => {}, compactDisabled: true, compactDisabledReason: "Start the thread first", onPreCompactFork: () => {},
        });
      }
    } finally {
      document.documentElement.classList.remove("dark");
      setWebLocaleForTest(null);
    }
  });
}
