// A bot that needs the person, or has something unread, keeps a mark that nothing covers in every state of its row: at
// rest, under the pointer, with focus, after a click and on touch, where the Pin button lies over the end of the first line.
// Needs you is a word at the start of the second line, and a dot the face draws. Unread is a dot at that line's end.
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
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { BotRowData } from "../host/store.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { AppConnectionsButton } from "../app-connections/AppConnectionsButton.tsx";
import { BotHomeOwner } from "./BotHomeOwner.tsx";
import { BotSidebar } from "./BotSidebar.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const LONG = "Release notes and customer changelog writer for every region";
const NEEDS_YOU = "rgb(154, 71, 8)";
const session = cdp() as unknown as { send(method: string, params: object): Promise<unknown> };

const bot = (botId: string, name: string, state: BotRowData["state"], role: BotRowData["role"] = "member"): BotRowData =>
  ({ botId, threadId: null, name, purpose: "", face: null, role, state, line: "Your call on the release", updatedAt: "2026-12-16T23:40:00Z", card: null });

const withCard = (row: BotRowData, extra: Partial<NonNullable<BotRowData["card"]>>): BotRowData =>
  ({ ...row, card: { ...blankCard("t-" + row.botId, "bot", row.name, "2026-12-01T00:00:00Z", { botId: row.botId, parent: null, model: "m", cwd: "~" }), ...extra } });

/** Pin is there only when there is another bot. */
const other = bot("zz", "ZZ", "idle");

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

async function sidebar(rows: BotRowData[], pointer = true) {
  await page.viewport(900, 600);
  const fakeHost = new FakeHost(demoWorld());
  const client = new HostClient(fakeHost, { outbox: { load: () => [], save: () => {} }, cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "display:flex;height:420px;width:max-content";
  const away = document.createElement("button");
  away.textContent = "away";
  away.style.cssText = "position:fixed;left:600px;top:300px";
  document.body.append(away, host);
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
      <BotSidebar rows={rows} ui={{ ...DEFAULT_UI, mode: "bots", botId: "none" }} setUi={() => {}} connection="open"
        onNewBot={() => {}} onOpenPalette={() => {}} onOpenRoom={() => {}} owner={<BotHomeOwner onOpenComputers={() => {}} />} appConnections={<AppConnectionsButton />} proactiveUnread />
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

/** The word that says a bot needs the person: in its colour, whole, with nothing over it. The face's dot goes with it. */
function expectNeedsYou(item: HTMLElement, state: string) {
  const word = item.querySelector<HTMLElement>('.bh-row-word[data-state="needs-you"]')!;
  expect(getComputedStyle(word).color, state).toBe(NEEDS_YOU);
  const box = word.getBoundingClientRect();
  const line = word.parentElement!.getBoundingClientRect();
  expect(box.right, "the word is cut: " + state).toBeLessThanOrEqual(line.right);
  for (const x of [1, box.width / 2, box.width - 1]) for (const y of [2, box.height / 2, box.height - 2]) {
    const top = document.elementsFromPoint(box.left + x, box.top + y).find(painted);
    expect(top === word, "the word at " + x + ", " + y + ": " + state).toBe(true);
  }
  expect(item.querySelectorAll("[data-needs-you-dot]"), state).toHaveLength(1);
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

it("keeps all three dock buttons 44px tall on touch at the minimum sidebar width", async () => {
  await touch(true);
  const { host } = await sidebar([other], false);
  host.querySelector<HTMLElement>("[data-sidebar]")!.style.width = "168px";
  const dock = host.querySelector<HTMLElement>("[data-bot-home-dock]")!;
  const buttons = dock.querySelectorAll("button");
  expect(buttons).toHaveLength(3);
  for (const button of buttons) expect(button.getBoundingClientRect().height).toBeGreaterThanOrEqual(44);
  expect(dock.scrollWidth).toBeLessThanOrEqual(dock.clientWidth);
});

describe("signals of a bot row at 220 px", () => {
  for (const [title, name] of [["a short name", "Ops"], ["a very long name", LONG]] as const) {
    it("keeps one visible needs-you mark in every state with " + title, async () => {
      const { host, away } = await sidebar([bot("ops", name, "needs-you"), other]);
      const main = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!;
      const item = main.parentElement!;
      const at = main.querySelector<HTMLElement>(".bh-row-name")!.getBoundingClientRect();
      const expectOne = (state: string) => {
        expectNeedsYou(item, state);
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
      away.focus();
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
      const { host } = await sidebar([bot("ops", name, "needs-you"), other], false);
      const item = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!.parentElement!;
      await settle();
      expectNeedsYou(item, "on touch");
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
      if (state === "needs-you") expectNeedsYou(item, "under the pointer");
      else expect(item.querySelector("[data-needs-you-dot], .bh-row-word[data-state='needs-you']")).toBeNull();
    });
  }

  it("keeps the unread mark at the end of the second line, clear of Pin", async () => {
    const { host } = await sidebar([withCard(bot("ops", LONG, "idle"), { unread: true }), other]);
    const main = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!;
    const item = main.parentElement!;
    const unread = inkOf("var(--fg-primary)");
    expect(uncovered(item, unread), "at rest").toHaveLength(1);
    await userEvent.hover(main);
    await settle();
    expect(uncovered(item, unread), "under the pointer").toHaveLength(1);
    expectPinWhole(item);
  });

  for (const state of ["idle", "working", "needs-you"] as const) {
    it("leaves the second line whole beside Pin and it is " + state, async () => {
      const { host } = await sidebar([{ ...bot("ops", "Ops", state), line: "Checked every open pull request of the release and left two notes" }, other]);
      const main = host.querySelector<HTMLElement>('[data-bot-row="ops"]')!;
      const line = main.querySelector<HTMLElement>(".bh-row-line")!;
      const before = line.getBoundingClientRect();
      await userEvent.hover(main);
      await settle();
      const pin = main.parentElement!.querySelector<HTMLElement>("[data-pin]")!.getBoundingClientRect();
      const box = line.getBoundingClientRect();
      expect([box.top, box.left, box.width]).toEqual([before.top, before.left, before.width]);
      expect(pin.bottom, "Pin stays over the first line").toBeLessThanOrEqual(box.top + 1);
    });
  }

  it("keeps the needs-you dot of a pinned bot clear of Unpin", async () => {
    const pinned = (row: BotRowData) => withCard(row, { pinnedAt: "2026-12-01T00:00:00Z", ...(row.state === "needs-you" ? { openAsks: 1 } : {}) });
    const { host } = await sidebar([pinned(bot("ops", "Ops", "needs-you")), pinned(bot("qa", "QA", "idle")), pinned(bot("ci", "CI", "idle"))]);
    const main = host.querySelector<HTMLElement>('[data-tile="ops"]')!;
    const item = main.parentElement!;
    await userEvent.hover(main);
    await settle();
    const dot = item.querySelector("[data-needs-you-dot] circle")!.getBoundingClientRect();
    const unpin = item.querySelector<HTMLElement>("[data-unpin]")!.getBoundingClientRect();
    expect(dot.width).toBeGreaterThan(4);
    expect(unpin.right, "Unpin is left of the dot").toBeLessThanOrEqual(dot.left);
    expectPinWhole(item);
  });
});
