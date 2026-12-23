// The guide on a page that rests (motion/motionRest.ts), with the real motion clock, stage and engine.
import { createRoot, type Root } from "react-dom/client";
import { flushSync } from "react-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { installMotionController } from "../motion/motionClock.ts";
import { WelcomeShell } from "./WelcomeShell.tsx";

let host: HTMLElement;
let root: Root;
let dispose = () => {};
beforeEach(() => {
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  root.unmount();
  host.remove();
  dispose();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

type Flow = Pick<Parameters<typeof WelcomeShell>[0], "stage" | "machines" | "agents">;
const show = (flow: Flow) => flushSync(() => root.render(<WelcomeShell {...flow}><p>Step</p></WelcomeShell>));
const live = () => host.querySelectorAll("[data-face-live]").length;
const rests = () => document.documentElement.getAttribute("data-motion-rest") === "true";
/** The page has gone 20 s without input, and the guide stands still. */
async function rest(): Promise<void> {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date", "performance"] });
  dispose = installMotionController();
  vi.advanceTimersByTime(20_000);
  vi.useRealTimers();
  expect(rests()).toBe(true);
  await vi.waitFor(() => expect(live()).toBe(0), { timeout: 5000 });
}
const NEWS: readonly (readonly [string, Flow, Flow, string])[] = [
  ["a machine joins", { stage: 2, machines: 1 }, { stage: 2, machines: 2 }, "hop"],
  ["an agent connects", { stage: 3, agents: 0 }, { stage: 3, agents: 1 }, "nod"],
];
function movesAsked(): () => unknown[] {
  const sent = vi.spyOn(Worker.prototype, "postMessage");
  return () => sent.mock.calls.flatMap(([message]: readonly unknown[]) => {
    const { input } = message as { input?: readonly unknown[] };
    return input?.[0] === "play" ? [input[1]] : [];
  });
}

it.each(NEWS)("wakes the page and greets when %s", async (_, before, after, move) => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  show(before);
  await vi.waitFor(() => expect(live()).toBe(1), { timeout: 5000 });
  await rest();
  const asked = movesAsked();
  show(after);
  expect(rests()).toBe(false);
  await vi.waitFor(() => expect(asked()).toEqual([move]), { timeout: 5000 });
  await vi.waitFor(() => expect(live()).toBe(1), { timeout: 5000 });
});

it.each(NEWS)("stays still in a window without the focus when %s", async (_, before, after) => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  show(before);
  await vi.waitFor(() => expect(live()).toBe(1), { timeout: 5000 });
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  await rest();
  const asked = movesAsked();
  show(after);
  for (let i = 0; i < 10; i++) await new Promise(requestAnimationFrame);
  expect(rests()).toBe(true);
  expect(asked()).toEqual([]);
  expect(live()).toBe(0);
});
