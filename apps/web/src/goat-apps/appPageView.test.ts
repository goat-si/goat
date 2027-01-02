// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio The slot decides when the page of an app may cover GOAT's window, and who gets the keyboard.
// The slot of an app's page: when it says that its place is free, and how Tab goes through it.
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setAppearanceMode } from "../hooks/useTheme.ts";
import { attachAppPageView, type AppPageViews } from "./appPageView.ts";

const desktop = vi.hoisted(() => {
  const heard = new Set<() => void>();
  Object.assign(window, { goat2Desktop: { onMenuAction: (listener: () => void) => { heard.add(listener); return () => heard.delete(listener); } } });
  return { heard };
});

const PAGE = { page: "p", app: "notes", name: "Notes", thread: null, url: "http://127.0.0.1:1/api/artifacts/render/a", allowForms: false };
const GOAT = { attachFrame: () => undefined, failed: () => undefined, leftNowhere: () => undefined };
type Seen = { readonly isVisible?: boolean; readonly intersectionRatio: number };
type Event = Parameters<Parameters<AppPageViews["onEvent"]>[0]>[0];

let watched: number;
let sees: (entry: Seen) => void;
let hears: (event: Event) => void;
let views: { [Name in keyof AppPageViews]: ReturnType<typeof vi.fn> };
let slot: HTMLElement;
let detach: () => void;

beforeEach(async () => {
  vi.useFakeTimers();
  // While the person is in the page, the document around its slot has no focus.
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  watched = 0;
  vi.stubGlobal("IntersectionObserver", class {
    constructor(tell: (entries: Seen[]) => void) { sees = (entry) => tell([entry]); }
    observe() { watched += 1; }
    disconnect() {}
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  views = { open: vi.fn(async () => true), close: vi.fn(), place: vi.fn(), finish: vi.fn(), tabIn: vi.fn(), tabOn: vi.fn(), onEvent: vi.fn((listener) => { hears = listener; return () => undefined; }) };
  slot = document.createElement("div");
  slot.tabIndex = 0;
  document.body.append(slot);
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, GOAT);
  await Promise.resolve();
});
afterEach(() => {
  detach();
  slot.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("watches its place no more when it ended while the page opened", async () => {
  expect(watched).toBe(1);
  attachAppPageView(views as unknown as AppPageViews, slot, PAGE, GOAT)();
  await Promise.resolve();
  expect(watched).toBe(1);
  expect(views.close).toHaveBeenCalledTimes(1);
});

it("says when main did not open the page, and when its process is gone", async () => {
  const failed = vi.fn();
  const stop = attachAppPageView({ ...views, open: async () => false } as unknown as AppPageViews, slot, PAGE, { ...GOAT, failed });
  await Promise.resolve();
  await Promise.resolve();
  expect(failed).toHaveBeenCalledTimes(1);
  stop();
  detach();
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, { ...GOAT, failed });
  hears({ page: PAGE.page, type: "gone" } as Event);
  expect(failed).toHaveBeenCalledTimes(2);
  // The process of the app is not the one of the document around it. Its port closes with it.
  const port = new EventTarget();
  const hello = Object.assign(new Event("message"), { source: window, data: { type: "goat2:app-page-port", page: PAGE.page, bridges: [] }, ports: [port] });
  vi.stubGlobal("MessageEvent", class extends Event {});
  window.dispatchEvent(hello);
  port.dispatchEvent(new Event("close"));
  expect(failed).toHaveBeenCalledTimes(3);
  detach();
  port.dispatchEvent(new Event("close"));
  expect(failed, "a page that was closed on purpose did not stop").toHaveBeenCalledTimes(3);
});

it("passes on an agent's steps to the page's bridge, and to main that the page only finishes", () => {
  detach();
  const steps: string[] = [];
  let frame: HTMLIFrameElement | undefined;
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, { ...GOAT, attachFrame: (it) => { frame = it; it.addEventListener("goat:agent-step", (event) => steps.push((event as CustomEvent<string>).detail)); return undefined; } });
  for (const type of ["stepStarts", "personActs", "stepEnds"] as const) hears({ page: PAGE.page, type });
  hears({ page: "another", type: "stepStarts" });
  expect(steps).toEqual(["stepStarts", "personActs", "stepEnds"]);
  for (const detail of [true, false]) frame!.dispatchEvent(new CustomEvent("goat:page-finishes", { detail }));
  expect(views.finish.mock.calls).toEqual([["p", true], ["p", false]]);
  detach();
  views.finish.mockClear();
  views.open.mockClear();
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, { ...GOAT, attachFrame: (it) => { it.dispatchEvent(new CustomEvent("goat:page-finishes", { detail: true })); return undefined; } });
  expect(views.finish.mock.calls.at(-1)).toEqual(["p", true]);
  expect(views.finish.mock.invocationCallOrder.at(-1), "main knows the page by then").toBeGreaterThan(views.open.mock.invocationCallOrder[0]!);
});

it("takes the page and the keyboard away while an update holds GOAT or the app, and shows the page again when it does not come", async () => {
  const page = document.createElement("div"), body = document.createElement("div");
  page.className = "goat-app-page";
  page.append(body);
  document.body.append(page);
  detach();
  body.append(slot);
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, GOAT);
  await Promise.resolve();
  sees({ isVisible: true, intersectionRatio: 1 });
  expect(lastSaid()).toBe(true);
  const sends = () => hears({ page: PAGE.page, type: "picture", picture: "data:image/png;base64,AA" } as Event);
  for (const held of [document.documentElement, body]) {
    held.setAttribute("inert", "");
    await Promise.resolve();
    expect(views.place.mock.calls.at(-1)?.[0]).toMatchObject({ free: false, keyboard: true });
    sends();
    expect(slot.style.backgroundImage).toContain("data:image/png");
    held.removeAttribute("inert");
    await Promise.resolve();
    expect(views.place.mock.calls.at(-1)?.[0]).toMatchObject({ free: true, keyboard: false });
    vi.advanceTimersByTime(300);
    expect(slot.style.backgroundImage).toBe("");
  }
  // The person went elsewhere. Once they are back an agent can have changed the page.
  page.setAttribute("inert", "");
  sends();
  expect(slot.style.backgroundImage).toBe("");
  page.remove();
});

it("says whether GOAT is light or dark, also while something lies over it", () => {
  expect(views.open.mock.calls[0]?.[0].scheme).toBe("light");
  sees({ isVisible: false, intersectionRatio: 1 });
  setAppearanceMode("dark");
  expect(views.place.mock.calls.at(-1)?.[0]).toMatchObject({ free: false, scheme: "dark" });
  setAppearanceMode("light");
  expect(views.place.mock.calls.at(-1)?.[0].scheme).toBe("light");
});

it("asks for the keyboard when something of GOAT opened while the window was hidden", async () => {
  const state = vi.spyOn(document, "visibilityState", "get"), hidden = vi.spyOn(document, "hidden", "get");
  const show = (shown: boolean) => { state.mockReturnValue(shown ? "visible" : "hidden"); hidden.mockReturnValue(!shown); document.dispatchEvent(new Event("visibilitychange")); };
  const dialog = document.createElement("div");
  dialog.innerHTML = '<div role="dialog"><input></div>';
  document.body.append(dialog);
  for (const opens of [false, true]) {
    show(false);
    if (opens) dialog.querySelector("input")!.focus();
    views.place.mockClear();
    show(true);
    expect(views.place.mock.calls.some(([said]) => said.keyboard)).toBe(opens);
  }
  dialog.remove();
});

const lastSaid = () => views.place.mock.calls.at(-1)?.[0].free as boolean | undefined;

it("is free only when the browser is certain that nothing lies over it", () => {
  for (const entry of [{ intersectionRatio: 1 }, { isVisible: false, intersectionRatio: 1 }, { isVisible: true, intersectionRatio: 0.99 }]) {
    sees(entry);
    expect(lastSaid(), JSON.stringify(entry)).toBe(false);
  }
  sees({ isVisible: true, intersectionRatio: 1 });
  expect(lastSaid()).toBe(true);
  // Main hides the page when it hears nothing for a second.
  const said = views.place.mock.calls.length;
  vi.advanceTimersByTime(900);
  expect(views.place.mock.calls.length).toBeGreaterThanOrEqual(said + 2);
  sees({ isVisible: false, intersectionRatio: 1 });
  expect(lastSaid()).toBe(false);
  const quiet = views.place.mock.calls.length;
  vi.advanceTimersByTime(3_000);
  expect(views.place.mock.calls.length).toBe(quiet);
});

it("asks for the keyboard when GOAT waits for it, once, and not for a notice", () => {
  const asks = () => views.place.mock.calls.filter(([place]) => place.keyboard === true).length;
  const [message, dialog] = [document.createElement("input"), document.createElement("input")];
  document.body.append(message, dialog);
  message.focus();
  hears({ page: "p", type: "focus" });
  sees({ isVisible: true, intersectionRatio: 1 });
  sees({ isVisible: false, intersectionRatio: 1 });
  vi.advanceTimersByTime(900);
  expect(asks(), "a notice").toBe(0);
  sees({ isVisible: true, intersectionRatio: 1 });
  // The dialog has the focus of the document before the browser tells that it lies over the page.
  dialog.focus();
  vi.advanceTimersByTime(900);
  sees({ isVisible: false, intersectionRatio: 1 });
  vi.advanceTimersByTime(3_000);
  expect(asks()).toBe(1);
  for (const field of [message, dialog]) field.remove();
});

it("gives the keyboard to what a command moved the focus to before anybody else heard of it", () => {
  const answer = document.createElement("input");
  document.body.append(answer);
  hears({ page: PAGE.page, type: "focus" } as Event);
  sees({ isVisible: true, intersectionRatio: 1 });
  vi.advanceTimersByTime(3_000);
  // GOAT's own listener was there first and moved the focus at once.
  answer.focus();
  desktop.heard.forEach((listener) => listener());
  expect(views.place.mock.calls.at(-1)?.[0].keyboard).toBe(true);
  // The person goes back into the app, which the window learns from main alone, and asks for the same place again.
  hears({ page: PAGE.page, type: "focus" } as Event);
  expect(document.activeElement, "as after a press into an iframe").toBe(slot);
  vi.advanceTimersByTime(3_000);
  expect(views.place.mock.calls.at(-1)?.[0].keyboard).toBe(false);
  answer.focus();
  desktop.heard.forEach((listener) => listener());
  expect(views.place.mock.calls.at(-1)?.[0].keyboard).toBe(true);
  answer.remove();
});

it("leaves the keyboard where a command put it when the palette gives the focus back after that", () => {
  const goesBack = () => views.place.mock.calls.filter(([said]) => said.back).length;
  const palette = document.createElement("div"), search = document.createElement("input"), find = document.createElement("input");
  palette.setAttribute("role", "dialog");
  palette.append(search);
  document.body.append(palette, find);
  hears({ page: PAGE.page, type: "focus" } as Event);
  sees({ isVisible: false, intersectionRatio: 1 });
  const press = (key: string) => window.dispatchEvent(new KeyboardEvent("keydown", { key }));
  // Closed by Escape, it gives the focus back from itself.
  search.focus();
  press("Escape");
  slot.focus();
  sees({ isVisible: true, intersectionRatio: 1 });
  expect(goesBack()).toBe(1);
  // A command moved the focus first.
  search.focus();
  find.focus();
  slot.focus();
  vi.advanceTimersByTime(900);
  expect(document.activeElement).toBe(find);
  expect(goesBack()).toBe(1);
  // What the command opens can take a moment, and until then nothing that the person types may go into the app.
  search.focus();
  press("Enter");
  slot.focus();
  vi.advanceTimersByTime(600);
  expect(goesBack()).toBe(1);
  find.focus();
  vi.advanceTimersByTime(3_000);
  expect(goesBack()).toBe(1);
  // One that opened a dialog, which the person leaves by its button a while later, is no reason to hurry after that.
  search.focus();
  press("Enter");
  slot.focus();
  sees({ isVisible: false, intersectionRatio: 1 });
  vi.advanceTimersByTime(300);
  search.focus();
  vi.advanceTimersByTime(3_000);
  press("Enter");
  slot.focus();
  sees({ isVisible: true, intersectionRatio: 1 });
  vi.advanceTimersByTime(600);
  expect(goesBack()).toBe(1);
  find.focus();
  vi.advanceTimersByTime(3_000);
  // One that opened nothing lets them go on in the app.
  search.focus();
  press("Enter");
  slot.focus();
  vi.advanceTimersByTime(1_500);
  expect(goesBack()).toBe(2);
  // A press beside the palette, in the layer that all of these share, closes it as Escape does.
  const layer = document.createElement("div");
  layer.setAttribute("data-v1-portal", "");
  document.body.append(layer);
  search.focus();
  layer.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
  slot.focus();
  expect(goesBack()).toBe(3);
  // So does a press on the picture of the page, which has the focus already.
  sees({ isVisible: false, intersectionRatio: 1 });
  slot.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
  sees({ isVisible: true, intersectionRatio: 1 });
  expect(goesBack()).toBe(4);
  layer.remove();
  palette.remove();
  find.remove();
});

it("does not take the focus from the message when main's word comes late", () => {
  const message = document.createElement("input");
  document.body.append(message);
  message.focus();
  vi.mocked(document.hasFocus).mockReturnValue(true);
  hears({ page: PAGE.page, type: "focus" } as Event);
  vi.advanceTimersByTime(1_000);
  expect(document.activeElement, "the person is there already").toBe(message);
  hears({ page: PAGE.page, type: "focus" } as Event);
  vi.mocked(document.hasFocus).mockReturnValue(false);
  vi.advanceTimersByTime(100);
  expect(document.activeElement, "the document only hears a little later that it lost the focus").toBe(slot);
  // Something of GOAT took the focus between two looks.
  const newer = document.createElement("input");
  document.body.append(newer);
  message.focus();
  vi.mocked(document.hasFocus).mockReturnValue(true);
  hears({ page: PAGE.page, type: "focus" } as Event);
  newer.focus();
  vi.mocked(document.hasFocus).mockReturnValue(false);
  vi.advanceTimersByTime(1_000);
  expect(document.activeElement).toBe(newer);
  newer.remove();
  message.remove();
});

it("asks GOAT for a place to type when the page goes away under the person", () => {
  const leftNowhere = vi.fn();
  detach();
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, { attachFrame: () => undefined, failed: () => undefined, leftNowhere });
  // A page that an agent opens in another thread is out of sight, and nobody was there.
  slot.setAttribute("inert", "");
  sees({ isVisible: false, intersectionRatio: 0 });
  expect(leftNowhere).not.toHaveBeenCalled();
  slot.removeAttribute("inert");
  hears({ page: PAGE.page, type: "focus" } as Event);
  slot.blur();
  slot.setAttribute("inert", "");
  desktop.heard.forEach((listener) => listener());
  expect(views.place.mock.calls.at(-1)?.[0].keyboard).toBe(true);
  expect(leftNowhere).toHaveBeenCalledTimes(1);
  slot.removeAttribute("inert");
  hears({ page: PAGE.page, type: "focus" } as Event);
  detach();
  expect(leftNowhere, "the panel closes").toHaveBeenCalledTimes(2);
  slot.removeAttribute("inert");
});

it("keeps the person in the app when a notice covers it long after GOAT moved its own focus", () => {
  const box = document.createElement("input");
  document.body.append(box);
  hears({ page: PAGE.page, type: "focus" } as Event);
  sees({ isVisible: true, intersectionRatio: 1 });
  box.focus();
  vi.advanceTimersByTime(3_000);
  sees({ isVisible: false, intersectionRatio: 1 });
  vi.advanceTimersByTime(3_000);
  expect(views.place.mock.calls.filter(([said]) => said.keyboard)).toEqual([]);
  box.remove();
});

it("takes the person into the page by Tab, and by nothing else", () => {
  const tab = (shiftKey = false) => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey }));
  tab();
  slot.focus();
  expect(views.tabIn, "covered").not.toHaveBeenCalled();
  slot.blur();
  sees({ isVisible: true, intersectionRatio: 1 });
  vi.advanceTimersByTime(1);
  // A dialog that closes gives the focus back, and the person goes on where they were in the app.
  const goesBack = () => views.place.mock.calls.filter(([said]) => said.back).length;
  const escape = () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  sees({ isVisible: false, intersectionRatio: 1 });
  escape();
  slot.focus();
  expect(goesBack(), "still covered").toBe(0);
  sees({ isVisible: true, intersectionRatio: 1 });
  vi.advanceTimersByTime(900);
  expect(goesBack()).toBe(1);
  expect(views.tabIn).not.toHaveBeenCalled();
  // A press into GOAT brings its window back first, which tells what was active there, and then goes to what was pressed.
  window.dispatchEvent(new Event("focus"));
  slot.dispatchEvent(new FocusEvent("focus"));
  vi.advanceTimersByTime(900);
  expect(goesBack(), "the person left the app").toBe(1);
  // A dialog that took the focus can be closed before GOAT is done with drawing it, and before any timer.
  const dialog = document.createElement("input");
  document.body.append(dialog);
  dialog.focus();
  window.dispatchEvent(new Event("focus"));
  dialog.remove();
  slot.focus();
  expect(goesBack()).toBe(2);
  slot.blur();
  tab(true);
  slot.focus();
  expect(views.tabIn).toHaveBeenCalledExactlyOnceWith("p", true);
  slot.blur();
  tab();
  vi.advanceTimersByTime(200);
  slot.focus();
  expect(views.tabIn, "long after the key").toHaveBeenCalledTimes(1);
  slot.blur();
  // Behind the last element of GOAT, Tab leaves the document and comes back at the slot, which is the first one.
  tab();
  vi.advanceTimersByTime(20);
  slot.focus();
  expect(views.tabIn).toHaveBeenLastCalledWith("p", false);
  slot.blur();
  // Out again: on to what comes after the slot, and not back in.
  tab();
  hears({ page: "p", type: "tabOut", backward: false });
  expect(document.activeElement).toBe(slot);
  expect(views.tabOn).toHaveBeenCalledExactlyOnceWith("p", false);
  expect(views.tabIn).toHaveBeenCalledTimes(2);
});

it("gives the keyboard away as soon as a command of GOAT wants it, and not before", () => {
  const command = () => desktop.heard.forEach((listener) => listener());
  const listening = desktop.heard.size;
  detach();
  detach = attachAppPageView(views as unknown as AppPageViews, slot, PAGE, GOAT);
  const box = document.createElement("input");
  document.body.append(box);
  sees({ isVisible: true, intersectionRatio: 1 });
  hears({ page: PAGE.page, type: "focus" } as Event);
  const asked = () => views.place.mock.calls.filter(([said]) => said.keyboard).length;
  box.focus();
  vi.advanceTimersByTime(100);
  expect(asked(), "what moves the focus by itself does not").toBe(0);
  vi.advanceTimersByTime(3_000);
  // GOAT moved its own focus long ago, for example to the message box when a terminal ended.
  command();
  vi.advanceTimersByTime(50);
  expect(asked(), "a command that wants nothing leaves the person in the app").toBe(0);
  slot.focus();
  box.blur();
  const other = document.createElement("input");
  document.body.append(other);
  other.focus();
  vi.advanceTimersByTime(20);
  expect(asked()).toBe(1);
  vi.advanceTimersByTime(200);
  expect(asked(), "once").toBe(1);
  // A window that was minimized right after a command draws no frame until somebody comes back.
  command();
  vi.setSystemTime(Date.now() + 5_000);
  vi.spyOn(performance, "now").mockReturnValue(1e9);
  box.focus();
  vi.advanceTimersByTime(50);
  expect(asked(), "too late").toBe(1);
  vi.restoreAllMocks();
  box.remove();
  other.remove();
  detach();
  expect(desktop.heard.size).toBe(listening - 1);
});
