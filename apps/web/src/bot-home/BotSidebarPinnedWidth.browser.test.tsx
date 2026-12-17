import "../app.css";
import "./botHome.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { BotSidebar } from "./BotSidebar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const bot = (botId: string, name: string, role: BotRowData["role"] = "member"): BotRowData =>
  ({ botId, threadId: null, name, purpose: "", face: null, role, state: "idle", line: "Ready", updatedAt: null, card: null });
const ROWS = [bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("ops", "Ops"), bot("docs", "Docs"), bot("qa", "QA"),
  bot("ux", "UX"), bot("ci", "CI"), bot("db", "DB"), bot("pm", "PM")];
const EIGHT = ["main", "scout", "ops", "docs", "qa", "ux", "ci", "db"];

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

/** The real sidebar at a given width (P.Sidebar pads 8 px a side), with the given bots pinned. */
async function sidebar(width: number, pinned: string[], theme: "light" | "dark" = "light") {
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.style.colorScheme = theme;
  const fakeHost = new FakeHost(demoWorld());
  const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "display:flex;height:420px;width:max-content";
  document.body.append(host);
  const root = createRoot(host);
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    fakeHost.close();
    host.remove();
    document.documentElement.classList.remove("dark");
    document.documentElement.style.colorScheme = "";
  };
  await act(async () => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-17T00:00:00Z") }}>
      <BotSidebar rows={ROWS} ui={{ ...DEFAULT_UI, mode: "bots", botId: "main", pinned }} setUi={() => {}} connection="open"
        onNewBot={() => {}} onOpenPalette={() => {}} connectHub={null} />
    </HostProvider>,
  ));
  host.querySelector<HTMLElement>("[data-sidebar]")!.style.width = width + "px";
  await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  return host;
}

function expectWholeTile(host: HTMLElement, botId: string) {
  const tile = host.querySelector<HTMLElement>(`[data-tile="${botId}"]`)!;
  const face = tile.querySelector<HTMLElement>(".bh-tile-face")!.getBoundingClientRect();
  const name = tile.querySelector<HTMLElement>(".bh-tile-name")!;
  const box = tile.getBoundingClientRect();
  // The 44 px face (its ears included) sits inside the tile's border and padding, and the name is not cut.
  expect(box.width, botId + " tile width").toBeGreaterThanOrEqual(44 + 2 * 3);
  expect(face.left, botId + " face left edge").toBeGreaterThanOrEqual(box.left + 1);
  expect(face.right, botId + " face right edge").toBeLessThanOrEqual(box.right - 1);
  expect(name.scrollWidth, botId + " name").toBeLessThanOrEqual(name.clientWidth);
  return box;
}

describe("pinned bot tiles in a narrow sidebar", () => {
  for (const width of [168, 180, 200, 220]) {
    it(`shows one pinned GOAT whole at ${width} px`, async () => {
      const host = await sidebar(width, ["main"]);
      expectWholeTile(host, "main");
      expect(host.querySelector('[data-tile="main"] .bh-tile-name')!.textContent).toBe("GOAT");
    });

    it(`wraps four pinned bots into fewer columns of whole tiles at ${width} px`, async () => {
      const host = await sidebar(width, ["main", "scout", "ops", "docs"]);
      const boxes = ["main", "scout", "ops", "docs"].map((id) => expectWholeTile(host, id));
      const grid = host.querySelector<HTMLElement>("[data-pinned-grid]")!.getBoundingClientRect();
      for (const box of boxes) {
        expect(box.width).toBeCloseTo(boxes[0]!.width, 1);
        expect(box.left).toBeGreaterThanOrEqual(grid.left - 0.5);
        expect(box.right).toBeLessThanOrEqual(grid.right + 0.5);
      }
    });
  }

  it("keeps four pinned bots on one row of equal quarter tiles in the default 256 px sidebar", async () => {
    const host = await sidebar(256, ["main", "scout", "ops", "docs", "qa"]);
    const boxes = ["main", "scout", "ops", "docs"].map((id) => expectWholeTile(host, id));
    expect(new Set(boxes.map((box) => Math.round(box.top))).size).toBe(1);
    const grid = host.querySelector<HTMLElement>("[data-pinned-grid]")!.getBoundingClientRect();
    expect(boxes[0]!.width).toBeCloseTo((grid.width - 12) / 4, 0);
    expect(Math.round(expectWholeTile(host, "qa").top)).toBeGreaterThan(Math.round(boxes[0]!.top));
  });

  for (const [width, columns] of [[168, 2], [200, 3], [256, 4]] as const) {
    it(`shows two rows of ${columns} before Show more with eight pinned at ${width} px`, async () => {
      const host = await sidebar(width, EIGHT);
      const grid = host.querySelector<HTMLElement>("[data-pinned-grid]")!;
      expect(grid.dataset.pinnedColumns).toBe(String(columns));
      const shown = [...grid.querySelectorAll<HTMLElement>("[data-tile]")];
      expect(shown).toHaveLength(2 * columns);
      expect(new Set(shown.map((tile) => Math.round(tile.getBoundingClientRect().top))).size).toBe(2);
      for (const tile of shown) expectWholeTile(host, tile.dataset.tile!);
      const toggle = host.querySelector<HTMLElement>("[data-pinned-toggle]");
      if (columns === 4) expect(toggle).toBeNull();
      else expect(toggle?.textContent).toContain(String(EIGHT.length - 2 * columns));
    });
  }

  for (const theme of ["light", "dark"] as const) {
    it(`captures the narrow sidebar with one and four pinned bots (${theme})`, async () => {
      await page.viewport(900, 600);
      const one = await sidebar(180, ["main"], theme);
      await page.screenshot({ element: one.querySelector<HTMLElement>("[data-sidebar]")!, path: `../../../../.vitest/pinned-tile-180-one-${theme}.png` });
      cleanup?.();
      const four = await sidebar(200, ["main", "scout", "ops", "docs"], theme);
      await page.screenshot({ element: four.querySelector<HTMLElement>("[data-sidebar]")!, path: `../../../../.vitest/pinned-tile-200-four-${theme}.png` });
    });
  }
});
