// A bot that needs the person, or has something unread, keeps one mark that nothing covers in every state of its row: at
// rest, under the pointer, with focus, after a click and on touch, where the Pin button lies over the row's end.
import "../app.css";
import "./botHome.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { cdp, page, userEvent } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { BotSidebar } from "./BotSidebar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const LONG = "Release notes and customer changelog writer for every region";
const NEEDS_YOU = "rgb(154, 71, 8)";
const session = cdp() as unknown as { send(method: string, params: object): Promise<unknown> };

const bot = (botId: string, name: string, state: BotRowData["state"], role: BotRowData["role"] = "member"): BotRowData =>
  ({ botId, threadId: null, name, purpose: "", face: null, role, state, line: "Your call on the release", updatedAt: "2026-12-16T23:40:00Z", card: null });

/** A screen without a pointer that can hover: (hover: none), as on a phone or a tablet. */
async function touch(on: boolean) {
  await session.send("Emulation.setTouchEmulationEnabled", { enabled: on, maxTouchPoints: 1 });
  if (on) await session.send("Emulation.setDeviceMetricsOverride", { width: 1000, height: 900, deviceScaleFactor: 1, mobile: true });
  else await session.send("Emulation.clearDeviceMetricsOverride", {});
}

let cleanup: (() => void) | null = null;
afterEach(async () => {
  cleanup?.();
  cleanup = null;
  await touch(false);
});

const frames = () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));

/** Pin fades in and out. */
const settle = async () => {
  await Promise.all(document.getAnimations().filter((a) => a instanceof CSSTransition).map((a) => a.finished.catch(() => {})));
  await frames();
};

async function sidebar(rows: BotRowData[], pinned: string[] = [], pointer = true) {
  await page.viewport(900, 600);
  const fakeHost = new FakeHost(demoWorld());
  const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "display:flex;height:420px;width:max-content";
  const away = document.createElement("button");
  away.textContent = "away";
  away.style.cssText = "position:fixed;left:600px;top:300px";
  document.body.append(host, away);
  const root = createRoot(host);
  cleanup = () => {
    act(() => root.unmount());
    client.close();
    fakeHost.close();
    host.remove();
    away.remove();
  };
  await act(async () => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-17T00:00:00Z") }}>
      <BotSidebar rows={rows} ui={{ ...DEFAULT_UI, mode: "bots", botId: "none", pinned }} setUi={() => {}} connection="open"
        onNewBot={() => {}} onOpenPalette={() => {}} connectHub={null} proactiveUnread />
    </HostProvider>,
  ));
  host.querySelector<HTMLElement>("[data-sidebar]")!.style.width = "220px";
  if (pointer) await userEvent.hover(away);
  await frames();
  await settle();
  return { host, away };
}

/** A fully transparent button takes hits but covers nothing. */
const painted = (element: Element) => {
  for (let at: Element | null = element; at; at = at.parentElement) if (getComputedStyle(at).opacity === "0") return false;
  return true;
};

/** The marks of a colour that are painted whole: nothing lies over their middle or their edges, and no parent cuts them. */
function uncovered(item: HTMLElement, colour: string): DOMRect[] {
  return [...item.querySelectorAll<HTMLElement>("span")].flatMap((mark) => {
    const style = getComputedStyle(mark);
    const box = mark.getBoundingClientRect();
    if (style.backgroundColor !== colour || style.visibility !== "visible" || box.width < 5 || box.width > 10) return [];
    const points = [[0.5, 0.5], [0.15, 0.5], [0.85, 0.5], [0.5, 0.15], [0.5, 0.85]] as const;
    const covered = points.some(([x, y]) => {
      const px = box.left + box.width * x;
      const py = box.top + box.height * y;
      // pointer-events decides hits, not paint. Give the mark hits for the question.
      const before = mark.style.pointerEvents;
      mark.style.pointerEvents = "auto";
      const top = document.elementsFromPoint(px, py).find(painted);
      mark.style.pointerEvents = before;
      return top !== mark;
    });
    return covered ? [] : [box];
  });
}

function expectPinWhole(item: HTMLElement) {
  const pin = item.querySelector<HTMLElement>("[data-pin], [data-unpin]")!;
  const box = pin.getBoundingClientRect();
  expect(getComputedStyle(pin).opacity).toBe("1");
  for (const x of [2, box.width / 2, box.width - 2]) {
    expect(pin.contains(document.elementFromPoint(box.left + x, box.top + box.height / 2)), "Pin at " + x).toBe(true);
  }
}

const inkOf = (colour: string) => {
  const probe = document.createElement("span");
  probe.style.color = colour;
  document.body.append(probe);
  const ink = getComputedStyle(probe).color;
  probe.remove();
  return ink;
};

describe("signals of a bot row at 220 px", () => {
  for (const [title, name] of [["a short name", "Ops"], ["a very long name", LONG]] as const) {
    it("keeps one visible needs-you mark in every state with " + title, async () => {
      const { host, away } = await sidebar([bot("ops", name, "needs-you")]);
      const main = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!;
      const item = main.parentElement!;
      const at = main.querySelector<HTMLElement>(".bh-row-name")!.getBoundingClientRect();
      const expectOne = (state: string) => {
        expect(uncovered(item, NEEDS_YOU), state).toHaveLength(1);
        const now = main.querySelector<HTMLElement>(".bh-row-name")!.getBoundingClientRect();
        expect([now.left, now.width], "the name moves: " + state).toEqual([at.left, at.width]);
      };
      expectOne("at rest");

      await userEvent.hover(main);
      await settle();
      expectOne("under the pointer");
      expectPinWhole(item);

      await userEvent.hover(away);
      await settle();
      expectOne("at rest again");

      await userEvent.click(main);
      await userEvent.hover(away);
      await settle();
      expect(item.matches(":focus-within"), "a click leaves the focus in the row").toBe(true);
      expectOne("after a click");

      act(() => main.blur());
      host.querySelector<HTMLElement>("[data-new-bot-button]")!.focus();
      for (let i = 0; i < 12 && document.activeElement !== main; i += 1) await userEvent.keyboard("{Tab}");
      await settle();
      expect(document.activeElement).toBe(main);
      expectOne("with keyboard focus");
      await userEvent.keyboard("{Tab}");
      await settle();
      expect(document.activeElement).toBe(item.querySelector("[data-pin]"));
      expectOne("with the focus on Pin");
      expectPinWhole(item);
    });

    it("keeps one visible needs-you mark on touch with " + title, async () => {
      await touch(true);
      expect(matchMedia("(hover: none)").matches).toBe(true);
      const { host } = await sidebar([bot("ops", name, "needs-you")], [], false);
      const item = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!.parentElement!;
      await settle();
      expect(uncovered(item, NEEDS_YOU)).toHaveLength(1);
      expectPinWhole(item);
    });
  }

  for (const state of ["idle", "working", "needs-you"] as const) {
    it("keeps the main bot's unread mark while Pin shows and it is " + state, async () => {
      const { host } = await sidebar([bot("main", LONG, state, "main")]);
      const main = host.querySelector<HTMLElement>('[data-bot-row="main"]')!;
      const item = main.parentElement!;
      const unread = inkOf("var(--fg-muted)");
      expect(uncovered(item, unread), "at rest").toHaveLength(1);
      await userEvent.hover(main);
      await settle();
      expect(uncovered(item, unread), "under the pointer").toHaveLength(1);
      expect(uncovered(item, NEEDS_YOU)).toHaveLength(state === "needs-you" ? 1 : 0);
    });
  }

  for (const state of ["idle", "working", "needs-you"] as const) {
    it("ends the second line before Pin and it is " + state, async () => {
      const { host } = await sidebar([{ ...bot("ops", "Ops", state), line: "Checked every open pull request of the release and left two notes" }]);
      const main = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!;
      const line = main.querySelector<HTMLElement>(".bh-row-line")!;
      const lineText = () => {
        const range = document.createRange();
        range.selectNodeContents(line);
        // The painted end of a cut text is the end of the box that cuts it.
        return Math.min(range.getBoundingClientRect().right, (line.firstElementChild ?? line).getBoundingClientRect().right);
      };
      const top = line.getBoundingClientRect().top;
      await userEvent.hover(main);
      await settle();
      const pin = main.parentElement!.querySelector<HTMLElement>("[data-pin]")!.getBoundingClientRect();
      expect(lineText()).toBeLessThanOrEqual(pin.left - 4);
      expect(lineText(), "the line keeps the room it has").toBeGreaterThan(pin.left - 12);
      expect(line.getBoundingClientRect().top).toBe(top);
    });
  }

  it("keeps the needs-you mark of a pinned bot clear of Unpin", async () => {
    const { host } = await sidebar([bot("ops", "Ops", "needs-you"), bot("qa", "QA", "idle"), bot("ci", "CI", "idle")], ["ops", "qa", "ci"]);
    const main = host.querySelector<HTMLElement>('[data-tile="ops"]')!;
    const item = main.parentElement!;
    expect(uncovered(item, NEEDS_YOU).length, "at rest").toBeGreaterThan(0);
    await userEvent.hover(main);
    await settle();
    expect(uncovered(item, NEEDS_YOU).length, "under the pointer").toBeGreaterThan(0);
    expectPinWhole(item);
  });
});
