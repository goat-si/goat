// Bot faces in a real browser: which face moves, what touch does, and when everything stops. The moving face is the one
// whose box carries data-face-live, with the canvas of the 3D engine over its still SVG.
import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import { demoWorld } from "../host/demoWorld.ts";
import { setReducedMotion } from "../hooks/useAppearancePrefs.ts";
import { createMotionController } from "../motion/motionClock.ts";
import type { Goat2SidebarCard } from "../sidebar/cardShell.ts";
import { BotFaceDrawing, V1BotFaceForCards } from "./BotFaceV1.tsx";
import { playFace, signalFace } from "./faceStage.ts";
import { START_SEEDS } from "./startSeeds.ts";

type Drawing = Parameters<typeof BotFaceDrawing>[0];
const HERO: Drawing = { shape: "goat", color: "zinc", main: true, size: 140, place: "header", state: "idle", seed: "hero" };
const ROW: Drawing = { shape: "cat", color: "ember", main: false, size: 40, place: "list", state: "idle", seed: "row" };

let host: HTMLElement;
let root: Root;
beforeEach(() => {
  host = document.createElement("div");
  host.style.cssText = "display:flex;flex-wrap:wrap;gap:24px;padding:24px";
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  root.unmount();
  host.remove();
  setReducedMotion(false);
  document.documentElement.removeAttribute("data-motion-rest");
  vi.restoreAllMocks();
});
/** The page rests or wakes, as the document's motion clock says it (motion/motionClock.ts). */
async function pageRests(on: boolean): Promise<void> {
  document.documentElement.toggleAttribute("data-motion-rest", false);
  if (on) document.documentElement.setAttribute("data-motion-rest", "true");
  await frames(2);
}
async function windowFocus(focus: { readonly mockReturnValue: (on: boolean) => unknown }, on: boolean): Promise<void> {
  focus.mockReturnValue(on);
  window.dispatchEvent(new Event(on ? "focus" : "blur"));
  await frames(2);
}

const draw = (...faces: readonly Drawing[]) =>
  flushSync(() => root.render(<>{faces.map((face, i) => <span key={face.seed ?? i} data-bot={face.seed}><BotFaceDrawing {...face} /></span>)}</>));
const moving = () => [...host.querySelectorAll("[data-face-live]")].map((face) => face.closest("[data-bot]")?.getAttribute("data-bot"));
const faceOf = (bot: string) => host.querySelector<HTMLElement>(`[data-bot="${bot}"] [data-bot-face]`)!;
/** Waits for frames of the page. A change of the moving face is over after one: the slot is settled in the same turn. */
async function frames(count: number): Promise<void> {
  for (let i = 0; i < count; i++) await new Promise(requestAnimationFrame);
}
const moves = (...bots: string[]) => vi.waitFor(() => expect(moving()).toEqual(bots), { timeout: 5000 });
const pointer = (target: EventTarget, type: string, at: { x: number; y: number }, extra: PointerEventInit = {}) =>
  target.dispatchEvent(new PointerEvent(type, { bubbles: true, isPrimary: true, pointerId: 1, pointerType: "mouse", clientX: at.x, clientY: at.y, ...extra }));
const middle = (element: Element) => {
  const box = element.getBoundingClientRect();
  return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
};
/** What the page tells the face worker. faceMotor.browser.test.ts counts the frames themselves. */
function toWorker(): { readonly types: () => string[]; readonly forget: () => void } {
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  return {
    types: () => sent.mock.calls.map(([message]: readonly unknown[]) => {
      const { type, paused } = message as { type: string; paused?: boolean };
      return paused === undefined ? type : type + " " + String(paused);
    }),
    forget: () => sent.mockClear(),
  };
}

it("moves one face of a hundred, with one canvas", async () => {
  draw(...Array.from({ length: 100 }, (_, i): Drawing => ({ ...ROW, size: 24, seed: "bot-" + i, state: "working", since: i })));
  await moves("bot-99");
  expect(host.querySelectorAll("canvas")).toHaveLength(1);
  // Every other face is a plain SVG that asks for nothing.
  expect(host.querySelectorAll("[data-face] > svg")).toHaveLength(100);
});

it("makes one engine when a whole list comes on screen", async () => {
  draw(HERO);
  await moves("hero");
  const sent = toWorker();
  draw(...Array.from({ length: 40 }, (_, i): Drawing => ({ ...ROW, seed: "bot-" + i, state: "working", since: i })));
  await moves("bot-39");
  expect(sent.types().filter((type) => type === "start")).toHaveLength(1);
});

it("prefers work in a list to an idle header, and hands over when the work ends", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  draw(HERO, ROW);
  await moves("hero");
});

it("keeps the guide of a dialog moving while bots behind it work or wait", async () => {
  const behind: Drawing[] = [{ ...HERO, seed: "behind", state: "waiting", since: Date.now() }, { ...ROW, state: "working", since: Date.now() }];
  draw({ ...HERO, place: "guide" }, ...behind);
  await moves("hero");
  draw({ ...HERO, place: "guide", state: "connecting" }, ...behind);
  await frames(3);
  expect(moving()).toEqual(["hero"]);
});

it("keeps the same canvas and bot while a running card logs new lines", async () => {
  const card = (id: string, at: number) =>
    ({ ...Object.values(demoWorld().threads)[0]!.card, id, status: "running", updatedAt: new Date(at).toISOString() }) as unknown as Goat2SidebarCard;
  const t0 = Date.now() - 10_000;
  const cards = (a: number, b: number) =>
    flushSync(() => root.render(<>
      <span data-bot="a"><V1BotFaceForCards face={{ shape: "cloud", color: "moss" }} main={false} size={40} place="list" card={card("a", a)} workers={[]} waitingCount={0} /></span>
      <span data-bot="b"><V1BotFaceForCards face={{ shape: "bean", color: "clay" }} main={false} size={40} place="list" card={card("b", b)} workers={[]} waitingCount={0} /></span>
    </>));
  cards(t0, t0 + 1_000);
  await moves("b");
  const canvas = host.querySelector("[data-face-live] canvas");
  for (let i = 1; i <= 3; i++) {
    cards(t0 + 2_000 * i, t0 + 1_000);
    await frames(3);
    expect(moving()).toEqual(["b"]);
  }
  expect(host.querySelector("[data-face-live] canvas")).toBe(canvas);
});

it("lets a face that fails shake its head once, then gives the slot to an idle face", async () => {
  draw(ROW, { ...ROW, seed: "other" });
  await vi.waitFor(() => expect(moving()).toHaveLength(1), { timeout: 5000 });
  draw({ ...ROW, state: "failed" }, { ...ROW, seed: "other" });
  await moves("row");
  await moves("other");
});

it("gives the slot back after the shake of a bot that failed while it was moving", async () => {
  draw({ ...ROW, state: "working" }, { ...ROW, seed: "other" });
  await moves("row");
  const failed = performance.now();
  draw({ ...ROW, state: "failed" }, { ...ROW, seed: "other" });
  await moves("other");
  expect(performance.now() - failed, "the shake was over").toBeGreaterThan(2000);
});

it("lets a waiting bot in a list go before a header that failed a while ago", async () => {
  draw({ ...HERO, state: "working" }, ROW);
  await moves("hero");
  const failed = performance.now();
  draw({ ...HERO, state: "failed" }, { ...ROW, state: "waiting" });
  await moves("row");
  expect(performance.now() - failed, "the shake was over").toBeGreaterThan(2000);
});

it("does not replay failures that were there before the list appeared", async () => {
  // With the engine loaded, a face that wants to move starts in the frame that first sees it.
  draw(HERO);
  await moves("hero");
  const sent = toWorker();
  draw({ ...ROW, state: "failed" }, { ...ROW, seed: "other", state: "failed" });
  await frames(10);
  expect(sent.types()).toEqual(["stop"]);
  expect(moving()).toEqual([]);
});

it("gives the slot to a hero face under the pointer until 3 s after the last input", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  await vi.waitFor(() => expect(faceOf("hero").dataset.faceTouch).toBe(""), { timeout: 5000 });
  const touched = performance.now();
  pointer(document, "pointermove", middle(faceOf("hero")));
  await moves("hero");
  await moves("row");
  expect(performance.now() - touched).toBeGreaterThan(2900);
});

it("leaves the slot alone when something lies over the hero face", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  await vi.waitFor(() => expect(faceOf("hero").dataset.faceTouch).toBe(""), { timeout: 5000 });
  const cover = document.createElement("div");
  cover.style.cssText = "position:fixed;inset:0";
  document.body.append(cover);
  try {
    pointer(cover, "pointermove", middle(faceOf("hero")));
    await frames(3);
    expect(moving()).toEqual(["row"]);
  } finally {
    cover.remove();
  }
});

it("lets go of the head when the release never arrives", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  const hero = faceOf("hero");
  await vi.waitFor(() => expect(hero.dataset.faceTouch).toBe(""), { timeout: 5000 });
  vi.spyOn(hero, "setPointerCapture").mockImplementation(() => {});
  const at = middle(hero);
  pointer(hero, "pointerdown", at, { buttons: 1 });
  pointer(document, "pointermove", { x: at.x + 30, y: at.y }, { buttons: 1 });
  await moves("hero");
  pointer(document, "pointermove", { x: at.x + 400, y: at.y });
  await moves("row");
});

it("keeps the slot while the head is held and turns it with a drag", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  const hero = faceOf("hero");
  await vi.waitFor(() => expect(hero.dataset.faceTouch).toBe(""), { timeout: 5000 });
  const capture = vi.spyOn(hero, "setPointerCapture").mockImplementation(() => {});
  const at = middle(hero);
  const holds = vi.spyOn(window, "setTimeout");
  pointer(hero, "pointerdown", at);
  pointer(document, "pointermove", { x: at.x + 30, y: at.y }, { buttons: 1 });
  expect(capture).toHaveBeenCalledOnce();
  // The 3 s run out once and start again, because the hand is still there.
  await vi.waitFor(() => expect(holds.mock.calls.filter(([, ms]) => ms === 3000)).toHaveLength(2), { timeout: 5000 });
  await frames(3);
  expect(moving()).toEqual(["hero"]);
  pointer(document, "pointerup", { x: at.x + 30, y: at.y });
  await moves("row");
});

it("gives the slot back when a held hero face shrinks to a size without touch", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  const hero = faceOf("hero");
  await vi.waitFor(() => expect(hero.dataset.faceTouch).toBe(""), { timeout: 5000 });
  vi.spyOn(hero, "setPointerCapture").mockImplementation(() => {});
  const at = middle(hero);
  pointer(hero, "pointerdown", at, { buttons: 1 });
  pointer(document, "pointermove", { x: at.x + 30, y: at.y }, { buttons: 1 });
  await moves("hero");
  draw({ ...HERO, size: 40 }, { ...ROW, state: "working" });
  await moves("row");
});

it("goes on with a drag when the part under the finger loses the pointer to the face", async () => {
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  const hero = faceOf("hero");
  await vi.waitFor(() => expect(hero.dataset.faceTouch).toBe(""), { timeout: 5000 });
  const part = hero.querySelector("path")!;
  vi.spyOn(hero, "setPointerCapture").mockImplementation(() => void pointer(part, "lostpointercapture", at));
  const at = middle(hero);
  const touch = { pointerType: "touch", buttons: 1 };
  pointer(part, "pointerdown", at, touch);
  pointer(document, "pointermove", { x: at.x + 20, y: at.y }, touch);
  await moves("hero");
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  for (const x of [30, 40, 50]) pointer(document, "pointermove", { x: at.x + x, y: at.y }, touch);
  const turns = sent.mock.calls.filter(([message]: readonly unknown[]) => (message as { input?: readonly unknown[] }).input?.[0] === "dragBy");
  expect(turns).toHaveLength(3);
});

it("leaves an upward swipe on a touch screen to the page", async () => {
  draw(HERO);
  await moves("hero");
  const hero = faceOf("hero");
  const capture = vi.spyOn(hero, "setPointerCapture").mockImplementation(() => {});
  const at = middle(hero);
  const touch = { pointerType: "touch", buttons: 1 };
  pointer(hero, "pointerdown", at, touch);
  pointer(document, "pointermove", { x: at.x + 4, y: at.y - 40 }, touch);
  pointer(document, "pointercancel", { x: at.x, y: at.y - 40 }, touch);
  expect(capture).not.toHaveBeenCalled();
  expect(getComputedStyle(hero).touchAction).toBe("pan-y");
  pointer(hero, "pointerdown", at, touch);
  pointer(document, "pointermove", { x: at.x + 40, y: at.y + 4 }, touch);
  expect(capture).toHaveBeenCalledOnce();
});

it("leaves the click to a button around the face", async () => {
  const click = vi.fn();
  flushSync(() => root.render(<button type="button" data-bot="hero" onClick={click}><BotFaceDrawing {...HERO} /></button>));
  await moves("hero");
  faceOf("hero").parentElement!.click();
  expect(click).toHaveBeenCalledOnce();
  expect(host.querySelector("[data-face-touch]")).toBeNull();
});

it("answers typing and sending with the hero face, and with none when only small faces are there", async () => {
  const field = document.createElement("textarea");
  host.after(field);
  try {
    draw(HERO, { ...ROW, state: "working" });
    await moves("row");
    signalFace("typing");
    expect(moving(), "nothing is focused").toEqual(["row"]);
    field.focus();
    signalFace("typing");
    await moves("hero");
    draw({ ...ROW, state: "working" });
    await moves("row");
    signalFace("send");
    expect(moving()).toEqual(["row"]);
  } finally {
    field.remove();
  }
});

it("pauses in a hidden tab, and stops off screen and with reduced motion", async () => {
  draw({ ...HERO, state: "working" });
  await moves("hero");
  const sent = toWorker();
  const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
  document.dispatchEvent(new Event("visibilitychange"));
  await frames(1);
  expect(sent.types()).toEqual(["pause true"]);
  visibility.mockRestore();
  document.dispatchEvent(new Event("visibilitychange"));
  await frames(1);
  expect(sent.types()).toEqual(["pause true", "pause false"]);

  sent.forget();
  setReducedMotion(true);
  expect(sent.types()).toEqual(["stop"]);
  expect(host.querySelector("canvas")).toBeNull();
  setReducedMotion(false);
  await moves("hero");

  sent.forget();
  host.style.position = "absolute";
  host.style.top = "-2000px";
  await moves();
  expect(sent.types()).toEqual(["stop"]);
});

const stillOf = (bot: string) => getComputedStyle(faceOf(bot).querySelector("[data-face]")!).visibility;
/** Pixels of the eyes that the moving face shows. */
function eyesShown(): number {
  const canvas = host.querySelector("canvas")!;
  const copy = document.createElement("canvas");
  copy.width = canvas.width;
  copy.height = canvas.height;
  const context = copy.getContext("2d", { willReadFrequently: true })!;
  context.drawImage(canvas, 0, 0);
  const { data } = context.getImageData(0, 0, copy.width, copy.height);
  let count = 0;
  for (let i = 0; i < data.length; i += 4) if (data[i]! > 200 && data[i + 3]! > 200) count++;
  return count;
}

it.each(["idle", "sleeping"] as const)("goes back to its still picture while the page rests, and starts again after it: %s", async (state) => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw({ ...HERO, state });
  await moves("hero");
  const sent = toWorker();
  await pageRests(true);
  expect(sent.types()).toEqual(["stop"]);
  expect(moving()).toEqual([]);
  expect(stillOf("hero")).toBe("visible");
  await vi.waitFor(() => expect(host.querySelector("canvas")).toBeNull(), { timeout: 5000 });
  await pageRests(false);
  await moves("hero");
  expect(sent.types()).toEqual(["stop", "start"]);
});

it("shows its face, not its back, when the page begins to rest in the middle of a spin", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw(HERO);
  await moves("hero");
  expect(eyesShown()).toBeGreaterThan(50);
  playFace(host, "spin");
  for (let i = 0; i < 300 && eyesShown() > 0; i++) await frames(1);
  expect(eyesShown(), "the back of the head").toBe(0);
  const sent = toWorker();
  const timers = vi.spyOn(window, "setTimeout");
  await pageRests(true);
  expect(moving()).toEqual([]);
  expect(stillOf("hero")).toBe("visible");
  await vi.waitFor(() => expect(host.querySelector("canvas")).toBeNull(), { timeout: 5000 });
  await frames(10);
  // The touch that asked for the spin ends its drag and hold too. All that is planned is the end of the idle worker
  // (liveFace.ts IDLE_WORKER_MS).
  expect(sent.types()).toEqual(["stop"]);
  expect(timers.mock.calls.map(([, ms]) => ms ?? 0).filter((ms) => ms >= 1000)).toEqual([30_000]);
  await pageRests(false);
  await moves("hero");
  expect(eyesShown()).toBeGreaterThan(50);
});

it("keeps a working face moving on a resting page until another window has the focus", async () => {
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw({ ...ROW, state: "working" });
  await moves("row");
  const sent = toWorker();
  await pageRests(true);
  expect(sent.types()).toEqual([]);
  await windowFocus(focus, false);
  expect(sent.types()).toEqual(["stop"]);
  expect(stillOf("row")).toBe("visible");
  await windowFocus(focus, true);
  await moves("row");
  expect(sent.types()).toEqual(["stop", "start"]);
  // Without the rest, the focus alone stops nothing.
  await pageRests(false);
  await windowFocus(focus, false);
  expect(sent.types()).toEqual(["stop", "start"]);
});

it("starts with another order of moves each time: on waking, with the slot won back, and back in view", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  const mine: Drawing = { ...ROW, state: "working", since: 1 };
  draw(mine);
  await moves("row");
  await pageRests(true);
  expect(moving()).toEqual([]);
  await pageRests(false);
  await moves("row");
  draw(mine, { ...mine, seed: "newer", since: 2 });
  await moves("newer");
  draw(mine);
  await moves("row");
  host.style.position = "absolute";
  host.style.top = "-2000px";
  await moves();
  host.style.top = "0";
  await moves("row");
  const seeds = sent.mock.calls.flatMap(([message]: readonly unknown[]) => {
    const { type, picture } = message as { type: string; picture?: { seed: string } };
    return type === "start" && picture !== undefined ? [picture.seed] : [];
  });
  expect(seeds).toHaveLength(5);
  expect(new Set(seeds).size).toBe(5);
  for (const seed of seeds) expect(START_SEEDS).toContain(seed);
});

it("starts no engine on a resting page before it wakes", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  // The engine is loaded, so only the rest holds the next face back.
  draw({ ...HERO, seed: "first" });
  await moves("first");
  await pageRests(true);
  const sent = toWorker();
  draw(HERO);
  await frames(5);
  expect(sent.types()).toEqual([]);
  await pageRests(false);
  await moves("hero");
});

it("shows the new state when it changes on a page that rests", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  draw({ ...ROW, state: "working" });
  await moves("row");
  await pageRests(true);
  draw({ ...ROW, state: "waiting" });
  expect(moving()).toEqual([]);
  const still = host.querySelector<HTMLElement>("[data-face]")!;
  expect(still.dataset.face).toBe("waiting");
  expect(getComputedStyle(still).visibility).toBe("visible");
  await pageRests(false);
  await moves("row");
});

it("rests when its work ends on a page that rests", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw({ ...ROW, state: "working" });
  await moves("row");
  await pageRests(true);
  expect(moving()).toEqual(["row"]);
  draw({ ...ROW, state: "idle" });
  await frames(2);
  expect(moving()).toEqual([]);
  expect(stillOf("row")).toBe("visible");
});

it("does not give the slot to a resting hero face under the pointer", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw(HERO, { ...ROW, state: "working" });
  await moves("row");
  await vi.waitFor(() => expect(faceOf("hero").dataset.faceTouch).toBe(""), { timeout: 5000 });
  await pageRests(true);
  pointer(faceOf("hero"), "pointermove", middle(faceOf("hero")));
  await frames(3);
  expect(moving()).toEqual(["row"]);
  await pageRests(false);
  pointer(faceOf("hero"), "pointermove", middle(faceOf("hero")));
  await moves("hero");
});

it("wakes for a press on a resting face, and the press counts", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw(HERO);
  await moves("hero");
  const hero = faceOf("hero");
  await vi.waitFor(() => expect(hero.dataset.faceTouch).toBe(""), { timeout: 5000 });
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  const said = () => sent.mock.calls.map(([message]: readonly unknown[]) => {
    const { type, paused, input } = message as { type: string; paused?: boolean; input?: readonly unknown[] };
    return String(input?.[0] ?? (paused === undefined ? type : type + " " + String(paused)));
  });
  const clock = createMotionController({ doc: document, win: window, idleFreezeMs: 200 });
  try {
    await vi.waitFor(() => expect(said()).toEqual(["stop"]), { timeout: 5000 });
    pointer(hero, "pointerdown", middle(hero), { buttons: 1 });
    pointer(hero, "pointerup", middle(hero));
    await frames(2);
    expect(said().slice(0, 3)).toEqual(["stop", "start", "tap"]);
  } finally {
    clock.dispose();
  }
});

it("lets go of a held head when the page begins to rest", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  draw(HERO);
  await moves("hero");
  const hero = faceOf("hero");
  await vi.waitFor(() => expect(hero.dataset.faceTouch).toBe(""), { timeout: 5000 });
  vi.spyOn(hero, "setPointerCapture").mockImplementation(() => {});
  const at = middle(hero);
  pointer(hero, "pointerdown", at, { buttons: 1 });
  pointer(document, "pointermove", { x: at.x + 30, y: at.y }, { buttons: 1 });
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  await pageRests(true);
  expect(sent.mock.calls.map(([message]: readonly unknown[]) => (message as { input?: readonly unknown[] }).input?.[0])).toContain("dragEnd");
});

it("hides the still face only once the canvas has its first picture", async () => {
  draw(HERO);
  await vi.waitFor(() => expect(host.querySelector("canvas")).not.toBeNull(), { timeout: 5000 });
  const still = () => getComputedStyle(host.querySelector("[data-face]")!).visibility;
  expect(still()).toBe(moving().length === 0 ? "visible" : "hidden");
  await moves("hero");
  expect(still()).toBe("hidden");
});

it("shows the still face while the browser has taken the canvas away", async () => {
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  draw({ ...HERO, state: "sleeping" });
  await moves("hero");
  const worker = sent.mock.contexts[0] as Worker;
  const { id } = sent.mock.calls[0]![0] as { id: number };
  const still = () => getComputedStyle(host.querySelector("[data-face]")!).visibility;
  worker.dispatchEvent(new MessageEvent("message", { data: { id, type: "lost" } }));
  expect(still()).toBe("visible");
  worker.dispatchEvent(new MessageEvent("message", { data: { id, type: "shown" } }));
  expect(still()).toBe("hidden");
});

it("shows a sleeping face without z marks, and no circle, spinner or filter", async () => {
  draw({ ...HERO, state: "sleeping" }, { ...ROW, state: "sleeping" }, { ...ROW, seed: "tiny", size: 18, state: "sleeping" });
  await moves("hero");
  for (const face of host.querySelectorAll("[data-bot-face]")) {
    expect(face.querySelectorAll("circle, .animate-spin, [role=status]")).toHaveLength(0);
    // Two lids, and nothing else that is only a line.
    expect(face.querySelectorAll("svg [stroke] path, svg path[stroke]")).toHaveLength(2);
    for (const part of face.querySelectorAll("*")) expect(getComputedStyle(part).filter).toBe("none");
  }
});

it("draws a member in its stored colour", () => {
  for (const [color, expected] of [["#e9782f", "#E9782F"], ["wheat", "#D6A23F"], ["invalid", "#18181B"]] as const) {
    draw({ ...ROW, color });
    expect(host.querySelector('[data-part="body"]')!.getAttribute("fill"), color).toBe(expected);
  }
});
