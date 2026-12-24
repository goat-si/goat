// Toasts in the real app on the demo host: they never cover the thread details card, the buttons of the top bar, the tabs
// under it or the composer, whatever is open, closed and expanded, and they do not move when the details card opens.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "./popupPolish.css";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { V1I18n } from "~/surfaces.ts";
import { App } from "../App";
import { HostClient } from "../host/client";
import { demoWorld } from "../host/demoWorld";
import { FakeHost } from "../host/fakeHost";
import { HostProvider } from "../host/HostProvider";
import { memoryStorage } from "../host/outbox";
import { UiStore } from "../ui-state/uiState";
import { stackedThreadToast, toastManager } from "../components/ui/toast";

vi.setConfig({ testTimeout: 60_000 });
const LAZY = { timeout: 20_000 };
const CARD = "[data-thread-details-card]";
const COMPOSER = '[data-chat-composer-form="true"]';
const TOAST = '[data-slot="toast-viewport"] > [role]';
const SIZES = [[1440, 900], [1024, 768]] as const;
const LONG = "The remote refused the push because the branch moved while the agent was working on it. ".repeat(5);

const cleanups: Array<() => void> = [];
afterEach(async () => {
  toastManager.close();
  await vi.waitFor(() => expect(document.querySelector(TOAST)).toBeNull(), { timeout: 5_000 });
  for (const cleanup of cleanups.splice(0).toReversed()) cleanup();
  localStorage.clear();
});

const one = (selector: string) => document.querySelector<HTMLElement>(selector);
const shown = (selector: string) =>
  [...document.querySelectorAll<HTMLElement>(selector)].filter((element) => {
    const box = element.getBoundingClientRect();
    return box.width > 0 && box.height > 0;
  });
const frames = async (count: number) => {
  for (let index = 0; index < count; index += 1) await new Promise(requestAnimationFrame);
};

/** One marker per screen, so a case never measures another screen or one that is still loading. */
const SCREENS = {
  thread: { state: { mode: "threads", threadId: "t-attachments" }, ready: ['[data-timeline="t-attachments"]', COMPOSER], never: [] },
  "a new chat": { state: { mode: "threads", threadId: null }, ready: ["[data-chat-header]", COMPOSER], never: ["[data-timeline]"] },
  "a bot chat": { state: { mode: "bots", botId: "reviewer" }, ready: ["[data-bot-chat-new]", COMPOSER], never: ["[data-chat-header]"] },
  settings: { state: { mode: "settings", settingsPath: "/settings/general" }, ready: ["[data-settings-nav]", "[data-settings-tabs]"], never: [COMPOSER] },
  "the inbox": { state: { mode: "inbox" }, ready: ["[data-inbox-detail]"], never: [COMPOSER] },
} as const;
type Screen = keyof typeof SCREENS;

function expectScreen(screen: Screen) {
  for (const selector of SCREENS[screen].ready) expect(shown(selector).length, screen + " shows " + selector).toBeGreaterThan(0);
  for (const selector of SCREENS[screen].never) expect(shown(selector).length, screen + " has no " + selector).toBe(0);
}

async function open(size: readonly [number, number], screen: Screen) {
  await page.viewport(size[0], size[1]);
  // The app goes back to the place in the history entry, which outlives a mount (ui-state/history.ts).
  history.replaceState(null, "", location.href);
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  const ui = new UiStore({ ...SCREENS[screen].state, sidebarOpen: true }, null);
  const host = document.createElement("div");
  host.style.cssText = "width:100vw;height:100vh";
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <V1I18n><App ui={ui} scene={null} /></V1I18n>
    </HostProvider>,
  );
  cleanups.push(() => { root.unmount(); client.close(); fake.close(); host.remove(); });
  await vi.waitFor(() => expectScreen(screen), LAZY);
  await rest(size);
  await frames(5);
}

/** Parks the pointer in the bottom left corner, where no toast stands, so the stack is closed. */
const rest = (size: readonly [number, number]) =>
  userEvent.hover(document.documentElement, { position: { x: 2, y: size[1] - 2 } });

/** Raises three toasts: a short one, one with buttons and a long one in front. */
async function raise() {
  toastManager.add({ type: "success", title: "Path copied", timeout: 0 });
  toastManager.add(
    stackedThreadToast({
      type: "info", title: "Branch renamed", description: "origin still has the old name.", timeout: 0,
      actionProps: { children: "Undo" }, data: { secondaryActionProps: { children: "Details" } },
    }),
  );
  toastManager.add(
    stackedThreadToast({ type: "error", title: "Could not push", description: LONG, timeout: 0, actionProps: { children: "Retry" } }),
  );
  await vi.waitFor(() => expect(document.querySelectorAll(TOAST)).toHaveLength(3));
  await settle();
}

async function settle() {
  await frames(3);
  await Promise.all(document.getAnimations().map((animation) =>
    animation.effect?.getComputedTiming().iterations === Infinity ? null : animation.finished.catch(() => null)));
  await frames(3);
}

const label = (element: Element) =>
  element.getAttribute("aria-label") ?? element.getAttributeNames().find((name) => name.startsWith("data-")) ?? element.tagName;

/** What toasts cover right now. A scrolling stack only covers what its own box shows. */
function covered(): string[] {
  const viewport = one('[data-slot="toast-viewport"]')!;
  const clip = getComputedStyle(viewport).overflowY === "visible" ? null : viewport.getBoundingClientRect();
  const kept = [
    ...shown(CARD), ...shown(COMPOSER), ...shown("[data-bot-chat-tabs]"), ...shown("[data-bot-chat-new], [data-bot-chat-reopen]"),
    ...shown("[data-settings-tabs]"),
    ...shown("[data-topbar] button, [data-topbar] [role=button]"),
  ];
  return shown(TOAST).flatMap((toast) => {
    const box = toast.getBoundingClientRect();
    const top = Math.max(box.top, clip?.top ?? -Infinity);
    const bottom = Math.min(box.bottom, clip?.bottom ?? Infinity);
    const name = toast.querySelector('[data-slot="toast-title"]')?.textContent;
    const hit = kept.filter((element) => {
      const other = element.getBoundingClientRect();
      return box.left < other.right && box.right > other.left && top < other.bottom && bottom > other.top;
    }).map((element) => name + " covers " + label(element));
    const inside = box.left >= 0 && box.right <= innerWidth && top >= 0 && bottom <= innerHeight;
    return inside ? hit : [...hit, name + " leaves the window"];
  });
}

/** The card and the composer still get the pointer everywhere, next to the toasts too. */
function blocked(): string[] {
  return [...shown(CARD), ...shown(COMPOSER)].flatMap((element) => {
    const box = element.getBoundingClientRect();
    return [0.1, 0.5, 0.9].flatMap((x) => [0.1, 0.5, 0.9].map((y) => [box.left + box.width * x, box.top + box.height * y] as const))
      .filter(([x, y]) => document.elementFromPoint(x, y)?.closest('[data-slot="toast-viewport"]'))
      .map(() => label(element) + " is blocked");
  });
}

const frontPlace = () => {
  const front = [...document.querySelectorAll<HTMLElement>(TOAST)].find((toast) => toast.textContent?.includes("Could not push"))!;
  const box = front.getBoundingClientRect();
  return { left: Math.round(box.left), top: Math.round(box.top), width: Math.round(box.width) };
};

async function expectClear(size: readonly [number, number]) {
  await rest(size);
  await vi.waitFor(() => expect(one(TOAST)!.hasAttribute("data-expanded")).toBe(false));
  await settle();
  await vi.waitFor(() => { expect(covered()).toEqual([]); expect(blocked()).toEqual([]); }, { timeout: 3_000 });
  await userEvent.hover(document.querySelector('[data-slot="toast-viewport"] [data-type="error"] [data-slot="toast-title"]')!);
  await vi.waitFor(() => expect(one(TOAST)!.hasAttribute("data-expanded")).toBe(true));
  await settle();
  expect(covered()).toEqual([]);
  expect(blocked()).toEqual([]);
  // Every toast can be reached: the open stack fits or scrolls to its end.
  const viewport = one('[data-slot="toast-viewport"]')!;
  const dismiss = [...viewport.querySelectorAll<HTMLElement>('[data-slot="toast-close"]')].at(-1)!;
  dismiss.scrollIntoView({ block: "nearest" });
  const box = dismiss.getBoundingClientRect();
  expect(dismiss.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2))).toBe(true);
  viewport.scrollTop = 0;
}

/** The panel's state outlives a test, so every thread test sets it. */
async function setRightPanel(open: boolean) {
  const toggle = () => one("[data-right-panel-toggle]")!;
  if ((toggle().getAttribute("aria-pressed") === "true") !== open) toggle().click();
  await vi.waitFor(() => expect(toggle().getAttribute("aria-pressed")).toBe(String(open)));
  await settle();
}
const detailsButton = () => one("[data-thread-details-toggle] button")!;

describe.each(SIZES)("toasts at %i x %i", (width, height) => {
  const size = [width, height] as const;

  it("clear the thread, with the details card open and closed", async () => {
    await open(size, "thread");
    await setRightPanel(false);
    if (shown(CARD).length > 0) detailsButton().click();
    await vi.waitFor(() => expect(shown(CARD)).toHaveLength(0));
    await raise();
    const place = frontPlace();
    detailsButton().click();
    await vi.waitFor(() => expect(shown(CARD)).toHaveLength(1));
    await settle();
    expect(frontPlace(), "the toast stays where it was when the card opens").toEqual(place);
    await expectClear(size);
  });

  it("clear the thread beside the right panel, with the details card open and closed", async () => {
    await open(size, "thread");
    await setRightPanel(true);
    await raise();
    await expectClear(size);
    if (shown(CARD).length === 0) detailsButton().click();
    await vi.waitFor(() => expect(shown(CARD)).toHaveLength(1));
    await settle();
    await expectClear(size);
  });

  it.each(["a new chat", "a bot chat", "settings", "the inbox"] as const)("clear %s", async (screen) => {
    await open(size, screen);
    if (screen === "a new chat") await setRightPanel(false);
    await raise();
    await expectClear(size);
    expectScreen(screen);
  });

  it("clear a bot chat with two chats, and with one chat and the button that reopens the other", async () => {
    await open(size, "a bot chat");
    one("[data-bot-chat-new]")!.click();
    await vi.waitFor(() => expect(shown("[data-bot-chat-tab]")).toHaveLength(2));
    await raise();
    await expectClear(size);
    one("[data-bot-chat-tab] .bct-close")!.click();
    await vi.waitFor(() => expect(shown("[data-bot-chat-reopen]")).toHaveLength(1));
    expect(shown("[data-bot-chat-tab]")).toHaveLength(0);
    await settle();
    await expectClear(size);
  });
});

it("scrolls an open stack that does not fit above the composer", async () => {
  const size = [1024, 420] as const;
  await open(size, "thread");
  await setRightPanel(false);
  await raise();
  const viewport = one('[data-slot="toast-viewport"]')!;
  await rest(size);
  await vi.waitFor(() => expect(one(TOAST)!.hasAttribute("data-expanded")).toBe(false));
  expect(getComputedStyle(viewport).overflowY, "a closed stack that fits does not scroll").toBe("visible");
  await expectClear(size);
  expect(viewport.scrollHeight).toBeGreaterThan(viewport.clientHeight);
  expect(viewport.getBoundingClientRect().bottom).toBeLessThanOrEqual(shown(COMPOSER)[0]!.getBoundingClientRect().top);
});

it.each([["left", -90, 0], ["right", 90, 0], ["up", 0, -90]] as const)("goes away with a swipe %s", async (direction, x, y) => {
  await open([1440, 900], "thread");
  toastManager.add({ type: "success", title: "Path copied", timeout: 0 });
  await vi.waitFor(() => expect(one(TOAST)).not.toBeNull());
  await settle();
  const toast = one(TOAST)!;
  const box = toast.getBoundingClientRect();
  const at = (type: string, part: number) =>
    toast.dispatchEvent(new PointerEvent(type, {
      bubbles: true, cancelable: true, pointerId: 1, button: 0, buttons: type === "pointerup" ? 0 : 1,
      clientX: box.left + 60 + x * part, clientY: box.top + 8 + y * part, movementX: x / 3, movementY: y / 3,
    }));
  toast.setPointerCapture = () => {};
  at("pointerdown", 0);
  for (const part of [0, 0.34, 0.67, 1]) { at("pointermove", part); await frames(1); }
  at("pointerup", 1);
  await vi.waitFor(() => expect(toast.getAttribute("data-swipe-direction")).toBe(direction));
  await vi.waitFor(() => expect(one(TOAST)).toBeNull(), { timeout: 5_000 });
});

it("measures nothing while no toast is shown and leaves the page where it was", async () => {
  await open([1440, 900], "thread");
  const composer = () => JSON.stringify(shown(COMPOSER)[0]!.getBoundingClientRect());
  const before = composer();
  const read = vi.spyOn(document, "querySelectorAll");
  const reads = () => read.mock.calls.filter(([selector]) => selector === "[data-main-well]").length;
  document.body.append(document.createElement("i"));
  await frames(3);
  expect(reads()).toBe(0);
  await raise();
  expect(reads()).toBeGreaterThan(0);
  expect(composer()).toBe(before);
  toastManager.close();
  await vi.waitFor(() => expect(one(TOAST)).toBeNull(), { timeout: 5_000 });
  await frames(3);
  read.mockClear();
  document.querySelector("body > i")!.remove();
  await frames(3);
  expect(reads()).toBe(0);
  read.mockRestore();
});
