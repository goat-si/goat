import "../app.css";
import "./botHome.css";
import "./botSidebar.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { userEvent } from "vitest/browser";
import { AppConnectionsButton } from "../app-connections/AppConnectionsButton.tsx";
import { BotHomeOwner } from "./BotHomeOwner.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { BotSidebar } from "./BotSidebar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const bot = (botId: string, name: string, role: BotRowData["role"] = "member"): BotRowData =>
  ({ botId, threadId: null, name, purpose: "", face: null, role, state: "idle", line: "Ready", updatedAt: null, card: null });
const pinnedRow = (row: BotRowData, i: number): BotRowData => ({ ...row, card: { ...blankCard("t-" + row.botId, "bot", row.name, "2026-12-01T00:00:00Z", { botId: row.botId, parent: null, model: "m", cwd: "~" }), pinnedAt: "2026-12-01T00:00:00Z", pinOrderKey: "a" + i } });
const ROWS = [bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("ops", "Ops"), bot("docs", "Docs"), bot("qa", "QA"),
  bot("ux", "UX"), bot("ci", "CI"), bot("db", "DB"), bot("pm", "PM")];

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
      <BotSidebar rows={ROWS.map((row) => (pinned.includes(row.botId) ? pinnedRow(row, pinned.indexOf(row.botId)) : row))} ui={{ ...DEFAULT_UI, mode: "bots", botId: "main" }} setUi={() => {}} connection="open"
        onNewBot={() => {}} onOpenPalette={() => {}} owner={<BotHomeOwner onOpenComputers={() => {}} />} appConnections={<AppConnectionsButton />} onOpenRoom={() => {}} />
    </HostProvider>,
  ));
  host.querySelector<HTMLElement>("[data-sidebar]")!.style.width = width + "px";
  await new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  return host;
}

describe("narrow bot sidebar dock keyboard navigation", () => {
  for (const width of [168, 236]) {
    it(`keeps the dock in one row with a usable search at ${width} px`, async () => {
      const host = await sidebar(width, []);
      const dock = host.querySelector<HTMLElement>("[data-bot-home-dock]")!;
      const owner = dock.querySelector<HTMLButtonElement>("[data-bot-home-owner]")!;
      const input = dock.querySelector<HTMLInputElement>("[data-bot-sidebar-search]")!;
      const apps = dock.querySelector<HTMLButtonElement>("[data-app-connections-open]")!;
      const add = dock.querySelector<HTMLButtonElement>("[data-new-bot-button]")!;
      owner.focus();
      for (const control of [input, apps, add]) {
        await userEvent.keyboard("{Tab}");
        expect(document.activeElement).toBe(control);
      }
      await userEvent.fill(input, "Release notes");
      const clear = dock.querySelector<HTMLButtonElement>("[data-bot-sidebar-search-clear]")!;
      const bounds = dock.getBoundingClientRect();
      const boxes = [owner, input, clear, apps, add].map((control) => control.getBoundingClientRect());
      // A three-syllable Korean query must still fit beside Clear at the minimum width.
      expect(input.clientWidth).toBeGreaterThanOrEqual(40);
      expect(getComputedStyle(input).textOverflow).toBe("ellipsis");
      let left = bounds.left;
      for (const box of boxes) {
        expect(box.left).toBeGreaterThanOrEqual(left);
        expect(box.right).toBeLessThanOrEqual(bounds.right);
        expect(box.top + box.height / 2).toBeCloseTo(boxes[0]!.top + boxes[0]!.height / 2, 0);
        left = box.right;
      }
      await userEvent.click(clear);
      expect(input.value).toBe("");
      expect(document.activeElement).toBe(input);
    });
  }
});
